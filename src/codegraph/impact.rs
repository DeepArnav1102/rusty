//! Compare definitions and their reverse dependencies in isolated snapshots.
use super::{changes, config::KgConfig, hooks, output_format, query_error, snapshots, symbols};
use crate::{
    cli::{GraphFormat, GraphQueryCommands},
    commit,
    index::Index,
    repository, tree,
};
use anyhow::{Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

type Files = BTreeMap<String, String>;

fn files(repo: &Path, id: Option<&str>) -> Result<Files> {
    match id {
        None => Ok(Files::new()),
        Some(id) => tree::load_tree_files(repo, &commit::get_commit(repo, id)?.tree),
    }
}

// Read definitions from the same graph used for traversal, including its
// canonical URIs. Hash only the definition span, ignoring unrelated file edits.
fn definitions(
    repo: &Path,
    engine: &kg::Engine,
    manifest: &Files,
    paths: &[String],
    skipped: &BTreeSet<String>,
) -> Result<BTreeMap<String, symbols::SymbolInfo>> {
    let mut result = BTreeMap::new();
    let query = engine.query();
    for path in paths {
        let Some(hash) = manifest.get(path) else {
            continue;
        };
        if skipped.contains(path) {
            continue;
        }
        let source = String::from_utf8(crate::state::worktree::read_blob(repo, hash)?)?;
        for node in query.nodes_for_file(path)? {
            if node.kind().is_container() {
                continue;
            }
            let uri = node.uri().to_string();
            result.insert(
                uri.clone(),
                symbols::SymbolInfo {
                    uri,
                    file_path: path.clone(),
                    name: node.name().into(),
                    kind: node.kind(),
                    signature: node.signature().map(str::to_owned),
                    body_hash: symbols::body_hash(&source, node.span()),
                },
            );
        }
    }
    Ok(result)
}

fn report(
    engine: &kg::Engine,
    roots: &BTreeSet<String>,
    modified: &BTreeSet<String>,
    opts: kg::BlastRadiusOptions,
) -> Result<Option<kg::BlastRadiusReport>> {
    let names = roots
        .union(modified)
        .map(String::as_str)
        .collect::<Vec<_>>();
    if names.is_empty() {
        return Ok(None);
    }
    engine
        .query()
        .blast_radius_many(&names, opts)
        .map(Some)
        .map_err(query_error)
}

#[derive(Default)]
struct Comparison {
    delta: symbols::SymbolDelta,
    incomplete: bool,
    skipped: BTreeSet<String>,
    before: Option<kg::BlastRadiusReport>,
    after: Option<kg::BlastRadiusReport>,
}

fn compare(
    repo: &Path,
    config: &KgConfig,
    old: &Files,
    new: &Files,
    changed: &[String],
    opts: kg::BlastRadiusOptions,
) -> Result<Comparison> {
    if changed.is_empty() {
        return Ok(Comparison::default());
    }
    let scratch = tempfile::tempdir()?;
    let build = |input: &Files, side: &str| {
        let dir = scratch.path().join(side);
        std::fs::create_dir(&dir)?;
        snapshots::isolated_files(repo, config, side, input, &dir)
    };
    let left = build(old, "before")?;
    let right = build(new, "after")?;
    let a = left.store().file_manifest()?;
    let b = right.store().file_manifest()?;
    // Include visibility changes from committed ignore rules. An undecodable
    // source on either side cannot establish an addition or deletion.
    let paths = changes::diff_tree_maps(&a, &b).touched_paths();
    let mut skipped: BTreeSet<_> = hooks::exclusions(left.store())?
        .into_keys()
        .chain(hooks::exclusions(right.store())?.into_keys())
        .collect();
    let excluded = !skipped.is_empty();
    skipped.extend(
        changed
            .iter()
            .filter(|p| !a.contains_key(*p) && !b.contains_key(*p))
            .cloned(),
    );
    let delta = symbols::delta(
        &definitions(repo, &left, &a, &paths, &skipped)?,
        &definitions(repo, &right, &b, &paths, &skipped)?,
    );
    let before = report(&left, &delta.removed, &delta.modified, opts.clone())?;
    let after = report(&right, &delta.added, &delta.modified, opts)?;
    Ok(Comparison {
        incomplete: excluded || before.iter().chain(&after).any(|r| r.truncated),
        delta,
        skipped,
        before,
        after,
    })
}

pub(super) fn run(repo: &Path, config: &KgConfig, command: GraphQueryCommands) -> Result<()> {
    let GraphQueryCommands::Impact {
        staged,
        commit,
        between,
        depth,
        max_nodes,
        include_structural,
        view,
        risk,
        format,
        ..
    } = command
    else {
        unreachable!()
    };
    ensure!(
        !matches!(format, Some(GraphFormat::Dot | GraphFormat::Mermaid)),
        "Change impact requires compact, llm, markdown, json or --view named"
    );
    let (mode, base, tip) = if staged {
        ("staged", repository::get_head_commit(repo)?, None)
    } else if let Some(rev) = commit {
        let id = repository::resolve(repo, &rev)?;
        ensure!(
            !commit::shallow(repo)?.contains_key(&id),
            "Fetch full history before comparing a shallow commit"
        );
        (
            "commit",
            commit::get_commit(repo, &id)?.parents.first().cloned(),
            Some(id),
        )
    } else {
        let [a, b] = between.as_slice() else {
            anyhow::bail!("Expected two revisions")
        };
        (
            "between",
            Some(repository::resolve(repo, a)?),
            Some(repository::resolve(repo, b)?),
        )
    };
    let old = files(repo, base.as_deref())?;
    let new = if staged {
        Index::load(repo)?
            .entries
            .into_iter()
            .map(|(path, entry)| (path, entry.blob_hash))
            .collect()
    } else {
        files(repo, tip.as_deref())?
    };
    let changed = changes::diff_tree_maps(&old, &new).touched_paths();
    let base = base.as_deref().unwrap_or("empty");
    let tip = tip.as_deref().unwrap_or("index");
    let opts = kg::BlastRadiusOptions {
        max_depth: depth.unwrap_or(config.max_impact_depth),
        max_nodes: max_nodes.unwrap_or(config.max_impact_nodes),
        include_structural,
    };
    let Comparison {
        incomplete,
        delta,
        skipped,
        before,
        after,
    } = compare(repo, config, &old, &new, &changed, opts)?;
    if format == Some(GraphFormat::Json) {
        println!(
            "{}",
            serde_json::json!({
                "mode":mode,"base":base,"tip":tip,"changed_files":changed,"skipped_files":skipped,
                "incomplete":incomplete,
                "added":delta.added,"removed":delta.removed,"modified":delta.modified,
                "before":before,"after":after
            })
        );
        return Ok(());
    }
    println!(
        "{mode}: {base} -> {tip} ({} added, {} removed, {} modified)",
        delta.added.len(),
        delta.removed.len(),
        delta.modified.len()
    );
    if incomplete {
        println!("Incomplete impact: source decoding or traversal limits affected this report.");
    }
    for path in skipped {
        println!("Skipped: {path}");
    }
    if before.is_none() && after.is_none() {
        println!("No changed symbols.");
    }
    for (label, result) in [("Before", before), ("After", after)] {
        if let Some(result) = result {
            println!("{label}:");
            if view.is_some() {
                print!("{}", result.render_named(risk));
            } else {
                super::print_query_output(
                    kg::QueryOutput::Impact(&result),
                    output_format(format, kg::OutputFormat::Compact),
                    kg::RenderOptions {
                        max_nodes: max_nodes.unwrap_or(config.max_impact_nodes),
                        ..Default::default()
                    },
                );
            }
        }
    }
    Ok(())
}

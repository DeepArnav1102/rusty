use crate::cli::GraphPaths;
use anyhow::Result;
use std::path::Path;

#[derive(Clone, Copy)]
pub(crate) enum Edit {
    Update { force: bool },
    Remove,
}

pub(crate) fn edit_paths(repo: &Path, args: GraphPaths, edit: Edit) -> Result<()> {
    let operation = match edit {
        Edit::Update { .. } => "update",
        Edit::Remove => "remove",
    };
    #[cfg(feature = "knowledge-graph")]
    let mut result = enabled::run(repo, &args, edit);
    #[cfg(not(feature = "knowledge-graph"))]
    let mut result: Result<serde_json::Value> = {
        let _ = repo;
        Err(super::unavailable())
    };
    if args.json {
        let mut report = match &mut result {
            Ok(value) => value.take(),
            Err(error) => serde_json::json!({"error":format!("{error:#}")}),
        };
        report["operation"] = operation.into();
        report["dry_run"] = args.dry_run.into();
        report["force"] = matches!(edit, Edit::Update { force: true }).into();
        report["ok"] = result.is_ok().into();
        println!("{report}");
    }
    result.map(|_| ())
}

#[cfg(feature = "knowledge-graph")]
mod enabled {
    use super::*;
    use crate::codegraph::{hooks, repo_root, requested_config};
    use crate::path_check::safe_join;
    use anyhow::{Context, ensure};
    use kg::{Engine, FileStatus};
    use serde_json::{Value, json};
    use std::{
        collections::{BTreeMap, BTreeSet},
        fs,
        path::PathBuf,
    };

    type Manifest = BTreeMap<String, String>;

    // Check explicit paths before expansion. A deleted directory is valid for
    // removal; never canonicalize through a symlink to find a replacement.
    fn selector(root: &Path, store: &Path, path: &Path) -> Result<String> {
        let rel = path.strip_prefix(root).context("Path outside repository")?;
        if rel
            .components()
            .all(|part| part == std::path::Component::CurDir)
        {
            return Ok(String::new());
        }
        let key = kg::normalize_relative_path(root, rel)?;
        let full = safe_join(root, &key)?;
        ensure!(!full.starts_with(store), "Path points into graph store");
        for dir in full.ancestors().take_while(|p| *p != root) {
            if dir.is_dir() {
                ensure!(
                    !dir.join(".rusty").is_symlink()
                        && !dir.join(".git").is_symlink()
                        && !dir.join(".rusty").try_exists()?
                        && !dir.join(".git").try_exists()?
                        && !(dir.join("HEAD").is_file()
                            && dir.join("objects").is_dir()
                            && dir.join("refs").is_dir()),
                    "Path crosses a nested repository: {key}"
                );
            }
        }
        Ok(key)
    }

    fn select(
        root: &Path,
        config: &crate::codegraph::config::KgConfig,
        args: &GraphPaths,
        edit: Edit,
        index: &Manifest,
    ) -> Result<BTreeSet<String>> {
        let cwd = std::env::current_dir()?;
        let store = config.engine_config().resolve_store_dir(root);
        let mut files = BTreeSet::new();
        let mut dirs = BTreeSet::new();
        for input in &args.files {
            ensure!(!input.is_empty(), "Empty graph path");
            let key = selector(root, &store, &cwd.join(input))?;
            if matches!(edit, Edit::Remove) {
                if key.is_empty() {
                    files.extend(index.keys().cloned());
                    continue;
                }
                // Only scan the contiguous subtree; "src" must not match "src2".
                let prefix = format!("{key}/");
                let mut children = index
                    .range(prefix.clone()..)
                    .take_while(|(file, _)| file.starts_with(&prefix))
                    .peekable();
                if index.contains_key(&key) || children.peek().is_none() {
                    files.insert(key);
                }
                files.extend(children.map(|(file, _)| file.clone()));
                continue;
            }
            let meta = fs::symlink_metadata(root.join(&key))
                .with_context(|| format!("Cannot inspect {input}"))?;
            if meta.is_dir() {
                dirs.insert(PathBuf::from(key));
            } else {
                ensure!(meta.is_file(), "Expected a regular source file: {key}");
                files.insert(key);
            }
        }
        if matches!(edit, Edit::Remove) {
            return Ok(files);
        }
        let registry = kg::LanguageRegistry::new()?;
        for file in &files {
            ensure!(
                registry.adapter_for_path(file).is_some(),
                "Unsupported source file: {file}"
            );
        }
        if !dirs.is_empty() {
            let options = kg::DiscoveryOptions {
                extra_skipped_paths: vec![config.store_dir.to_string_lossy().into_owned()],
                ignore_filenames: config.ignore_files.clone(),
                ..Default::default()
            };
            files.extend(kg::engine::discover_source_files_under(
                root,
                &registry,
                &options,
                &dirs.into_iter().collect::<Vec<_>>(),
            )?);
        }
        Ok(files)
    }

    struct Change {
        path: String,
        status: FileStatus,
        hash: Option<String>,
        counts: kg::FileUpdateReport,
    }

    pub(super) fn run(repo: &Path, args: &GraphPaths, edit: Edit) -> Result<Value> {
        let _lock = if args.dry_run {
            None
        } else {
            Some(crate::repository::write_lock(repo)?)
        };
        let config = requested_config(repo);
        ensure!(config.enabled, "knowledge graph is disabled");
        let root = repo_root(repo);
        let settings = config.engine_config();
        let dir = settings.resolve_store_dir(root);
        let live = settings.resolve_graph_path(root);
        let index = if dir.try_exists()? {
            kg::repository::inspect_manifest(&dir)?;
            if live.try_exists()? {
                ensure!(
                    fs::symlink_metadata(&live)?.is_file(),
                    "Expected a regular graph database"
                );
                Engine::open_readonly(root, settings.clone())?
                    .store()
                    .replayable_manifest()?
            } else {
                Manifest::new()
            }
        } else {
            Manifest::new()
        };
        let files = select(root, &config, args, edit, &index)?;
        let mut plan = Vec::new();
        for path in files {
            let (status, hash) = match edit {
                Edit::Remove => (
                    if index.contains_key(&path) {
                        FileStatus::Removed
                    } else {
                        FileStatus::Missing
                    },
                    None,
                ),
                Edit::Update { force } => {
                    let text = fs::read_to_string(safe_join(root, &path)?)
                        .with_context(|| format!("Cannot read source {path}"))?;
                    let hash = crate::objects::hash_bytes(text.as_bytes());
                    let status = if !force && index.get(&path) == Some(&hash) {
                        FileStatus::Unchanged
                    } else {
                        FileStatus::Updated
                    };
                    (status, Some(hash))
                }
            };
            plan.push(Change {
                path,
                status,
                hash,
                counts: Default::default(),
            });
        }
        let changed = plan
            .iter()
            .filter(|c| matches!(c.status, FileStatus::Updated | FileStatus::Removed))
            .count();
        if !args.dry_run && changed > 0 {
            kg::init_kg_repository_with_store(root, Some(&config.store_dir))?;
            Engine::edit_with(root, settings, |engine| {
                ensure!(
                    engine.store().replayable_manifest()? == index,
                    "Graph changed during planning; retry"
                );
                for change in &mut plan {
                    let path = &change.path;
                    change.counts = match change.status {
                        FileStatus::Updated => {
                            safe_join(root, path)?;
                            let result = engine.update_file_forced(path)?;
                            ensure!(
                                engine.stored_hash(path)? == change.hash,
                                "Source changed during update: {path}"
                            );
                            result
                        }
                        FileStatus::Removed => engine.remove_file(path)?,
                        _ => continue,
                    };
                    ensure!(
                        change.counts.status == change.status,
                        "Graph changed during update: {path}"
                    );
                }
                hooks::worktree(engine)?;
                Ok(())
            })?;
        }
        Ok(summary(args, edit, &plan, changed))
    }

    fn summary(args: &GraphPaths, edit: Edit, plan: &[Change], changed: usize) -> Value {
        let mut summary = BTreeMap::from([
            ("updated", 0usize),
            ("removed", 0),
            ("unchanged", 0),
            ("missing", 0),
        ]);
        let mut items = Vec::new();
        for change in plan {
            let status = change.status.as_str();
            let path = &change.path;
            *summary.entry(status).or_default() += 1;
            let counts = &change.counts;
            if args.json {
                let mut item = json!({"path":path,"status":status});
                if !args.dry_run {
                    item["nodes_written"] = counts.nodes_written.into();
                    item["nodes_removed"] = counts.nodes_removed.into();
                    item["edges_linked"] = counts.edges_linked.into();
                    item["imports_linked"] = counts.imports_linked.into();
                }
                items.push(item);
            } else if args.dry_run {
                println!("{path}: {status} (dry run)");
            } else if matches!(edit, Edit::Remove) {
                println!("{path}: {status} ({} nodes removed)", counts.nodes_removed);
            } else {
                println!(
                    "{path}: {status} ({} nodes written, {} nodes removed, {} edges linked, {} imports linked)",
                    counts.nodes_written,
                    counts.nodes_removed,
                    counts.edges_linked,
                    counts.imports_linked
                );
            }
        }
        if !args.json && plan.is_empty() {
            println!("No matching graph files.");
        }
        json!({"files":items,"summary":summary,"total":plan.len(),"changed":changed,"applied":if args.dry_run{0}else{changed}})
    }
}

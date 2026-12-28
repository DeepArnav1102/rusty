//! Text-only navigation. Keep the pageable, detailed tools as the default.
use super::*;
use sha2::{Digest, Sha256};

pub(super) fn requested(name: &str, args: &Map<String, Value>) -> bool {
    args.contains_key("view")
        || (name == "kg_get_symbol" && args.contains_key("field"))
        || (name == "kg_find_callers"
            && ["tests", "expand", "snapshot"]
                .iter()
                .any(|key| args.contains_key(*key)))
}

pub(super) fn call(
    engine: &QueryEngine<'_>,
    name: &str,
    args: &Map<String, Value>,
    config: &ToolConfig,
    state: Option<(String, bool)>,
    if_state: Option<String>,
    limit: usize,
) -> Result<ToolOutcome, String> {
    let a = Some(args);
    let allowed = |view: &str, keys: &[&str]| -> Result<(), String> {
        if let Some(actual) = string_arg(a, "view", false)?
            && actual != view
        {
            return Err(format!("expected view '{view}' for {name}"));
        }
        ensure_allowed(a, &[keys, &["view", "token_budget", "if_state"]].concat())
    };
    let required = |key: &str| string_arg(a, key, true)?.ok_or_else(|| format!("missing {key}"));
    let number = |key, default, min, max| {
        let (value, note) = int_arg(a, key, default, min, max)?;
        match note {
            Some(_) => Err(format!("'{key}' must be in {min}..={max}")),
            None => Ok(value),
        }
    };
    let nodes = |key, default| {
        number(key, default, 1, HARD_MAX_NODES).map(|n| effective_nodes(n, config.max_nodes))
    };
    let strings = |key: &str| {
        let values = string_array_arg(a, key)?;
        if let Some(list) = args.get(key).and_then(Value::as_array)
            && (values.is_empty() || list.len() != values.len())
        {
            return Err(format!("'{key}' must contain nonempty strings"));
        }
        Ok(values)
    };

    // The inventory also consults live Cargo.toml files. Recompute before
    // checking the validator so a manifest-only change cannot yield a hit.
    let inventory = if name == "kg_get_overview" {
        allowed("inventory", &["offset", "max_entries"])?;
        let offset = number("offset", 0, 0, i32::MAX as usize)?;
        let count = effective_nodes(number("max_entries", 50, 1, 200)?, config.max_nodes);
        Some(
            engine
                .inventory(offset, count)
                .map_err(|e| e.to_string())?
                .render(OutputFormat::Compact)
                .map_err(describe_error)?,
        )
    } else {
        None
    };
    let state = state.map(|(identity, stale)| {
        let mut hash = Sha256::new();
        hash.update(identity);
        if let Some(text) = &inventory {
            hash.update(text);
        }
        let mut prefix = [0; 16];
        prefix.copy_from_slice(&hash.finalize()[..16]);
        (format!("{:039}", u128::from_be_bytes(prefix)), stale)
    });
    // Validation precedes every early return. The client already holds the
    // exact answer and validator on a hit, so don't echo either of them.
    let hit = state
        .as_ref()
        .is_some_and(|(token, _)| Some(token) == if_state.as_ref());
    let render = |run: &dyn Fn() -> Result<String, QueryError>| {
        if hit {
            Ok(String::new())
        } else {
            run().map_err(describe_error)
        }
    };
    let text = match name {
        "kg_get_overview" => inventory.expect("inventory computed above"),
        "kg_get_symbol" => {
            allowed("brief", &["symbol", "field"])?;
            let symbol = required("symbol")?;
            let field = enum_arg(a, "field", "", &["uri", "doc", "span"])?;
            render(&|| {
                engine
                    .resolve_symbol(&symbol)?
                    .render_lookup(OutputFormat::Compact, (!field.is_empty()).then_some(field))
            })?
        }
        "kg_find_callers" => {
            allowed(
                "named",
                &["symbol", "tests", "max_results", "snapshot", "expand"],
            )?;
            let symbol = required("symbol")?;
            let count = nodes("max_results", 100)?;
            let locations = enum_arg(a, "tests", "named", &["named", "locations"])? == "locations";
            let snapshot = string_arg(a, "snapshot", false)?;
            let expand = strings("expand")?;
            if snapshot.is_none() != expand.is_empty()
                || (snapshot.is_some() && args.contains_key("tests"))
            {
                return Err("use snapshot and expand together, without tests".into());
            }
            render(&|| {
                Ok(engine
                    .caller_view(&symbol, count + 1, locations, snapshot.as_deref(), &expand)?
                    .render())
            })?
        }
        "kg_query_neighborhood" => {
            allowed(
                "named",
                &["symbol", "depth", "direction", "edges", "max_nodes"],
            )?;
            let symbol = required("symbol")?;
            let direction = match enum_arg(a, "direction", "both", &["callers", "callees", "both"])?
            {
                "callers" => TraversalDirection::Incoming,
                "callees" => TraversalDirection::Outgoing,
                _ => TraversalDirection::Both,
            };
            let opts = NeighborhoodOptions {
                max_depth: number("depth", 2, 1, 5)?,
                direction,
                edge_kinds: (enum_arg(a, "edges", "", &["calls"])? == "calls")
                    .then(|| vec![crate::EdgeKind::Calls]),
                max_nodes: nodes("max_nodes", 200)?,
            };
            render(&|| Ok(engine.neighborhood(&symbol, opts.clone())?.render_named()))?
        }
        "kg_blast_radius" => {
            allowed(
                "named",
                &[
                    "symbol",
                    "additional",
                    "depth",
                    "max_nodes",
                    "include_structural",
                    "risk",
                ],
            )?;
            let symbol = required("symbol")?;
            let additional = strings("additional")?;
            let roots = std::iter::once(symbol.as_str())
                .chain(additional.iter().map(String::as_str))
                .collect::<Vec<_>>();
            let risk = bool_arg(a, "risk", false)?;
            let opts = BlastRadiusOptions {
                max_depth: number("depth", 8, 1, 32)?,
                max_nodes: nodes("max_nodes", 200)?,
                include_structural: bool_arg(a, "include_structural", false)?,
            };
            render(&|| {
                Ok(engine
                    .blast_radius_many(&roots, opts.clone())?
                    .render_named(risk))
            })?
        }
        "kg_callchain" => {
            allowed("named", &["from", "to", "max_depth", "max_paths"])?;
            let from = required("from")?;
            let to = required("to")?;
            let opts = CallchainOptions {
                max_depth: number("max_depth", 8, 1, 32)?,
                max_paths: number("max_paths", 1, 1, 5)?,
            };
            render(&|| Ok(engine.callchain(&from, &to, opts.clone())?.render_named()))?
        }
        _ => return Err(format!("no focused view for '{name}'")),
    };
    if hit {
        return Ok(ToolOutcome::text("unchanged".into()));
    }
    let mut text = text;
    text.retain(|ch| !is_bidi_control(ch));
    if let Some((token, stale)) = state {
        text.insert_str(0, &format!("state: {token} (stale={stale})\n"));
    }
    let mut outcome = ToolOutcome::text(text);
    outcome.truncated = outcome
        .text
        .lines()
        .any(|line| line.starts_with("[truncated"));
    Ok(truncate_outcome_with_budget(outcome, limit))
}

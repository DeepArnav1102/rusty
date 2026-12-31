use anyhow::Result;
use serde_json::{Value, json};

pub(crate) enum Diagnostic {
    Verify,
    Recover { dry_run: bool },
}

impl Diagnostic {
    pub(crate) fn run(self, json: bool) -> Result<()> {
        let mut report = json!({
            "operation":match self {Self::Verify=>"verify",Self::Recover{..}=>"recover"},
            "dry_run":matches!(self,Self::Recover{dry_run:true}),
            "available":cfg!(feature="knowledge-graph"),
            "error":null,
        });
        let result = self.inspect(&mut report);
        if json {
            report["ok"] = result.is_ok().into();
            if let Err(error) = &result {
                report["error"] = format!("{error:#}").into();
            }
            println!("{report}");
        } else if let Ok(text) = &result {
            println!("{text}");
        }
        result.map(|_| ())
    }

    #[cfg(not(feature = "knowledge-graph"))]
    fn inspect(self, _: &mut Value) -> Result<String> {
        Err(super::unavailable())
    }

    #[cfg(feature = "knowledge-graph")]
    fn inspect(self, report: &mut Value) -> Result<String> {
        use anyhow::ensure;
        let repo = crate::state::Repository::discover()?;
        ensure!(
            repo.root != repo.rusty_dir,
            "Command requires a working tree (bare repository)"
        );
        let p = &repo.rusty_dir;
        let _lock = if matches!(self, Self::Recover { dry_run: false }) {
            Some(crate::repository::write_lock(p)?)
        } else {
            None
        };
        let config = super::requested_config(p);
        ensure!(config.enabled, "knowledge graph is disabled");
        let settings = config.engine_config();
        let live = settings.resolve_graph_path(&repo.root);
        report["store"] = live.display().to_string().into();
        let dir = settings.resolve_store_dir(&repo.root);
        ensure!(
            dir.is_dir() && !dir.is_symlink(),
            "knowledge graph is not initialized at {}",
            dir.display()
        );
        kg::repository::inspect_manifest(&dir)?;
        if let Self::Recover { dry_run } = self {
            let recovered = kg::Engine::recover_checked(&repo.root, settings, dry_run)
                .inspect_err(|error| {
                    if let Some(source) = error.downcast_ref::<kg::engine::RecoverySourceError>() {
                        report["source"] = source.0.display().to_string().into();
                    }
                })?;
            report["source"] = recovered.source.display().to_string().into();
            report["records"] = serde_json::to_value(recovered.records)?;
            report["last_commit"] = recovered.last_commit.into();
            report["restored"] = (!dry_run).into();
            let action = if dry_run {
                "Would recover"
            } else {
                "Recovered"
            };
            return Ok(format!(
                "{action} graph from {}; run `rusty graph verify` after recovery to check coverage",
                recovered.source.display()
            ));
        }
        ensure!(
            std::fs::symlink_metadata(&live)?.is_file(),
            "expected a regular graph database file"
        );
        let engine = kg::Engine::open_readonly(&repo.root, settings)?;
        let store = engine.store();
        let records = store.verify()?;
        report["records"] = serde_json::to_value(records)?;
        let head = crate::repository::get_head_commit(p)?;
        report["last_commit"] = store.last_commit()?.into();
        report["head"] = json!(head);
        let fresh = super::hooks::fresh(p, &config, store, head.as_deref())?;
        report["stale"] = (!fresh).into();
        ensure!(
            fresh,
            "graph records verified but committed coverage is incomplete or stale; inspect `rusty graph status`"
        );
        Ok(format!(
            "Verified {} files, {} nodes, {} edges",
            records.files, records.nodes, records.edges
        ))
    }
}

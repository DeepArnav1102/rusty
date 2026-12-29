use super::IgnoreEngine;
use anyhow::{Context, Result};
use std::path::Path;
use walkdir::WalkDir;

impl IgnoreEngine {
    /// List non-ignored files under `start`, repo-relative and sorted.
    pub fn discover(&mut self, start: &Path) -> Result<Vec<String>> {
        let use_ignore = self.config.use_ignore;
        self.discover_with(start, use_ignore)
    }

    /// List every file under `start`, including ignored ones. Internal paths are
    /// still pruned. Used by `status --ignored`.
    pub fn discover_all(&mut self, start: &Path) -> Result<Vec<String>> {
        self.discover_with(start, false)
    }

    fn discover_with(&mut self, start: &Path, use_ignore: bool) -> Result<Vec<String>> {
        let root = self.root.clone();
        let mut files = Vec::new();

        let walker = WalkDir::new(start)
            .follow_links(false)
            .into_iter()
            .filter_entry(|entry| {
                if entry.depth() == 0 {
                    return true;
                }
                if entry.file_type().is_dir() && crate::repository::bare_layout(entry.path()) {
                    return false;
                }
                let relative = match entry.path().strip_prefix(&root) {
                    Ok(path) => path.to_string_lossy().replace('\\', "/"),
                    Err(_) => return true,
                };
                if relative.is_empty() {
                    return true;
                }
                if IgnoreEngine::is_internal_path(&relative) {
                    return false;
                }
                !use_ignore || !self.is_ignored(&relative, entry.file_type().is_dir())
            });

        for entry in walker {
            let entry = entry?;
            if !entry.file_type().is_file() {
                continue;
            }
            let relative = entry
                .path()
                .strip_prefix(&root)
                .with_context(|| {
                    format!("path is outside the repository: {}", entry.path().display())
                })?
                .to_string_lossy()
                .replace('\\', "/");
            files.push(relative);
        }

        files.sort();
        Ok(files)
    }
}

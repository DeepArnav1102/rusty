/// Revert shares cherry-pick's replay and recovery path with reversed snapshots.
pub(crate) fn message(subject: &str, id: &str) -> String {
    format!("Revert \"{subject}\"\n\nThis reverts {id}.")
}

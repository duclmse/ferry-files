use crate::error::Result;
use crate::store::{Condition, DupeKind, FileRecord, FileStore};

/// Find duplicate files grouped by `kind`.
pub fn find_dupes(
    store: &FileStore,
    kind: DupeKind,
    extra_conditions: &[Condition],
    limit: usize,
) -> Result<Vec<FileRecord>> {
    store.find_dupes(kind, extra_conditions, limit)
}

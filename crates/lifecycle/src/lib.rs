pub mod participants;
pub mod selectors;
pub use participants::*;
pub use selectors::*;
pub mod deletion;
pub use deletion::*;
mod deletion_replay;
pub mod backup;
pub mod managed_backup;
pub mod export;
pub use backup::*;
pub use export::*;
pub mod restore;
pub mod retention;
pub mod temporary_scope;

/// The single supported LIF schema chain. Portable import was already version
/// 2 before retention was introduced; callers must not assemble conflicting
/// subsets with the same owner/version.
pub fn migrations() -> [memoweave_storage::Migration; 9] {
    [
        migration(),
        portable_migration(),
        retention::retention_migration(),
        temporary_scope::temporary_scope_migration(),
        retention::text_cleanup_receipts_migration(),
        retention::retention_history_migration(),
        retention::text_cleanup_schedule_migration(),
        retention::retention_devices_migration(),
        migration_deletion_migration(),
    ]
}

#[derive(Debug, thiserror::Error)]
pub enum LifecycleError {
    #[error("invalid lifecycle request")]
    Invalid,
    #[error("lifecycle scope or catalog changed")]
    Stale,
    #[error("persistent derived type has no complete lifecycle participant")]
    Unsupported,
    #[error("lifecycle persistence failed")]
    Persistence,
    #[error("lifecycle request is not authorized")]
    NotAuthorized,
}

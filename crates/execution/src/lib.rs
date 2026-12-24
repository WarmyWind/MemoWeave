//! Execution contracts. A backend draft is not a verified file or business result.
pub mod contracts;
pub use contracts::*;
pub mod run_state;
pub use run_state::*;
pub mod adapters;
pub use adapters::codex::*;
#[cfg(windows)]
pub mod artifacts;
pub mod native_files;
pub mod verification;
#[cfg(windows)]
pub mod copy_proof;
#[cfg(windows)]
pub use artifacts::*;
#[cfg(windows)]
pub mod handoff;
#[cfg(windows)]
pub mod window_control;

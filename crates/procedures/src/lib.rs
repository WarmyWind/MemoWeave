//! Evidence-backed method knowledge. No filesystem, model, capture or execution
//! adapter is exposed by this module's contracts.
pub mod contracts;
pub use contracts::*;
pub mod examples;
pub use examples::*;
pub mod extraction;
pub use extraction::*;
pub mod parameters;
pub use parameters::*;
pub mod context_contributor;
pub use context_contributor::*;
pub mod method_store;
pub use method_store::*;
pub mod lifecycle;
pub mod recovery;

#[derive(Debug, thiserror::Error)]
pub enum ProcedureError {
    #[error("invalid method definition or state transition")]
    Invalid,
    #[error("method revision or source changed")]
    Stale,
    #[error("method evidence is unavailable")]
    Unavailable,
    #[error("explicit confirmation is required")]
    ConfirmationRequired,
    #[error("method storage is unavailable")]
    Persistence,
}

//! Cancellable provider for business ports. OPS binds one immutable job permit.
use crate::*;
use memoweave_domain::{Epochs, JobId, RevisionRef, SourceRef, Validate};
use memoweave_policy::UseScope;
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoundModelInput {
    pub source: SourceRef,
    pub revision: RevisionRef,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelJobPermit {
    pub job: JobId,
    pub epochs: Epochs,
    pub use_scope: UseScope,
    /// Includes neighboring evidence used in a correction, not just the target.
    pub inputs: Vec<BoundModelInput>,
}
pub type ModelJobGate = Arc<dyn Fn(&ModelJobPermit) -> bool + Send + Sync>;
pub struct JobBoundLocalProvider {
    local: Arc<LocalProvider>,
    permit: ModelJobPermit,
    cancel: Arc<AtomicBool>,
    eligible: ModelJobGate,
    terminal: AtomicBool,
}
impl JobBoundLocalProvider {
    pub fn new(
        local: Arc<LocalProvider>,
        permit: ModelJobPermit,
        cancel: Arc<AtomicBool>,
        eligible: ModelJobGate,
    ) -> Result<Self, InferenceError> {
        permit
            .epochs
            .validate()
            .map_err(|_| InferenceError::Rejected("job epochs".into()))?;
        let mut seen = std::collections::BTreeSet::new();
        if permit.inputs.is_empty()
            || permit.inputs.len() > 128
            || permit.inputs.iter().any(|i| {
                i.source.validate().is_err()
                    || i.revision.number == 0
                    || i.revision.number > memoweave_domain::MAX_WIRE_INTEGER
                    || !seen.insert((
                        i.source.idempotency_key(),
                        i.revision.revision_id.to_string(),
                    ))
            })
        {
            return Err(InferenceError::Rejected("job inputs".into()));
        }
        if !eligible(&permit) {
            return Err(InferenceError::Cancelled);
        }
        Ok(Self {
            local,
            permit,
            cancel,
            eligible,
            terminal: AtomicBool::new(false),
        })
    }
}
impl ModelProvider for JobBoundLocalProvider {
    fn capability(&self) -> Capability {
        self.local.capability()
    }
    fn model_identity(&self) -> &str {
        self.local.model_identity()
    }
    fn request_epochs(&self, job: JobId, captured: &Epochs) -> Epochs {
        if job == self.permit.job {
            self.permit.epochs.clone()
        } else {
            captured.clone()
        }
    }
    fn infer(&self, request: &InferenceRequest) -> Result<InferenceResult, InferenceError> {
        if self.terminal.load(Ordering::Acquire) {
            return Err(InferenceError::Cancelled);
        }
        if request.request_id != self.permit.job
            || request.epochs != self.permit.epochs
            || request.use_scope != self.permit.use_scope
            || !self
                .permit
                .inputs
                .iter()
                .any(|i| i.source == request.source && i.revision == request.input_revision)
        {
            return Err(InferenceError::Rejected(
                "request outside job permit".into(),
            ));
        }
        let result = self.local.infer_checked(request, &self.cancel, || {
            if self.terminal.load(Ordering::Acquire) || !(self.eligible)(&self.permit) {
                self.terminal.store(true, Ordering::Release);
                false
            } else {
                true
            }
        });
        if self.terminal.load(Ordering::Acquire) || matches!(result, Err(InferenceError::Cancelled))
        {
            self.terminal.store(true, Ordering::Release);
            return Err(InferenceError::Cancelled);
        }
        result
    }
}

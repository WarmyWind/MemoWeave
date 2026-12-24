//! Concrete feedback command adapters. Startup/UI composition supplies only
//! explicitly selected, current user commands; models cannot install handlers.
use memoweave_identity::revisions::{IdentityCorrectionCommand, IdentityStore};
use memoweave_memory::{MemoryError, feedback::*};
use memoweave_tasks::{TaskRepository, TaskUserCommand};
use memoweave_understanding::{outcomes::OutcomeStore, project_reviews::ProjectReviewCommand};
use std::sync::Arc;
pub struct IdentityFeedbackHandler {
    store: Arc<IdentityStore>,
    command: IdentityCorrectionCommand,
}
impl IdentityFeedbackHandler {
    pub fn new(store: Arc<IdentityStore>, command: IdentityCorrectionCommand) -> Self {
        Self { store, command }
    }
}
impl FeedbackCommandHandler for IdentityFeedbackHandler {
    fn owner(&self) -> FeedbackOwner {
        FeedbackOwner::Idn
    }
    fn command_sha256(&self) -> Result<String, MemoryError> {
        feedback_payload_hash(&self.command)
    }
    fn apply(&self, live: FeedbackLive) -> Result<FeedbackApplied, MemoryError> {
        let result = self
            .store
            .correct_guarded(self.command.clone(), live.as_ref())
            .map_err(|_| MemoryError::Unavailable)?;
        Ok(FeedbackApplied {
            owner: FeedbackOwner::Idn,
            operation: result.operation,
            revision: result.revision,
            requires_reassessment: result.requires_dependency_reassessment,
            context_current: live(),
        })
    }
}
pub struct TaskFeedbackHandler {
    store: Arc<TaskRepository>,
    command: TaskUserCommand,
}
pub struct ProjectFeedbackHandler {
    store: Arc<OutcomeStore>,
    command: ProjectReviewCommand,
}
impl ProjectFeedbackHandler {
    pub fn new(store: Arc<OutcomeStore>, command: ProjectReviewCommand) -> Self {
        Self { store, command }
    }
}
impl FeedbackCommandHandler for ProjectFeedbackHandler {
    fn owner(&self) -> FeedbackOwner {
        FeedbackOwner::Und
    }
    fn command_sha256(&self) -> Result<String, MemoryError> {
        feedback_payload_hash(&self.command)
    }
    fn apply(&self, live: FeedbackLive) -> Result<FeedbackApplied, MemoryError> {
        let review = self
            .store
            .correct_project(self.command.clone(), live.as_ref())
            .map_err(|_| MemoryError::Unavailable)?;
        Ok(FeedbackApplied {
            owner: FeedbackOwner::Und,
            operation: review.command.intent.operation,
            revision: review.revision,
            requires_reassessment: true,
            context_current: live(),
        })
    }
}
impl TaskFeedbackHandler {
    pub fn new(store: Arc<TaskRepository>, command: TaskUserCommand) -> Self {
        Self { store, command }
    }
}
impl FeedbackCommandHandler for TaskFeedbackHandler {
    fn owner(&self) -> FeedbackOwner {
        FeedbackOwner::Tsk
    }
    fn command_sha256(&self) -> Result<String, MemoryError> {
        feedback_payload_hash(&self.command)
    }
    fn apply(&self, live: FeedbackLive) -> Result<FeedbackApplied, MemoryError> {
        let gate = live.clone();
        let result = self
            .store
            .command(self.command.clone(), Arc::new(move |_| gate()))
            .map_err(|_| MemoryError::Unavailable)?;
        Ok(FeedbackApplied {
            owner: FeedbackOwner::Tsk,
            operation: result.operation,
            revision: result.task,
            requires_reassessment: true,
            context_current: live(),
        })
    }
}

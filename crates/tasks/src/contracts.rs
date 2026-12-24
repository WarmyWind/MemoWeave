use memoweave_domain::calendar::CalendarResolution;
use memoweave_domain::*;
use memoweave_ingestion::EvidenceRef;
use memoweave_policy::UseScope;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    AwaitingClarification,
    Pending,
    InProgress,
    WaitingOthers,
    Blocked,
    AwaitingAcceptance,
    Completed,
    Cancelled,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Acceptance {
    Unknown,
    Accepted,
    Declined,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CompletionStandard {
    DraftReady,
    NewFileSaved,
    UserConfirmedDelivery,
    VerifiedDelivery,
    VerifiedAcceptance,
    Unspecified,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TaskDependency {
    pub description: String,
    pub resolved: Option<bool>,
    pub evidence: Vec<EvidenceRef>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Task {
    pub schema_version: u32,
    pub task_id: EntityId,
    pub revision: RevisionRef,
    pub title: String,
    pub project: Option<EntityId>,
    pub requester: Option<EntityId>,
    pub assignee: Option<EntityId>,
    pub explicit_assignment: bool,
    pub acceptance: Acceptance,
    pub state: TaskState,
    pub due_original: Option<String>,
    pub due: CalendarResolution,
    pub requirements: Vec<String>,
    pub dependencies: Vec<TaskDependency>,
    pub completion_standard: CompletionStandard,
    pub outcome_known: bool,
    pub sources: Vec<EvidenceRef>,
    pub use_scope: UseScope,
}
pub enum CompletionProof {
    ObservedOpening,
    FileExists,
    VerifiedDraftContent,
    VerifiedNewFile,
    UserConfirmedDelivery,
    VerifiedDelivery,
    VerifiedAcceptance,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TransitionGuard {
    Ordinary,
    CompletionEvidence,
    ExplicitReopen,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TransitionRule {
    pub from: TaskState,
    pub to: TaskState,
    pub guard: TransitionGuard,
}
pub fn transition_rules() -> Vec<TransitionRule> {
    use TaskState::*;
    let ordinary = [
        (AwaitingClarification, Pending),
        (AwaitingClarification, Cancelled),
        (Pending, InProgress),
        (Pending, WaitingOthers),
        (Pending, Blocked),
        (Pending, Cancelled),
        (InProgress, WaitingOthers),
        (InProgress, Blocked),
        (InProgress, AwaitingAcceptance),
        (InProgress, Cancelled),
        (WaitingOthers, Pending),
        (WaitingOthers, InProgress),
        (WaitingOthers, Blocked),
        (WaitingOthers, Cancelled),
        (Blocked, Pending),
        (Blocked, InProgress),
        (Blocked, WaitingOthers),
        (Blocked, Cancelled),
        (AwaitingAcceptance, InProgress),
        (AwaitingAcceptance, Cancelled),
    ];
    let mut rules: Vec<_> = ordinary
        .into_iter()
        .map(|(from, to)| TransitionRule {
            from,
            to,
            guard: TransitionGuard::Ordinary,
        })
        .collect();
    for from in [Pending, InProgress, AwaitingAcceptance] {
        rules.push(TransitionRule {
            from,
            to: Completed,
            guard: TransitionGuard::CompletionEvidence,
        });
    }
    rules.push(TransitionRule {
        from: Pending,
        to: AwaitingAcceptance,
        guard: TransitionGuard::CompletionEvidence,
    });
    rules.push(TransitionRule {
        from: Completed,
        to: AwaitingAcceptance,
        guard: TransitionGuard::ExplicitReopen,
    });
    for from in [Completed, Cancelled] {
        rules.push(TransitionRule {
            from,
            to: Pending,
            guard: TransitionGuard::ExplicitReopen,
        });
    }
    rules
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitialDisposition {
    pub state: TaskState,
    pub acceptance: Acceptance,
}
pub fn initial_disposition(
    explicit: bool,
    assignee_known: bool,
    is_for_user: bool,
    conditional: bool,
    acceptance: Acceptance,
) -> Option<InitialDisposition> {
    initial_state(explicit, assignee_known, is_for_user, conditional)
        .map(|state| InitialDisposition { state, acceptance })
}
pub fn initial_state(
    explicit: bool,
    assignee_known: bool,
    is_for_user: bool,
    conditional: bool,
) -> Option<TaskState> {
    if assignee_known && !is_for_user {
        return None;
    }
    Some(if !explicit || !assignee_known {
        TaskState::AwaitingClarification
    } else if conditional {
        TaskState::WaitingOthers
    } else {
        TaskState::Pending
    })
}
pub fn completion_satisfied(standard: &CompletionStandard, proof: &CompletionProof) -> bool {
    matches!(
        (standard, proof),
        (
            CompletionStandard::DraftReady,
            CompletionProof::VerifiedDraftContent
        ) | (
            CompletionStandard::NewFileSaved,
            CompletionProof::VerifiedNewFile
        ) | (
            CompletionStandard::UserConfirmedDelivery,
            CompletionProof::UserConfirmedDelivery | CompletionProof::VerifiedDelivery
        ) | (
            CompletionStandard::VerifiedDelivery,
            CompletionProof::VerifiedDelivery
        ) | (
            CompletionStandard::VerifiedAcceptance,
            CompletionProof::VerifiedAcceptance
        )
    )
}
impl Task {
    pub fn revised(
        &self,
        title: Option<String>,
        project: Option<EntityId>,
        assignee: Option<EntityId>,
    ) -> Result<Self, &'static str> {
        if self.revision.entity_id != self.task_id
            || self.revision.number == 0
            || self.revision.number >= MAX_WIRE_INTEGER
        {
            return Err("invalid_task_revision");
        }
        let mut next = self.clone();
        next.revision = RevisionRef {
            entity_id: self.task_id,
            revision_id: RevisionId::new(),
            number: self.revision.number + 1,
        };
        if let Some(title) = title {
            next.title = title;
        }
        if let Some(project) = project {
            next.project = Some(project);
        }
        if let Some(assignee) = assignee {
            next.assignee = Some(assignee);
        }
        Ok(next)
    }
}

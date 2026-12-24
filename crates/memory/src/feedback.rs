//! Feedback planning owns classification/scope, not other modules' private data.
//! A prepared value cannot be deserialized into an authorization token.
use crate::*;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_policy::UseScope;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, sync::Arc};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackKind {
    ObservationText,
    Identity,
    ProjectAssociation,
    FactCorrection,
    BusinessChange,
    TermMeaning,
    FuturePreference,
    Procedure,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FeedbackOwner {
    Ing,
    Idn,
    Und,
    Mem,
    Tsk,
    Prc,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FeedbackTarget {
    Evidence {
        reference: EvidenceRef,
    },
    Record {
        owner: FeedbackOwner,
        revision: RevisionRef,
        evidence: Vec<EvidenceRef>,
    },
    NewRule {
        evidence: Vec<EvidenceRef>,
    },
}
impl FeedbackTarget {
    fn evidence(&self) -> Vec<&EvidenceRef> {
        match self {
            Self::Evidence { reference } => vec![reference],
            Self::Record { evidence, .. } | Self::NewRule { evidence } => evidence.iter().collect(),
        }
    }
    fn revision(&self) -> Option<&RevisionRef> {
        match self {
            Self::Evidence { reference } => Some(&reference.source_revision),
            Self::Record { revision, .. } => Some(revision),
            Self::NewRule { .. } => None,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FeedbackIntent {
    pub operation: RunId,
    pub kind: FeedbackKind,
    pub target: FeedbackTarget,
    /// SHA of the concrete module command displayed by Root's review UI.
    pub change_sha256: String,
    pub use_scope: UseScope,
    pub epochs: Epochs,
    pub known_at: TimeMark,
    pub meaning_scope: Option<MeaningScope>,
    pub explicit_general_scope: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FeedbackStamp {
    pub revision: u64,
    pub epochs: Epochs,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackEffect {
    RefreshUnconfirmed,
    KeepConfirmedAndReview,
    ReextractObservation,
    InvalidateContext,
    ReviewProcedure,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FeedbackImpact {
    pub owner: FeedbackOwner,
    pub revision: RevisionRef,
    pub sources: Vec<SourceRef>,
    pub effect: FeedbackEffect,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FeedbackSnapshot {
    pub stamp: FeedbackStamp,
    pub allowed_sources: Vec<SourceRef>,
    pub impacts: Vec<FeedbackImpact>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FeedbackPreview {
    pub intent: FeedbackIntent,
    pub owner: FeedbackOwner,
    pub snapshot: FeedbackSnapshot,
}
pub struct PreparedFeedback {
    preview: FeedbackPreview,
    snapshot_sha256: String,
}
impl PreparedFeedback {
    pub fn preview(&self) -> &FeedbackPreview {
        &self.preview
    }
}
/// Root gathers current dependency metadata through module-owned public ports.
/// The revision describes the selected dependency snapshot, not unrelated writes.
pub type FeedbackReader =
    Arc<dyn Fn(&FeedbackIntent) -> Result<FeedbackSnapshot, MemoryError> + Send + Sync>;
/// Bind actual user action, current selected context, scope, payload digest,
/// epochs and run/job. This final guard must be bounded and read-only; it must
/// not re-enter a writer or an R1 repository while a module commits.
pub type FeedbackGate = Arc<dyn Fn(&FeedbackIntent, &FeedbackStamp) -> bool + Send + Sync>;
pub struct FeedbackService {
    memory: Arc<MemoryRepository>,
    read: FeedbackReader,
    gate: FeedbackGate,
}
pub type FeedbackLive = Arc<dyn Fn() -> bool + Send + Sync>;
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FeedbackApplied {
    pub owner: FeedbackOwner,
    pub operation: RunId,
    pub revision: RevisionRef,
    pub requires_reassessment: bool,
    pub context_current: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FeedbackContract {
    pub preview: FeedbackPreview,
    pub applied: FeedbackApplied,
}
/// Root installs a concrete typed adapter. Data/model output cannot install a
/// handler or turn a serialized preview into an executable command.
pub trait FeedbackCommandHandler {
    fn owner(&self) -> FeedbackOwner;
    fn command_sha256(&self) -> Result<String, MemoryError>;
    fn apply(&self, live: FeedbackLive) -> Result<FeedbackApplied, MemoryError>;
}
pub fn feedback_payload_hash(value: &impl Serialize) -> Result<String, MemoryError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(|_| MemoryError::Invalid)?)
    ))
}
impl FeedbackService {
    pub fn new(memory: Arc<MemoryRepository>, read: FeedbackReader, gate: FeedbackGate) -> Self {
        Self { memory, read, gate }
    }
    fn owner(intent: &FeedbackIntent) -> Result<FeedbackOwner, MemoryError> {
        let owner = match intent.kind {
            FeedbackKind::ObservationText => FeedbackOwner::Ing,
            FeedbackKind::Identity => FeedbackOwner::Idn,
            FeedbackKind::ProjectAssociation => FeedbackOwner::Und,
            FeedbackKind::Procedure => FeedbackOwner::Prc,
            FeedbackKind::TermMeaning | FeedbackKind::FuturePreference => FeedbackOwner::Mem,
            FeedbackKind::FactCorrection | FeedbackKind::BusinessChange => match &intent.target {
                FeedbackTarget::Record {
                    owner: FeedbackOwner::Mem,
                    ..
                } => FeedbackOwner::Mem,
                FeedbackTarget::Record {
                    owner: FeedbackOwner::Tsk,
                    ..
                } => FeedbackOwner::Tsk,
                _ => return Err(MemoryError::Invalid),
            },
        };
        match &intent.target {
            FeedbackTarget::Record {
                owner: provided,
                revision,
                ..
            } if *provided != owner
                || revision.number == 0
                || revision.number > MAX_WIRE_INTEGER =>
            {
                return Err(MemoryError::Invalid);
            }
            FeedbackTarget::NewRule { .. }
                if !matches!(
                    intent.kind,
                    FeedbackKind::TermMeaning | FeedbackKind::FuturePreference
                ) =>
            {
                return Err(MemoryError::Invalid);
            }
            FeedbackTarget::Evidence { .. }
                if !matches!(
                    intent.kind,
                    FeedbackKind::ObservationText
                        | FeedbackKind::Identity
                        | FeedbackKind::ProjectAssociation
                ) =>
            {
                return Err(MemoryError::Invalid);
            }
            _ => (),
        }
        Ok(owner)
    }
    pub fn prepare(&self, intent: FeedbackIntent) -> Result<PreparedFeedback, MemoryError> {
        let owner = Self::owner(&intent)?;
        if owner == FeedbackOwner::Mem
            && let FeedbackTarget::Record { revision, .. } = &intent.target
            && self
                .memory
                .head_revision(revision.entity_id, &intent.use_scope)?
                != *revision
        {
            return Err(MemoryError::Conflict);
        }
        if intent.epochs.validate().is_err()
            || intent.known_at.validate().is_err()
            || intent.change_sha256.len() != 64
            || !intent.change_sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(MemoryError::Invalid);
        }
        let learning = matches!(
            intent.kind,
            FeedbackKind::TermMeaning | FeedbackKind::FuturePreference
        );
        if learning != intent.meaning_scope.is_some()
            || (!learning && intent.explicit_general_scope)
        {
            return Err(MemoryError::Invalid);
        }
        if matches!(intent.use_scope, UseScope::LongTerm)
            && intent.meaning_scope == Some(MeaningScope::General)
            && !intent.explicit_general_scope
        {
            return Err(MemoryError::ReviewRequired);
        }
        let references = intent.target.evidence();
        if references.is_empty() || references.len() > 128 {
            return Err(MemoryError::Invalid);
        }
        let mut snapshot = (self.read)(&intent)?;
        snapshot
            .allowed_sources
            .sort_by_key(SourceRef::idempotency_key);
        snapshot.allowed_sources.dedup();
        for impact in &mut snapshot.impacts {
            impact.sources.sort_by_key(SourceRef::idempotency_key);
            impact.sources.dedup();
        }
        snapshot
            .impacts
            .sort_by_key(|impact| (format!("{:?}", impact.owner), impact.revision.revision_id));
        if snapshot.stamp.revision == 0
            || snapshot.stamp.revision > MAX_WIRE_INTEGER
            || snapshot.stamp.epochs != intent.epochs
            || snapshot.impacts.len() > 4096
            || snapshot.allowed_sources.len() > 10000
            || !(self.gate)(&intent, &snapshot.stamp)
        {
            return Err(MemoryError::Conflict);
        }
        let allowed = snapshot
            .allowed_sources
            .iter()
            .map(SourceRef::idempotency_key)
            .collect::<BTreeSet<_>>();
        for reference in references {
            reference.validate().map_err(|_| MemoryError::Invalid)?;
            if matches!(reference.locator,EvidenceLocator::Text{start_char,end_char,..} if end_char.saturating_sub(start_char)>8192)
                || !allowed.contains(&reference.source.idempotency_key())
            {
                return Err(MemoryError::Unavailable);
            }
            let resolved = self
                .memory
                .evidence
                .resolve(reference, &intent.use_scope)
                .map_err(|_| MemoryError::Unavailable)?;
            if resolved.current_revision != reference.source_revision {
                return Err(MemoryError::Conflict);
            }
            if intent.kind == FeedbackKind::Identity
                && !matches!(
                    resolved.source_kind,
                    SourceKind::Microphone | SourceKind::SystemAudio | SourceKind::ImportedAudio
                )
            {
                return Err(MemoryError::Invalid);
            }
        }
        let mut seen = BTreeSet::new();
        for impact in &snapshot.impacts {
            if impact.revision.number == 0
                || impact.revision.number > MAX_WIRE_INTEGER
                || impact.sources.is_empty()
                || impact.sources.len() > 128
                || impact
                    .sources
                    .iter()
                    .any(|s| !allowed.contains(&s.idempotency_key()))
                || !seen.insert((format!("{:?}", impact.owner), impact.revision.revision_id))
            {
                return Err(MemoryError::Unavailable);
            }
        }
        let hash = feedback_payload_hash(&snapshot)?;
        Ok(PreparedFeedback {
            preview: FeedbackPreview {
                intent,
                owner,
                snapshot,
            },
            snapshot_sha256: hash,
        })
    }
    pub fn revalidate(&self, prepared: &PreparedFeedback) -> Result<(), MemoryError> {
        let current = self.prepare(prepared.preview.intent.clone())?;
        if current.snapshot_sha256 != prepared.snapshot_sha256 {
            return Err(MemoryError::Conflict);
        };
        Ok(())
    }
    /// External categories are dispatched by Root to ING/IDN/UND/TSK/PRC with
    /// their actual typed commands. This service never fabricates their receipt.
    pub fn external_owner(
        &self,
        prepared: &PreparedFeedback,
    ) -> Result<FeedbackOwner, MemoryError> {
        self.revalidate(prepared)?;
        if prepared.preview.owner == FeedbackOwner::Mem {
            return Err(MemoryError::Invalid);
        };
        Ok(prepared.preview.owner.clone())
    }
    pub fn authorize_external(
        &self,
        prepared: &PreparedFeedback,
        command: &impl Serialize,
    ) -> Result<FeedbackOwner, MemoryError> {
        let owner = self.external_owner(prepared)?;
        if feedback_payload_hash(command)? != prepared.preview.intent.change_sha256 {
            return Err(MemoryError::Invalid);
        };
        Ok(owner)
    }
    pub fn dispatch_external(
        &self,
        prepared: &PreparedFeedback,
        handler: &dyn FeedbackCommandHandler,
    ) -> Result<FeedbackApplied, MemoryError> {
        let owner = self.external_owner(prepared)?;
        let intent = &prepared.preview.intent;
        if handler.owner() != owner || handler.command_sha256()? != intent.change_sha256 {
            return Err(MemoryError::Invalid);
        }
        let captured = intent.clone();
        let stamp = prepared.preview.snapshot.stamp.clone();
        let gate = self.gate.clone();
        let live: FeedbackLive = Arc::new(move || gate(&captured, &stamp));
        if !live() {
            return Err(MemoryError::Unavailable);
        }
        let mut receipt = handler.apply(live.clone())?;
        if receipt.owner != owner
            || receipt.operation != intent.operation
            || receipt.revision.number == 0
            || receipt.revision.number > MAX_WIRE_INTEGER
        {
            return Err(MemoryError::Invalid);
        }
        // Cancellation after a real commit does not undo that commit. Root
        // reports the actual result and invalidates the outdated context.
        receipt.context_current = live();
        Ok(receipt)
    }
    pub fn apply_rule(
        &self,
        prepared: &PreparedFeedback,
        command: RuleWrite,
        confirmation: EvidenceRef,
    ) -> Result<ScopedRuleView, MemoryError> {
        self.revalidate(prepared)?;
        let intent = &prepared.preview.intent;
        if prepared.preview.owner != FeedbackOwner::Mem
            || command.operation != intent.operation
            || command.use_scope != intent.use_scope
            || command.epochs != intent.epochs
            || command.known_at != intent.known_at
            || Some(&command.scope) != intent.meaning_scope.as_ref()
            || command.expected_revision.as_ref() != intent.target.revision()
            || feedback_payload_hash(&command)? != intent.change_sha256
        {
            return Err(MemoryError::Invalid);
        }
        if !matches!(
            (&intent.kind, &command.value),
            (FeedbackKind::TermMeaning, RuleValue::Term { .. })
                | (FeedbackKind::FuturePreference, RuleValue::Preference { .. })
        ) {
            return Err(MemoryError::Invalid);
        }
        self.memory.write_rule_guarded(command, confirmation, &|| {
            (self.gate)(intent, &prepared.preview.snapshot.stamp)
        })
    }
    pub fn apply_fact(
        &self,
        prepared: &PreparedFeedback,
        proposal: MemoryProposal,
    ) -> Result<ClaimRevision, MemoryError> {
        self.revalidate(prepared)?;
        let intent = &prepared.preview.intent;
        if prepared.preview.owner != FeedbackOwner::Mem
            || proposal.proposal_id != intent.operation
            || proposal.candidate.use_scope != intent.use_scope
            || proposal.epochs != intent.epochs
            || proposal.expected_revision.as_ref() != intent.target.revision()
            || feedback_payload_hash(&proposal)? != intent.change_sha256
            || !matches!(
                (&intent.kind, &proposal.kind),
                (
                    FeedbackKind::FactCorrection,
                    ProposalKind::CorrectObservation
                ) | (FeedbackKind::BusinessChange, ProposalKind::BusinessChange)
            )
        {
            return Err(MemoryError::Invalid);
        }
        self.memory
            .confirm_user_guarded(proposal, intent.known_at.clone(), &|| {
                (self.gate)(intent, &prepared.preview.snapshot.stamp)
            })
    }
}

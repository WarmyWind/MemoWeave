//! Evidence-scoped action/result facts. No model text can create tool authority.
use crate::{contributions::*, work_threads::EpisodeStore, *};
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::{EntityKind, MemoryRepository, VerificationScope};
use memoweave_policy::UseScope;
use memoweave_storage::{CommandSpec, Migration, ModuleWriter, ReadView, StorageError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};
use zeroize::{Zeroize, Zeroizing};
#[path = "outcome_lifecycle.rs"]
mod lifecycle;
#[path = "outcome_recovery.rs"]
pub(crate) mod recovery;
pub use recovery::RecoveredOutcomeReads;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EventRelation {
    Requirement,
    Action,
    Product,
    Feedback,
    Change,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EventLink {
    pub previous: EntityId,
    pub relation: EventRelation,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct OutcomeCommand {
    pub operation: JobId,
    /// Core binds this to an original logical action, not a model-generated ID.
    pub logical_action: RunId,
    pub proposal: WorkEventProposal,
    pub object: Option<RevisionRef>,
    pub links: Vec<EventLink>,
    pub epochs: Epochs,
}
#[derive(Debug, Clone)]
pub enum OutcomeActivity {
    Reported,
    Viewed,
    EditInput,
    ContentsChanged {
        before: EvidenceRef,
        after: EvidenceRef,
    },
    Artifact {
        receipt: RegisteredReceipt,
    },
    SubmissionAttempt,
    SubmissionFailure,
    UserConfirmed {
        stage: WorkStage,
    },
    TeamResult,
}
/// No Deserialize: only Core's native/source/identity/receipt registry produces
/// these facts. A generated WorkEventProposal never supplies this object.
#[derive(Debug, Clone)]
pub struct OutcomeFacts {
    pub activity: OutcomeActivity,
    pub actor: Option<EntityId>,
    pub participation: Participation,
    pub creator: CreationOrigin,
    pub extent: String,
}
pub type OutcomeGate = Arc<dyn Fn(&OutcomeCommand) -> bool + Send + Sync>;
pub type OutcomeAuthority =
    Arc<dyn Fn(&OutcomeCommand) -> Result<OutcomeFacts, UnderstandingError> + Send + Sync>;
pub type OutcomeClock = Arc<dyn Fn() -> TimeMark + Send + Sync>;
type DerivedOutcome = (
    WorkEventProposal,
    ContributionRecord,
    Vec<String>,
    OccurrenceTime,
    Option<VerificationScope>,
);
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorkEventRecord {
    #[serde(default)]
    pub project_review: Option<RevisionRef>,
    #[serde(default)]
    pub project_review_confirmation: Option<EvidenceRef>,
    pub id: EntityId,
    pub command: OutcomeCommand,
    pub event: WorkEventProposal,
    pub contribution: ContributionRecord,
    pub occurred: OccurrenceTime,
    pub known_at: TimeMark,
    pub canonical_groups: Vec<String>,
    #[serde(default)]
    pub verification_scope: Option<VerificationScope>,
    pub adds_independent_support: bool,
    pub fingerprint: String,
    #[serde(default = "legacy_fingerprint_version")]
    pub fingerprint_version: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventSnapshotPointer {
    pub id: EntityId,
    pub project: Option<EntityId>,
    pub occurred: OccurrenceTime,
    pub known_at: TimeMark,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventIdSnapshot {
    pub matched: Vec<EventSnapshotPointer>,
    pub unknown_occurrence: Vec<EventSnapshotPointer>,
}
fn legacy_fingerprint_version() -> u32 {
    1
}
impl Drop for WorkEventRecord {
    fn drop(&mut self) {
        self.contribution.extent.zeroize();
        for e in &mut self.event.evidence {
            if let Some(q) = &mut e.exact_quote {
                q.zeroize();
            }
        }
        for e in &mut self.command.proposal.evidence {
            if let Some(q) = &mut e.exact_quote {
                q.zeroize();
            }
        }
    }
}
impl WorkEventRecord {
    pub fn supporting_evidence(&self) -> Vec<EvidenceRef> {
        self.event
            .evidence
            .iter()
            .map(|f| f.reference.clone())
            .chain(self.project_review_confirmation.iter().cloned())
            .collect()
    }
    /// Original-action idempotency and current projection freshness are
    /// different. Consumers cache this token after a human association edit.
    pub fn current_token(&self) -> String {
        format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(&self.fingerprint, &self.project_review))
                    .expect("data-only work event token")
            )
        )
    }
}
pub fn outcome_migration() -> Migration {
    Migration {
        owner: "UND",
        version: 2,
        tables: &["und_work_events"],
        sql: include_str!("../migrations/002_outcomes.sql"),
    }
}
pub fn outcome_lookup_migration() -> Migration {
    Migration {
        owner: "UND",
        version: 6,
        tables: &["und_work_event_lookup"],
        sql: include_str!("../migrations/006_outcome_lookup.sql"),
    }
}
pub fn stage_confirmation(command: &OutcomeCommand, stage: &WorkStage) -> String {
    json!({"action":"confirm_work_stage","logical_action":command.logical_action,"stage":stage,
        "actor":command.proposal.actor,"object":command.object,"extent":"this_action_only"})
    .to_string()
}
pub struct OutcomeStore {
    writer: ModuleWriter,
    reader: ReadView,
    indexed_lookup: bool,
    sources: Arc<SourceStore>,
    episodes: Arc<EpisodeStore>,
    memory: Arc<MemoryRepository>,
    owner: EntityId,
    gate: OutcomeGate,
    event_read: Arc<dyn Fn(EntityId) -> bool + Send + Sync>,
    authority: OutcomeAuthority,
    clock: OutcomeClock,
    edits: Mutex<()>,
    temporary: Mutex<BTreeMap<RunId, BTreeMap<String, WorkEventRecord>>>,
    project_reviews: Option<Arc<crate::project_reviews::ProjectReviewStore>>,
    pub(crate) recovery: Option<recovery::RecoveredEventAccess>,
}
fn fail(_: impl std::fmt::Display) -> UnderstandingError {
    UnderstandingError::Persistence
}
fn fingerprint(
    command: &OutcomeCommand,
    event: &WorkEventProposal,
    contribution: &ContributionRecord,
    groups: &[String],
    verification_scope: &Option<VerificationScope>,
    version: u32,
) -> Result<String, UnderstandingError> {
    // Retry envelope IDs are not additional business observations.
    let mut input = serde_json::to_value(command).map_err(fail)?;
    input.as_object_mut().unwrap().remove("operation");
    input.as_object_mut().unwrap().remove("epochs");
    input["proposal"]
        .as_object_mut()
        .unwrap()
        .remove("proposal_id");
    let mut event = serde_json::to_value(event).map_err(fail)?;
    event.as_object_mut().unwrap().remove("proposal_id");
    let bytes = Zeroizing::new(
        match version {
            1 => serde_json::to_vec(&(input, event, contribution, groups)),
            2 => serde_json::to_vec(&(input, event, contribution, groups, verification_scope)),
            _ => return Err(UnderstandingError::Invalid),
        }
        .map_err(fail)?,
    );
    Ok(format!("{:x}", Sha256::digest(bytes.as_slice())))
}
impl OutcomeStore {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        writer: ModuleWriter,
        reader: ReadView,
        sources: Arc<SourceStore>,
        episodes: Arc<EpisodeStore>,
        memory: Arc<MemoryRepository>,
        owner: EntityId,
        gate: OutcomeGate,
        authority: OutcomeAuthority,
        clock: OutcomeClock,
    ) -> Self {
        let indexed_lookup = reader.query(|db| db.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type='table' AND name='und_work_event_lookup')",
            [], |row| row.get::<_, bool>(0),
        )).unwrap_or(false);
        Self {
            writer,
            reader,
            indexed_lookup,
            sources,
            episodes,
            memory,
            owner,
            gate,
            event_read: Arc::new(|_| true),
            authority,
            clock,
            edits: Mutex::new(()),
            temporary: Mutex::new(BTreeMap::new()),
            project_reviews: None,
            recovery: None,
        }
    }
    pub fn with_project_reviews(
        mut self,
        reviews: Arc<crate::project_reviews::ProjectReviewStore>,
    ) -> Self {
        self.project_reviews = Some(reviews);
        self
    }
    pub fn with_event_read_gate(mut self, gate: Arc<dyn Fn(EntityId) -> bool + Send + Sync>) -> Self {
        self.event_read = gate;
        self
    }
    pub fn project_correction_available(&self) -> bool {
        self.project_reviews.is_some()
    }
    pub fn correct_project(
        &self,
        command: crate::project_reviews::ProjectReviewCommand,
        live: &dyn Fn() -> bool,
    ) -> Result<crate::project_reviews::ProjectReview, UnderstandingError> {
        let _edit = self.edits.lock().map_err(fail)?;
        let target = self.checked_original(
            self.raw_event(command.intent.event, &command.intent.use_scope)?,
            &command.intent.epochs,
        )?;
        let epochs = command.intent.epochs.clone();
        self.project_reviews
            .as_ref()
            .ok_or(UnderstandingError::Unavailable)?
            .correct(&target, command, &|| {
                live() && self.checked_original(target.clone(), &epochs).is_ok()
            })
    }
    pub(crate) fn validate_outcome_entities(
        memory: &MemoryRepository,
        command: &OutcomeCommand,
    ) -> Result<(), UnderstandingError> {
        for (id, kind) in [
            (command.proposal.actor, EntityKind::Person),
            (command.proposal.project, EntityKind::Project),
            (
                command.object.as_ref().map(|r| r.entity_id),
                EntityKind::Artifact,
            ),
        ] {
            if let Some(id) = id
                && memory
                    .resolve_entity(id)
                    .map_err(|_| UnderstandingError::Unavailable)?
                    .entity
                    .kind
                    != kind
            {
                return Err(UnderstandingError::Invalid);
            }
        }
        Ok(())
    }

    fn derive(&self, command: &OutcomeCommand) -> Result<DerivedOutcome, UnderstandingError> {
        if !(self.gate)(command)
            || !crate::lifecycle::references_allowed(
                &self.reader,
                &command
                    .proposal
                    .evidence
                    .iter()
                    .map(|f| &f.reference)
                    .collect::<Vec<_>>(),
            )
            || command.epochs.validate().is_err()
            || command.links.len() > 32
            || command.proposal.evidence.is_empty()
            || command.proposal.evidence.len() > 64
            || matches!(
                command.proposal.origin,
                ObservationOrigin::ModelInference | ObservationOrigin::SelfReplay
            )
        {
            return Err(UnderstandingError::Unavailable);
        }
        let scope = &command.proposal.use_scope;
        let facts = (self.authority)(command)?;
        if facts.actor != command.proposal.actor {
            return Err(UnderstandingError::Invalid);
        }
        Self::validate_outcome_entities(&self.memory, command)?;
        if command
            .object
            .as_ref()
            .is_some_and(|r| r.number == 0 || r.number > MAX_WIRE_INTEGER)
        {
            return Err(UnderstandingError::Invalid);
        }
        let episode = self.episodes.episode(command.proposal.episode_id, scope)?;
        if !command
            .proposal
            .evidence
            .iter()
            .any(|e| episode.record.episode.observations.contains(&e.reference))
        {
            return Err(UnderstandingError::Invalid);
        }
        if let Some(thread) = command.proposal.thread_id {
            let record = self.episodes.thread(thread, scope)?;
            if record.thread.project != command.proposal.project
                || !record
                    .thread
                    .episodes
                    .contains(&command.proposal.episode_id)
            {
                return Err(UnderstandingError::Invalid);
            }
        }
        let mut event = command.proposal.clone();
        let mut receipts = vec![];
        match &facts.activity {
            OutcomeActivity::Reported => {
                if !event.model_generated
                    || event.level != EvidenceLevel::Reported
                    || matches!(
                        event.origin,
                        ObservationOrigin::ToolReceipt | ObservationOrigin::UserConfirmation
                    )
                {
                    return Err(UnderstandingError::UnsupportedVerification);
                }
                event.validate_from_model(self.sources.as_ref())?;
            }
            OutcomeActivity::Viewed
            | OutcomeActivity::EditInput
            | OutcomeActivity::ContentsChanged { .. }
            | OutcomeActivity::SubmissionAttempt
            | OutcomeActivity::SubmissionFailure => {
                if event.origin != ObservationOrigin::VisibleState || event.model_generated {
                    return Err(UnderstandingError::UnsupportedVerification);
                }
                event.stage = match facts.activity {
                    OutcomeActivity::Viewed => WorkStage::Viewed,
                    OutcomeActivity::EditInput => WorkStage::Editing,
                    OutcomeActivity::ContentsChanged { .. } => WorkStage::ContentsChanged,
                    OutcomeActivity::SubmissionAttempt => WorkStage::SubmissionAttempted,
                    _ => WorkStage::SubmissionFailed,
                };
                event.level = EvidenceLevel::Observed;
                event.claimed_receipt = None;
                if let OutcomeActivity::ContentsChanged { before, after } = &facts.activity {
                    if command.object.is_none() || before == after {
                        return Err(UnderstandingError::Invalid);
                    }
                    let a = self
                        .sources
                        .resolve(before, scope)
                        .map_err(|_| UnderstandingError::Unavailable)?;
                    let b = self
                        .sources
                        .resolve(after, scope)
                        .map_err(|_| UnderstandingError::Unavailable)?;
                    if a.current_revision != before.source_revision
                        || b.current_revision != after.source_revision
                        || a.exact_text.is_none()
                        || b.exact_text.is_none()
                        || a.exact_text == b.exact_text
                    {
                        return Err(UnderstandingError::Invalid);
                    }
                    for reference in [before, after] {
                        if !event.evidence.iter().any(|e| e.reference == *reference) {
                            event.evidence.push(FieldEvidence {
                                field: "visible_change".into(),
                                reference: reference.clone(),
                                exact_quote: None,
                            });
                        }
                    }
                }
            }
            OutcomeActivity::Artifact { receipt } => {
                if event.origin != ObservationOrigin::ToolReceipt
                    || event.model_generated
                    || event.claimed_receipt != Some(receipt.id)
                {
                    return Err(UnderstandingError::UnsupportedVerification);
                }
                event.stage = match receipt.scope {
                    VerificationScope::FileExists => WorkStage::ArtifactAvailable,
                    VerificationScope::FileBytesMatch | VerificationScope::DocumentReadBack => {
                        WorkStage::SavedCopy
                    }
                    VerificationScope::DeliveryReceipt => WorkStage::Delivered,
                    VerificationScope::AcceptanceReceipt => WorkStage::Accepted,
                };
                event.level = EvidenceLevel::ToolVerified;
                receipts.push(receipt.clone());
            }
            OutcomeActivity::UserConfirmed { stage } => {
                if event.origin != ObservationOrigin::UserConfirmation || event.model_generated {
                    return Err(UnderstandingError::UnsupportedVerification);
                }
                let wanted = stage_confirmation(command, stage);
                let supported = event.evidence.iter().any(|e| {
                    self.sources.resolve(&e.reference, scope).is_ok_and(|r| {
                        r.source_kind == SourceKind::UserCorrection
                            && r.exact_text.as_deref() == Some(&wanted)
                    })
                });
                if !supported {
                    return Err(UnderstandingError::Invalid);
                }
                event.stage = stage.clone();
                event.level = EvidenceLevel::UserConfirmed;
                event.claimed_receipt = None;
            }
            OutcomeActivity::TeamResult => {
                if facts.participation != Participation::TeamResult {
                    return Err(UnderstandingError::Invalid);
                }
                event.level = EvidenceLevel::Reported;
                event.claimed_receipt = None;
            }
        }
        // A cursor/edit gesture alone cannot establish authored content.
        if matches!(facts.activity, OutcomeActivity::Artifact { .. })
            && facts.creator == CreationOrigin::Human
            && matches!(
                facts.participation,
                Participation::LocalEdit | Participation::DraftCreation
            )
        {
            return Err(UnderstandingError::Invalid);
        }
        if matches!(
            facts.activity,
            OutcomeActivity::Viewed | OutcomeActivity::EditInput | OutcomeActivity::Reported
        ) && matches!(
            facts.participation,
            Participation::LocalEdit | Participation::DraftCreation
        ) {
            return Err(UnderstandingError::Invalid);
        }
        let mut groups = BTreeSet::new();
        let mut occurred = None;
        for field in &event.evidence {
            let resolved = self
                .sources
                .resolve(&field.reference, scope)
                .map_err(|_| UnderstandingError::Unavailable)?;
            if resolved.current_revision != field.reference.source_revision {
                return Err(UnderstandingError::Unavailable);
            }
            let kind_ok = match event.origin {
                ObservationOrigin::VisibleState => resolved.source_kind == SourceKind::Screen,
                ObservationOrigin::UserConfirmation => {
                    resolved.source_kind == SourceKind::UserCorrection
                }
                ObservationOrigin::ToolReceipt => resolved.source_kind == SourceKind::AgentArtifact,
                ObservationOrigin::Utterance => matches!(
                    resolved.source_kind,
                    SourceKind::Microphone | SourceKind::SystemAudio | SourceKind::ImportedAudio
                ),
                ObservationOrigin::ImportedMaterial => matches!(
                    resolved.source_kind,
                    SourceKind::ImportedDocument | SourceKind::ImportedImage
                ),
                _ => false,
            };
            if !kind_ok {
                return Err(UnderstandingError::Invalid);
            }
            if occurred.is_none() {
                occurred = Some(resolved.time.occurred.clone());
            }
            groups.insert(resolved.canonical_group);
        }
        let contribution = bounded_contribution(
            facts.actor,
            self.owner,
            facts.participation,
            facts.creator,
            &facts.extent,
            event.evidence.iter().map(|e| e.reference.clone()).collect(),
        )?;
        event.contribution = contribution.kind.clone();
        if event.contribution == Contribution::TeamOutcome {
            event.actor = None;
        }
        event.validate(self.sources.as_ref(), &receipts)?;
        if !(self.gate)(command) {
            return Err(UnderstandingError::Unavailable);
        }
        Ok((
            event,
            contribution,
            groups.into_iter().collect(),
            occurred.ok_or(UnderstandingError::Invalid)?,
            receipts.first().map(|r| r.scope.clone()),
        ))
    }
    fn raw_by_action(
        &self,
        key: &str,
        scope: &UseScope,
    ) -> Result<Option<WorkEventRecord>, UnderstandingError> {
        if let UseScope::RunOnly { run_id } = scope {
            return Ok(self
                .temporary
                .lock()
                .map_err(fail)?
                .get(run_id)
                .and_then(|r| r.get(key))
                .cloned());
        }
        let rows = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT record_json FROM und_work_events WHERE action_key=?1",
                    [key],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(fail)?;
        rows.first()
            .map(|raw| serde_json::from_str(raw).map_err(fail))
            .transpose()
    }
    pub fn adopt(&self, command: OutcomeCommand) -> Result<WorkEventRecord, UnderstandingError> {
        let _edit = self.edits.lock().map_err(fail)?;
        let (event, contribution, groups, occurred, verification_scope) = self.derive(&command)?;
        let hash = fingerprint(
            &command,
            &event,
            &contribution,
            &groups,
            &verification_scope,
            2,
        )?;
        let key = command.logical_action.to_string();
        if let Some(old) = self.raw_by_action(&key, &event.use_scope)? {
            if old.fingerprint
                != fingerprint(
                    &command,
                    &event,
                    &contribution,
                    &groups,
                    &verification_scope,
                    old.fingerprint_version,
                )?
            {
                return Err(UnderstandingError::Invalid);
            }
            return self.checked(old, &command.epochs);
        }
        let mut parents = BTreeSet::new();
        for link in &command.links {
            if !parents.insert(link.previous) {
                return Err(UnderstandingError::Invalid);
            }
            let previous = self.event(link.previous, &event.use_scope, &command.epochs)?;
            if previous.event.project != event.project {
                return Err(UnderstandingError::Invalid);
            }
        }
        let row = WorkEventRecord {
            project_review: None,
            project_review_confirmation: None,
            id: EntityId::new(),
            command: command.clone(),
            event,
            contribution,
            occurred,
            known_at: (self.clock)(),
            canonical_groups: groups,
            verification_scope,
            // Derived work events are projections of observations/receipts.
            // Retrieving a projection never creates another supporting source.
            adds_independent_support: false,
            fingerprint: hash.clone(),
            fingerprint_version: 2,
        };
        if row.known_at.validate().is_err() {
            return Err(UnderstandingError::Invalid);
        }
        if let UseScope::RunOnly { run_id } = row.event.use_scope {
            if self.derive(&command).is_err() {
                return Err(UnderstandingError::Unavailable);
            }
            let mut runs = self.temporary.lock().map_err(fail)?;
            if runs.len() >= 64 && !runs.contains_key(&run_id) {
                return Err(UnderstandingError::Unavailable);
            }
            let run = runs.entry(run_id).or_default();
            if run.len() >= 4096 {
                return Err(UnderstandingError::Unavailable);
            }
            run.insert(key, row.clone());
            return Ok(row);
        }
        let encoded = Zeroizing::new(serde_json::to_string(&row).map_err(fail)?);
        let occurred_ms = match &row.occurred {
            OccurrenceTime::Known { at } => Some(at.utc.timestamp_millis()),
            _ => None,
        };
        self.writer
            .command(
                &CommandSpec {
                    idempotency_key: format!("und:outcome:{key}"),
                    input_hash: hash,
                    epochs: command.epochs.clone(),
                    compare_and_swap: vec![],
                },
                || {
                    self.derive(&command)
                        .map(|_| ())
                        .map_err(|_| StorageError::Rejected("outcome_gate_changed".into()))
                },
                |tx| {
                    tx.execute(
                        "INSERT INTO und_work_events VALUES(?1,?2,?3,?4,?5,?6)",
                        rusqlite::params![
                            row.id.to_string(),
                            key,
                            row.event.project.map(|id| id.to_string()),
                            occurred_ms,
                            row.known_at.utc.timestamp_millis(),
                            encoded.as_str()
                        ],
                    )?;
                    tx.emit(
                        "understanding.work_event.created",
                        json!({"event":row.id,"stage":row.event.stage,"level":row.event.level}),
                    )?;
                    Ok(json!({"event":row.id}))
                },
            )
            .map_err(fail)?;
        self.checked(row, &command.epochs)
    }
    fn checked(
        &self,
        row: WorkEventRecord,
        epochs: &Epochs,
    ) -> Result<WorkEventRecord, UnderstandingError> {
        let mut row = self.project_projection(self.checked_original(row, epochs)?, None)?;
        self.restrict_recovered_links(&mut row, epochs, None);
        Ok(row)
    }
    fn project_projection(
        &self,
        mut row: WorkEventRecord,
        known_at: Option<&TimeMark>,
    ) -> Result<WorkEventRecord, UnderstandingError> {
        if let Some(store) = &self.project_reviews
            && let Some(review) = store.current(row.id, &row.event.use_scope, known_at)?
        {
            if review.command.intent.expected_fingerprint != row.fingerprint {
                return Err(UnderstandingError::Unavailable);
            }
            row.event.project = review.command.intent.project;
            row.project_review_confirmation = Some(review.command.confirmation.clone());
            row.project_review = Some(review.revision);
        }
        Ok(row)
    }
    pub(super) fn checked_original(
        &self,
        mut row: WorkEventRecord,
        epochs: &Epochs,
    ) -> Result<WorkEventRecord, UnderstandingError> {
        if epochs.validate().is_err() || !(self.event_read)(row.id) {
            return Err(UnderstandingError::Unavailable);
        }
        if self.uses_recovered_read(row.id) {
            self.check_recovered(&row, epochs, None)?;
            return Ok(row);
        }
        let mut current = row.command.clone();
        current.epochs = epochs.clone();
        let (event, contribution, groups, _, verification_scope) = self.derive(&current)?;
        if fingerprint(
            &current,
            &event,
            &contribution,
            &groups,
            &verification_scope,
            row.fingerprint_version,
        )? != row.fingerprint
        {
            return Err(UnderstandingError::Unavailable);
        }
        if row.fingerprint_version == 1 {
            row.verification_scope = None;
        }
        Ok(row)
    }
    pub fn event(
        &self,
        id: EntityId,
        scope: &UseScope,
        epochs: &Epochs,
    ) -> Result<WorkEventRecord, UnderstandingError> {
        self.checked(self.raw_event(id, scope)?, epochs)
    }
    pub fn event_as_known(
        &self,
        id: EntityId,
        scope: &UseScope,
        epochs: &Epochs,
        known_at: &TimeMark,
    ) -> Result<WorkEventRecord, UnderstandingError> {
        known_at
            .validate()
            .map_err(|_| UnderstandingError::Invalid)?;
        let row = self.raw_event(id, scope)?;
        if row.known_at.utc > known_at.utc {
            return Err(UnderstandingError::Unavailable);
        }
        let checked = if self.uses_recovered_read(row.id) {
            self.check_recovered(&row, epochs, Some(known_at))?;
            row
        } else {
            self.checked_original(row, epochs)?
        };
        let mut row = self.project_projection(checked, Some(known_at))?;
        self.restrict_recovered_links(&mut row, epochs, Some(known_at));
        Ok(row)
    }
    fn raw_event(
        &self,
        id: EntityId,
        scope: &UseScope,
    ) -> Result<WorkEventRecord, UnderstandingError> {
        if !(self.event_read)(id) {
            return Err(UnderstandingError::Unavailable);
        }
        let row = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(fail)?
                .get(run_id)
                .and_then(|rows| rows.values().find(|r| r.id == id))
                .cloned()
        } else {
            let rows = self
                .reader
                .query(|c| {
                    c.query_map(
                        "SELECT record_json FROM und_work_events WHERE event_id=?1",
                        [id.to_string()],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(fail)?;
            rows.first()
                .map(|r| serde_json::from_str(r).map_err(fail))
                .transpose()?
        }
        .ok_or(UnderstandingError::Unavailable)?;
        if row.event.use_scope != *scope {
            return Err(UnderstandingError::Unavailable);
        }
        Ok(row)
    }
    pub fn serialized_event(
        &self,
        id: EntityId,
        scope: &UseScope,
        epochs: &Epochs,
    ) -> Result<Zeroizing<Vec<u8>>, UnderstandingError> {
        let row = self.event(id, scope, epochs)?;
        let bytes = Zeroizing::new(serde_json::to_vec(&row).map_err(fail)?);
        if self.uses_recovered_read(id) {
            self.event(id, scope, epochs)?;
        } else {
            self.checked(row, epochs)?;
        }
        Ok(bytes)
    }

    /// Read the current outcomes for one page of long-term episodes.
    pub fn long_term_events_for_episodes(
        &self,
        episodes: &[EntityId],
        epochs: &Epochs,
    ) -> Result<(Vec<WorkEventRecord>, bool), UnderstandingError> {
        const MAX_EVENTS: usize = 48;
        if episodes.len() > 24 {
            return Err(UnderstandingError::Invalid);
        }
        if episodes.is_empty() {
            return Ok((vec![], false));
        }
        let filter = serde_json::to_string(episodes).map_err(fail)?;
        let ids = self.reader.query(|c| {
            c.query_map(
                "SELECT event_id FROM und_work_events
                 WHERE json_extract(record_json, '$.event.episode_id') IN (SELECT value FROM json_each(?1))
                 ORDER BY known_ms DESC, event_id LIMIT ?2",
                rusqlite::params![filter, (MAX_EVENTS + 1) as u32],
                |r| r.get::<_, String>(0),
            )
        }).map_err(fail)?;
        let partial = ids.len() > MAX_EVENTS;
        let mut events = Vec::new();
        for id in ids.into_iter().take(MAX_EVENTS) {
            let id = serde_json::from_value(json!(id)).map_err(fail)?;
            if let Ok(record) = self.event(id, &UseScope::LongTerm, epochs) {
                events.push(record);
            }
        }
        Ok((events, partial))
    }
    /// Captures IDs only. Each later event() still applies current authority.
    /// Intervals overlapping the period are candidates, not exact-date claims.
    pub fn snapshot_event_ids(
        &self,
        scope: &UseScope,
        period: Option<&TimeRange>,
        known_at: &TimeMark,
    ) -> Result<EventIdSnapshot, UnderstandingError> {
        known_at
            .validate()
            .map_err(|_| UnderstandingError::Invalid)?;
        if period.is_some_and(|r| r.validate().is_err() || r.start.utc == r.end.utc) {
            return Err(UnderstandingError::Invalid);
        }
        let records: Vec<WorkEventRecord> = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(fail)?
                .get(run_id)
                .map_or(vec![], |s| s.values().cloned().collect())
        } else {
            self.reader.query(|c|c.query_map("SELECT record_json FROM und_work_events WHERE known_ms<=?1 ORDER BY event_id",[known_at.utc.timestamp_millis()],|r|r.get::<_,String>(0))).map_err(fail)?.iter().map(|raw|serde_json::from_str(raw).map_err(fail)).collect::<Result<_,_>>()?
        };
        let mut matched = vec![];
        let mut unknown_occurrence = vec![];
        for mut r in records {
            if r.event.use_scope != *scope || r.known_at.utc > known_at.utc || !(self.event_read)(r.id) {
                continue;
            }
            if let Some(reviews) = &self.project_reviews {
                match reviews.current(r.id, scope, Some(known_at)) {
                    Ok(Some(review)) => r.event.project = review.command.intent.project,
                    Ok(None) => (),
                    Err(_) => r.event.project = None,
                }
            }
            let pointer = EventSnapshotPointer {
                id: r.id,
                project: r.event.project,
                occurred: r.occurred.clone(),
                known_at: r.known_at.clone(),
            };
            let include = match (&r.occurred, period) {
                (OccurrenceTime::Known { at }, Some(p)) => {
                    p.start.utc <= at.utc && at.utc < p.end.utc
                }
                (OccurrenceTime::Interval { range }, Some(p)) => {
                    range.start.utc < p.end.utc && range.end.utc >= p.start.utc
                }
                (OccurrenceTime::Unknown { .. }, _) => {
                    unknown_occurrence.push(pointer);
                    continue;
                }
                _ => true,
            };
            if include {
                matched.push(pointer);
            }
        }
        matched.sort_by_key(|p| p.id);
        unknown_occurrence.sort_by_key(|p| p.id);
        Ok(EventIdSnapshot {
            matched,
            unknown_occurrence,
        })
    }
    pub fn end_run(&self, run: RunId) -> Result<bool, UnderstandingError> {
        let _edit = self.edits.lock().map_err(fail)?;
        if let Some(reviews) = &self.project_reviews {
            reviews.end_run(run)?;
        }
        Ok(self.temporary.lock().map_err(fail)?.remove(&run).is_some())
    }
    pub fn event_neighbor_ids(
        &self,
        id: EntityId,
        scope: &UseScope,
        known_at: &TimeMark,
        epochs: &Epochs,
    ) -> Result<Vec<EntityId>, UnderstandingError> {
        self.event_neighbor_candidates(id, scope, known_at, epochs, None)
            .map(|(ids, _)| ids)
    }

    pub fn bounded_event_neighbor_ids(
        &self,
        id: EntityId,
        scope: &UseScope,
        known_at: &TimeMark,
        epochs: &Epochs,
        incoming_limit: u32,
    ) -> Result<(Vec<EntityId>, bool), UnderstandingError> {
        if !(1..=64).contains(&incoming_limit) {
            return Err(UnderstandingError::Invalid);
        }
        self.event_neighbor_candidates(id, scope, known_at, epochs, Some(incoming_limit))
    }

    /// Candidate IDs only. Consumers read each event through the current owner gate.
    pub fn event_candidates_for_sources(
        &self,
        sources: &[SourceRef],
        known_at: &TimeMark,
        limit: u32,
    ) -> Result<Vec<EntityId>, UnderstandingError> {
        if sources.is_empty() || sources.len() > 8 || !(1..=16).contains(&limit)
            || sources.iter().any(|source| source.validate().is_err())
        {
            return Err(UnderstandingError::Invalid);
        }
        known_at.validate().map_err(|_| UnderstandingError::Invalid)?;
        let sources = serde_json::to_string(&sources.iter().map(SourceRef::idempotency_key).collect::<Vec<_>>()).map_err(fail)?;
        let select = if self.indexed_lookup {
            "SELECT DISTINCT event_id, known_ms FROM und_work_event_lookup
             WHERE kind='source' AND lookup_key IN (SELECT value FROM json_each(?1)) AND known_ms<=?2
             ORDER BY known_ms DESC,event_id LIMIT ?3"
        } else {
            "WITH seed AS (SELECT value FROM json_each(?1))
             SELECT event_id FROM und_work_events WHERE known_ms<=?2 AND EXISTS (
               SELECT 1 FROM json_each(record_json,'$.event.evidence') AS e
               WHERE lower(json_extract(e.value,'$.reference.source.device_id')) || ':' ||
                     lower(json_extract(e.value,'$.reference.source.stream_id')) || ':' ||
                     json_extract(e.value,'$.reference.source.sequence') IN (SELECT value FROM seed)
             ) ORDER BY known_ms DESC,event_id LIMIT ?3"
        };
        let rows = self.reader.query(|c| c.query_map(
            select,
            rusqlite::params![sources, known_at.utc.timestamp_millis(), limit],
            |row| row.get::<_, String>(0),
        )).map_err(fail)?;
        rows.into_iter().map(|raw| serde_json::from_value(json!(raw)).map_err(fail)).collect()
    }

    fn event_neighbor_candidates(
        &self,
        id: EntityId,
        scope: &UseScope,
        known_at: &TimeMark,
        epochs: &Epochs,
        incoming_limit: Option<u32>,
    ) -> Result<(Vec<EntityId>, bool), UnderstandingError> {
        let seed = self.event(id, scope, epochs)?;
        if seed.known_at.utc > known_at.utc {
            return Err(UnderstandingError::Unavailable);
        }
        let mut ids = seed
            .command
            .links
            .iter()
            .map(|l| l.previous)
            .collect::<BTreeSet<_>>();
        let mut incoming = if let UseScope::RunOnly { run_id } = scope {
            let runs = self.temporary.lock().map_err(fail)?;
            let mut found: Vec<_> = runs.get(run_id).into_iter().flat_map(|rows| rows.values())
                .filter(|r| r.known_at.utc <= known_at.utc && r.command.links.iter().any(|l| l.previous == id))
                .map(|r| (r.id, r.known_at.utc)).collect();
            found.sort_by_key(|(id, at)| (std::cmp::Reverse(*at), *id));
            found.into_iter().map(|(id, _)| id).collect::<Vec<_>>()
        } else {
            let select = if self.indexed_lookup {
                "SELECT event_id FROM und_work_event_lookup WHERE kind='previous' AND known_ms<=?1 AND lookup_key=?2
                 ORDER BY known_ms DESC,event_id LIMIT ?3"
            } else {
                "SELECT e.event_id FROM und_work_events e WHERE e.known_ms<=?1 AND EXISTS (
                    SELECT 1 FROM json_each(e.record_json,'$.command.links') l WHERE json_extract(l.value,'$.previous')=?2
                 ) ORDER BY e.known_ms DESC,e.event_id LIMIT ?3"
            };
            let raw = self.reader.query(|c| c.query_map(
                select,
                rusqlite::params![known_at.utc.timestamp_millis(), id.to_string(), incoming_limit.map_or(-1, |n| i64::from(n) + 1)],
                |r| r.get::<_, String>(0),
            )).map_err(fail)?;
            raw.into_iter().map(|raw| serde_json::from_value(json!(raw)).map_err(fail)).collect::<Result<Vec<_>, _>>()?
        };
        let truncated = incoming_limit.is_some_and(|limit| incoming.len() > limit as usize);
        if let Some(limit) = incoming_limit {
            incoming.truncate(limit as usize);
        }
        ids.extend(incoming);
        // The caller must re-read every endpoint under current permissions.
        Ok((ids.into_iter().collect(), truncated))
    }
}

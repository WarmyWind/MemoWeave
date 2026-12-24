//! Source-local identity history. Human corrections never train or rename people.
use crate::*;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::{EntityKind, MemoryRepository};
use memoweave_policy::UseScope;
use memoweave_storage::{
    CommandSpec, CompareAndSwap, Migration, ModuleWriter, ReadView, StorageError,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};
#[path = "identity_text_expiry.rs"]
mod text_expiry;

pub fn migration() -> Migration {
    Migration {
        owner: "IDN",
        version: 2,
        tables: &[
            "idn_identity_heads",
            "idn_identity_history",
            "idn_identity_operations",
            "idn_identity_denials",
        ],
        sql: include_str!("../migrations/002_identity_revisions.sql"),
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct IdentityObservation {
    pub operation: RunId,
    pub segment: SpeakerSegment,
    pub decision: IdentityMatch,
    pub expected_revision: Option<RevisionRef>,
    pub use_scope: UseScope,
    pub epochs: Epochs,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IdentityCorrectionAction {
    Assign { person: PersonRef },
    Reject { person: PersonRef },
    Clear,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct IdentityCorrectionIntent {
    pub operation: RunId,
    pub cluster: SpeakerClusterId,
    pub segment: EvidenceRef,
    /// None authorizes a first explicit assignment to an exact current audio unit.
    pub expected_revision: Option<RevisionRef>,
    pub action: IdentityCorrectionAction,
    pub use_scope: UseScope,
    pub epochs: Epochs,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct IdentityCorrectionCommand {
    pub intent: IdentityCorrectionIntent,
    pub confirmation: EvidenceRef,
}
pub fn correction_text(intent: &IdentityCorrectionIntent) -> String {
    serde_json::to_string(intent).expect("data-only identity intent")
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct IdentityRecord {
    pub revision: RevisionRef,
    pub segment: EvidenceRef,
    pub source_sha256: String,
    pub decision: IdentityMatch,
    pub rejected_people: Vec<PersonRef>,
    pub manually_corrected: bool,
    pub confirmation: Option<EvidenceRef>,
    pub confirmation_sha256: Option<String>,
    pub use_scope: UseScope,
    pub epochs: Epochs,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct IdentityChangeReceipt {
    pub operation: RunId,
    pub previous_revision: Option<RevisionRef>,
    pub revision: RevisionRef,
    pub affected_segment: EvidenceRef,
    /// Explicit invalidation target. Root dispatches module-owned re-evaluation;
    /// no confirmed task/project fields or person catalog entries are rewritten.
    pub requires_dependency_reassessment: bool,
    pub automatic_update_ignored: bool,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct IdentityRevisionContract {
    pub observation: IdentityObservation,
    pub correction: IdentityCorrectionCommand,
    pub record: IdentityRecord,
    pub receipt: IdentityChangeReceipt,
}
pub type IdentityReadGate = Arc<dyn Fn(&EvidenceRef, &UseScope, &Epochs) -> bool + Send + Sync>;
pub type IdentityObservationGate = Arc<dyn Fn(&IdentityObservation) -> bool + Send + Sync>;
pub type IdentityCorrectionGate = Arc<dyn Fn(&IdentityCorrectionCommand) -> bool + Send + Sync>;
pub type IdentityLifecycleGate = Arc<dyn Fn(&ports::LifecycleCommand) -> bool + Send + Sync>;
pub type AutomaticProfileGate = Arc<dyn Fn(&IdentityCandidate) -> bool + Send + Sync>;
pub struct IdentityServices {
    pub sources: Arc<SourceStore>,
    pub people: Arc<MemoryRepository>,
    pub read: IdentityReadGate,
    /// Root binds a completed actual acoustic job/result; a model cannot submit
    /// a fabricated AutoMatched or refresh an old job's captured epochs.
    pub observations: IdentityObservationGate,
    pub corrections: IdentityCorrectionGate,
    pub lifecycle: IdentityLifecycleGate,
}
#[derive(Default)]
struct TemporaryRun {
    heads: BTreeMap<String, IdentityRecord>,
    operations: BTreeMap<RunId, (String, IdentityChangeReceipt)>,
}
#[derive(Default)]
struct Temporary {
    runs: BTreeMap<RunId, TemporaryRun>,
    closed: BTreeSet<RunId>,
}
pub struct IdentityStore {
    writer: ModuleWriter,
    reader: ReadView,
    services: IdentityServices,
    writes: Mutex<()>,
    temporary: Mutex<Temporary>,
    denied: Mutex<BTreeSet<String>>,
    automatic_profiles: Option<AutomaticProfileGate>,
}
fn failed(_: impl std::fmt::Display) -> IdentityError {
    IdentityError::Pending
}
fn digest(value: &impl Serialize) -> Result<String, IdentityError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(failed)?)
    ))
}
fn key(cluster: SpeakerClusterId, segment: &EvidenceRef) -> Result<String, IdentityError> {
    if !matches!(segment.locator, EvidenceLocator::Audio { .. }) {
        return Err(IdentityError::Invalid);
    }
    segment.validate().map_err(failed)?;
    // Representation revisions may change after transcription reparse. The
    // immutable raw content hash is checked independently when reading.
    digest(&(cluster, &segment.source, &segment.locator))
}
impl IdentityStore {
    pub fn new(
        writer: ModuleWriter,
        reader: ReadView,
        services: IdentityServices,
    ) -> Result<Self, IdentityError> {
        reader
            .query(|c| {
                c.query_row("SELECT count(*) FROM idn_identity_heads", [], |r| {
                    r.get::<_, i64>(0)
                })
            })
            .map_err(failed)?;
        Ok(Self {
            writer,
            reader,
            services,
            writes: Mutex::new(()),
            temporary: Mutex::new(Temporary::default()),
            denied: Mutex::new(BTreeSet::new()),
            automatic_profiles: None,
        })
    }
    pub fn with_automatic_profile_gate(mut self, gate: AutomaticProfileGate) -> Self {
        self.automatic_profiles = Some(gate);
        self
    }
    fn person(&self, p: PersonRef) -> bool {
        self.services
            .people
            .entity(p.entity_id)
            .is_ok_and(|e| e.entity.kind == EntityKind::Person && e.entity.redirected_to.is_none())
    }
    fn source(
        &self,
        reference: &EvidenceRef,
        scope: &UseScope,
        epochs: &Epochs,
    ) -> Result<SourceRecord, IdentityError> {
        if !(self.services.read)(reference, scope, epochs) || epochs.validate().is_err() {
            return Err(IdentityError::Revoked);
        }
        if self
            .denied
            .lock()
            .map_err(failed)?
            .contains(&reference.source.idempotency_key())
        {
            return Err(IdentityError::Revoked);
        }
        let record = self
            .services
            .sources
            .current(&reference.source, scope)
            .map_err(|_| IdentityError::Revoked)?;
        if !matches!(
            record.kind,
            SourceKind::Microphone | SourceKind::SystemAudio | SourceKind::ImportedAudio
        ) || record.lifecycle != SourceLifecycle::Active
        {
            return Err(IdentityError::Revoked);
        }
        let denied: Vec<String> = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT source_key FROM idn_identity_denials WHERE source_key=?1",
                    [reference.source.idempotency_key()],
                    |r| r.get(0),
                )
            })
            .map_err(failed)?;
        if !denied.is_empty() {
            return Err(IdentityError::Revoked);
        }
        Ok(record)
    }
    fn head(&self, k: &str, scope: &UseScope) -> Result<Option<IdentityRecord>, IdentityError> {
        if let UseScope::RunOnly { run_id } = scope {
            let temporary = self.temporary.lock().map_err(failed)?;
            if temporary.closed.contains(run_id) {
                return Err(IdentityError::Revoked);
            }
            return Ok(temporary
                .runs
                .get(run_id)
                .and_then(|r| r.heads.get(k))
                .cloned());
        }
        let rows: Vec<String> = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT record_json FROM idn_identity_heads WHERE segment_key=?1",
                    [k],
                    |r| r.get(0),
                )
            })
            .map_err(failed)?;
        rows.first()
            .map(|s| serde_json::from_str(s).map_err(failed))
            .transpose()
    }
    fn proof(&self, reference: &EvidenceRef, scope: &UseScope, sha: &str) -> bool {
        self.proof_text(reference, scope, sha).is_some()
    }
    fn proof_text(&self, reference: &EvidenceRef, scope: &UseScope, sha: &str) -> Option<String> {
        self.services
            .sources
            .current(&reference.source, scope)
            .ok()
            .filter(|r| r.kind == SourceKind::UserCorrection && r.lifecycle == SourceLifecycle::Active)
            .and_then(|r| {
                self.services.sources.resolve(&EvidenceRef {
                    source: reference.source.clone(),
                    source_revision: r.revision,
                    locator: reference.locator.clone(),
                }, scope).ok()?.exact_text
            })
            .filter(|text| digest_text(text) == sha)
    }

    fn current_audio_unit(&self, segment: &EvidenceRef, scope: &UseScope) -> bool {
        self.services
            .sources
            .view(&segment.source, scope)
            .is_ok_and(|view| {
                view.revision == segment.source_revision
                    && view
                        .units
                        .iter()
                        .any(|unit| unit.audio_range.as_ref() == Some(&segment.locator))
            })
    }
    fn checked_record(&self, mut record: IdentityRecord) -> Result<IdentityRecord, IdentityError> {
        let source = self.source(&record.segment, &record.use_scope, &record.epochs)?;
        if source.content_sha256 != record.source_sha256
            || record.decision.person.is_some_and(|p| !self.person(p))
            || record.confirmation.as_ref().is_some_and(|e| {
                !self.proof(
                    e,
                    &record.use_scope,
                    record.confirmation_sha256.as_deref().unwrap_or(""),
                )
            })
        {
            return Err(IdentityError::Revoked);
        }
        record.segment.source_revision = source.revision;
        record.decision.validate()?;
        if record.decision.status == MatchStatus::AutoMatched
            && self.automatic_profiles.as_ref().is_some_and(|gate| {
                record.decision.candidates.first().is_none_or(|candidate| !gate(candidate))
            })
        {
            record.decision.status = MatchStatus::NeedsReview;
            record.decision.person = None;
            record.decision.candidates.clear();
        }
        Ok(record)
    }
    pub fn current(
        &self,
        cluster: SpeakerClusterId,
        segment: &EvidenceRef,
        scope: &UseScope,
    ) -> Result<IdentityRecord, IdentityError> {
        self.checked_record(
            self.head(&key(cluster, segment)?, scope)?
                .ok_or(IdentityError::Invalid)?,
        )
    }
    /// Public source-local projection; no biometric vectors or directory-wide
    /// inference. Every returned record rechecks current scope and proof.
    pub fn for_source(
        &self,
        source: &SourceRef,
        scope: &UseScope,
    ) -> Result<Vec<IdentityRecord>, IdentityError> {
        source.validate().map_err(|_| IdentityError::Invalid)?;
        let rows = if let UseScope::RunOnly { run_id } = scope {
            let temp = self.temporary.lock().map_err(failed)?;
            if temp.closed.contains(run_id) {
                return Err(IdentityError::Revoked);
            }
            temp.runs
                .get(run_id)
                .map(|r| {
                    r.heads
                        .values()
                        .filter(|v| v.segment.source == *source)
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        } else {
            self.reader
                .query(|c| {
                    c.query_map(
                        "SELECT record_json FROM idn_identity_heads WHERE source_key=?1 LIMIT 513",
                        [source.idempotency_key()],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(failed)?
                .into_iter()
                .map(|raw| serde_json::from_str(&raw).map_err(failed))
                .collect::<Result<Vec<_>, _>>()?
        };
        if rows.len() > 512 {
            return Err(IdentityError::Invalid);
        }
        Ok(rows
            .into_iter()
            .filter_map(|r| self.checked_record(r).ok())
            .collect())
    }
    fn prior_operation(
        &self,
        operation: RunId,
        hash: &str,
        scope: &UseScope,
    ) -> Result<Option<IdentityChangeReceipt>, IdentityError> {
        let found = if let UseScope::RunOnly { run_id } = scope {
            let temporary = self.temporary.lock().map_err(failed)?;
            if temporary.closed.contains(run_id) {
                return Err(IdentityError::Revoked);
            }
            temporary
                .runs
                .get(run_id)
                .and_then(|r| r.operations.get(&operation))
                .cloned()
        } else {
            self.reader.query(|c|c.query_map("SELECT input_hash,receipt_json FROM idn_identity_operations WHERE operation_id=?1",[operation.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))).map_err(failed)?.first().map(|(h,s)|Ok((h.clone(),serde_json::from_str(s).map_err(failed)?))).transpose()?
        };
        if let Some((previous, receipt)) = found {
            if previous != hash {
                return Err(IdentityError::Invalid);
            };
            Ok(Some(receipt))
        } else {
            Ok(None)
        }
    }
    fn commit(
        &self,
        k: &str,
        hash: &str,
        record: IdentityRecord,
        receipt: IdentityChangeReceipt,
        guard: impl Fn() -> bool,
    ) -> Result<IdentityChangeReceipt, IdentityError> {
        if !guard() {
            return Err(IdentityError::Revoked);
        }
        if let UseScope::RunOnly { run_id } = record.use_scope {
            let mut temporary = self.temporary.lock().map_err(failed)?;
            if temporary.closed.contains(&run_id) {
                return Err(IdentityError::Revoked);
            }
            if !temporary.runs.contains_key(&run_id)
                && temporary.runs.len() + temporary.closed.len() >= 64
            {
                return Err(IdentityError::Pending);
            }
            let run = temporary.runs.entry(run_id).or_default();
            if run.heads.len() >= 1024 && !run.heads.contains_key(k) || run.operations.len() >= 4096
            {
                return Err(IdentityError::Pending);
            }
            if run.heads.get(k).map(|r| &r.revision) != receipt.previous_revision.as_ref() {
                return Err(IdentityError::Invalid);
            }
            if !guard() {
                return Err(IdentityError::Revoked);
            }
            run.heads.insert(k.into(), record);
            run.operations
                .insert(receipt.operation, (hash.into(), receipt.clone()));
            return Ok(receipt);
        }
        let raw = serde_json::to_string(&record).map_err(failed)?;
        let spec = CommandSpec {
            idempotency_key: format!("idn:identity:{}", receipt.operation),
            input_hash: hash.into(),
            epochs: record.epochs.clone(),
            compare_and_swap: vec![CompareAndSwap {
                entity_key: format!("identity:{k}"),
                expected_revision: receipt.previous_revision.as_ref().map_or(0, |r| r.number),
            }],
        };
        self.writer.command(&spec,||if guard(){Ok(())}else{Err(StorageError::Rejected("identity-revoked".into()))},|tx|{
            tx.execute("INSERT INTO idn_identity_heads VALUES(?1,?2,?3,?4) ON CONFLICT(segment_key) DO UPDATE SET record_json=excluded.record_json,number=excluded.number",(k,&record.segment.source.idempotency_key(),record.revision.number as i64,&raw))?;
            tx.execute("INSERT INTO idn_identity_history VALUES(?1,?2,?3)",(k,record.revision.number as i64,&raw))?;
            tx.execute("INSERT INTO idn_identity_operations VALUES(?1,?2,?3)",(receipt.operation.to_string(),hash,serde_json::to_string(&receipt).map_err(|_|StorageError::Rejected("identity-receipt".into()))?))?;
            tx.emit("identity.revised",serde_json::json!({"revision":record.revision,"source":record.segment.source,"manual":record.manually_corrected}))?;
            serde_json::to_value(&receipt).map_err(|_|StorageError::Rejected("identity-receipt".into()))
        }).map_err(failed)?;
        Ok(receipt)
    }
    pub fn observe(
        &self,
        observation: IdentityObservation,
    ) -> Result<IdentityChangeReceipt, IdentityError> {
        let _lock = self.writes.lock().map_err(failed)?;
        if !(self.services.observations)(&observation)
            || observation.decision.cluster != observation.segment.cluster
            || matches!(observation.decision.status, MatchStatus::UserConfirmed)
            || observation.decision.user_confirmation.is_some()
        {
            return Err(IdentityError::Revoked);
        }
        observation.decision.validate()?;
        observation.segment.sample_count()?;
        if observation.decision.person.is_some_and(|p| !self.person(p))
            || observation
                .decision
                .candidates
                .iter()
                .any(|c| !self.person(c.person))
        {
            return Err(IdentityError::Invalid);
        }
        let source = self.source(
            &observation.segment.evidence,
            &observation.use_scope,
            &observation.epochs,
        )?;
        if source.revision != observation.segment.evidence.source_revision {
            return Err(IdentityError::Invalid);
        }
        let k = key(observation.segment.cluster, &observation.segment.evidence)?;
        let hash = digest(&observation)?;
        if let Some(prior) =
            self.prior_operation(observation.operation, &hash, &observation.use_scope)?
        {
            self.current(
                observation.segment.cluster,
                &observation.segment.evidence,
                &observation.use_scope,
            )?;
            return Ok(prior);
        }
        let previous = self.head(&k, &observation.use_scope)?;
        if let Some(existing) = &previous
            && existing.manually_corrected
        {
            self.checked_record(existing.clone())?;
            return Ok(IdentityChangeReceipt {
                operation: observation.operation,
                previous_revision: Some(existing.revision.clone()),
                revision: existing.revision.clone(),
                affected_segment: existing.segment.clone(),
                requires_dependency_reassessment: false,
                automatic_update_ignored: true,
            });
        }
        if previous.as_ref().map(|r| &r.revision) != observation.expected_revision.as_ref() {
            return Err(IdentityError::Invalid);
        }
        let number = previous
            .as_ref()
            .map_or(0, |r| r.revision.number)
            .checked_add(1)
            .filter(|n| *n <= MAX_WIRE_INTEGER)
            .ok_or(IdentityError::Invalid)?;
        let revision = RevisionRef {
            entity_id: previous
                .as_ref()
                .map_or_else(EntityId::new, |r| r.revision.entity_id),
            revision_id: RevisionId::new(),
            number,
        };
        let receipt = IdentityChangeReceipt {
            operation: observation.operation,
            previous_revision: observation.expected_revision.clone(),
            revision: revision.clone(),
            affected_segment: observation.segment.evidence.clone(),
            requires_dependency_reassessment: previous.is_some(),
            automatic_update_ignored: false,
        };
        let record = IdentityRecord {
            revision,
            segment: observation.segment.evidence.clone(),
            source_sha256: source.content_sha256,
            decision: observation.decision.clone(),
            rejected_people: vec![],
            manually_corrected: false,
            confirmation: None,
            confirmation_sha256: None,
            use_scope: observation.use_scope.clone(),
            epochs: observation.epochs.clone(),
        };
        self.commit(&k, &hash, record, receipt, || {
            (self.services.observations)(&observation)
                && self
                    .source(
                        &observation.segment.evidence,
                        &observation.use_scope,
                        &observation.epochs,
                    )
                    .is_ok_and(|s| s.revision == observation.segment.evidence.source_revision)
        })
    }
    pub fn correct(
        &self,
        command: IdentityCorrectionCommand,
    ) -> Result<IdentityChangeReceipt, IdentityError> {
        self.correct_guarded(command, &|| true)
    }
    pub fn correct_guarded(
        &self,
        command: IdentityCorrectionCommand,
        guard: &dyn Fn() -> bool,
    ) -> Result<IdentityChangeReceipt, IdentityError> {
        let _lock = self.writes.lock().map_err(failed)?;
        let intent = &command.intent;
        let hash = digest(&command)?;
        let proof_sha = digest_text(&correction_text(intent));
        if intent.expected_revision.is_none()
            && (intent.use_scope != UseScope::LongTerm
                || !matches!(intent.action, IdentityCorrectionAction::Assign { .. }))
        {
            return Err(IdentityError::Invalid);
        }
        let live = || {
            (self.services.corrections)(&command)
                && self.proof(&command.confirmation, &intent.use_scope, &proof_sha)
                && self
                    .source(&intent.segment, &intent.use_scope, &intent.epochs)
                    .is_ok()
                && (intent.expected_revision.is_some()
                    || self.current_audio_unit(&intent.segment, &intent.use_scope))
                && guard()
        };
        if !live() {
            return Err(IdentityError::Revoked);
        }
        if let Some(prior) = self.prior_operation(intent.operation, &hash, &intent.use_scope)? {
            self.current(intent.cluster, &intent.segment, &intent.use_scope)?;
            return Ok(prior);
        }
        // A new review is bound to the representation the user saw. An
        // already committed operation can still replay across a reparse.
        let representation_current = || {
            self.services.sources.current(&intent.segment.source, &intent.use_scope)
                .is_ok_and(|source| source.revision == intent.segment.source_revision)
        };
        if !representation_current() {
            return Err(IdentityError::Revoked);
        }
        let k = key(intent.cluster, &intent.segment)?;
        let existing = self.head(&k, &intent.use_scope)?;
        let previous = existing.as_ref().map(|record| record.revision.clone());
        if previous != intent.expected_revision
            || existing
                .as_ref()
                .is_some_and(|record| record.use_scope != intent.use_scope)
        {
            return Err(IdentityError::Invalid);
        }
        let source = self.source(&intent.segment, &intent.use_scope, &intent.epochs)?;
        let number = previous
            .as_ref()
            .map_or(0, |revision| revision.number)
            .checked_add(1)
            .filter(|n| *n <= MAX_WIRE_INTEGER)
            .ok_or(IdentityError::Invalid)?;
        let revision = RevisionRef {
            entity_id: previous
                .as_ref()
                .map_or_else(EntityId::new, |head| head.entity_id),
            revision_id: RevisionId::new(),
            number,
        };
        let mut record = match existing {
            Some(record) => {
                if source.content_sha256 != record.source_sha256 {
                    return Err(IdentityError::Revoked);
                }
                record
            }
            None => IdentityRecord {
                revision: revision.clone(),
                segment: intent.segment.clone(),
                source_sha256: source.content_sha256.clone(),
                decision: IdentityMatch {
                    cluster: intent.cluster,
                    status: MatchStatus::Unknown,
                    person: None,
                    candidates: vec![],
                    rejection: None,
                    user_confirmation: None,
                    threshold_version: None,
                },
                rejected_people: vec![],
                manually_corrected: false,
                confirmation: None,
                confirmation_sha256: None,
                use_scope: intent.use_scope.clone(),
                epochs: intent.epochs.clone(),
            },
        };
        match &intent.action {
            IdentityCorrectionAction::Assign { person } => {
                if !self.person(*person) {
                    return Err(IdentityError::Invalid);
                }
                if let Some(old) = record.decision.person
                    && old != *person
                    && !record.rejected_people.contains(&old)
                {
                    record.rejected_people.push(old)
                }
                record.rejected_people.retain(|p| p != person);
                record.decision = IdentityMatch {
                    cluster: intent.cluster,
                    status: MatchStatus::UserConfirmed,
                    person: Some(*person),
                    candidates: vec![],
                    rejection: None,
                    user_confirmation: Some(command.confirmation.clone()),
                    threshold_version: None,
                };
            }
            IdentityCorrectionAction::Reject { person } => {
                if !self.person(*person) {
                    return Err(IdentityError::Invalid);
                }
                if !record.rejected_people.contains(person) {
                    record.rejected_people.push(*person)
                }
                record.decision = IdentityMatch {
                    cluster: intent.cluster,
                    status: MatchStatus::NeedsReview,
                    person: None,
                    candidates: vec![],
                    rejection: None,
                    user_confirmation: None,
                    threshold_version: None,
                };
            }
            IdentityCorrectionAction::Clear => {
                record.rejected_people.clear();
                record.decision = IdentityMatch {
                    cluster: intent.cluster,
                    status: MatchStatus::NeedsReview,
                    person: None,
                    candidates: vec![],
                    rejection: None,
                    user_confirmation: None,
                    threshold_version: None,
                };
            }
        }
        if record.rejected_people.len() > 32 {
            return Err(IdentityError::Pending);
        }
        record.revision = revision;
        record.segment.source_revision = source.revision;
        // Clear remains a manual boundary: an old automatic result cannot revive.
        record.manually_corrected = true;
        record.confirmation = Some(command.confirmation.clone());
        record.confirmation_sha256 = Some(proof_sha.clone());
        record.epochs = intent.epochs.clone();
        let receipt = IdentityChangeReceipt {
            operation: intent.operation,
            previous_revision: previous,
            revision: record.revision.clone(),
            affected_segment: record.segment.clone(),
            requires_dependency_reassessment: true,
            automatic_update_ignored: false,
        };
        self.commit(&k, &hash, record, receipt, || live() && representation_current())
    }
    pub fn end_run(&self, run: RunId) -> Result<(), IdentityError> {
        let _lock = self.writes.lock().map_err(failed)?;
        let mut t = self.temporary.lock().map_err(failed)?;
        if !t.runs.contains_key(&run)
            && !t.closed.contains(&run)
            && t.runs.len() + t.closed.len() >= 64
        {
            return Err(IdentityError::Pending);
        };
        t.runs.remove(&run);
        t.closed.insert(run);
        Ok(())
    }
}
impl IdentityStore {
    pub(crate) fn lifecycle_sources(&self) -> &Arc<SourceStore> {
        &self.services.sources
    }
    pub(crate) fn reassess_identities(
        &self,
        command: &ports::LifecycleCommand,
    ) -> Result<Vec<(RevisionRef, bool)>, IdentityError> {
        let mut results = vec![];
        for (_, record) in self.affected_identities(command)? {
            let revision = record.revision.clone();
            let usable = match self.checked_record(record) {
                Ok(_) => true,
                Err(
                    IdentityError::Revoked
                    | IdentityError::Invalid
                    | IdentityError::Rejected(_)
                    | IdentityError::IncompatibleSpace,
                ) => false,
                Err(e) => return Err(e),
            };
            results.push((revision, usable));
        }
        results.sort_by_key(|a| a.0.revision_id);
        if !self.lifecycle_allowed(command) {
            return Err(IdentityError::Revoked);
        }
        Ok(results)
    }
    fn lifecycle_allowed(&self, command: &ports::LifecycleCommand) -> bool {
        (self.services.lifecycle)(command)
            && command.scope.epochs.validate().is_ok()
            && command.targets.len() <= 10000
            && command
                .targets
                .iter()
                .all(|s| s.validate().is_ok() && command.scope.allowed_sources.contains(s))
    }
    fn affected_identities(
        &self,
        command: &ports::LifecycleCommand,
    ) -> Result<Vec<(String, IdentityRecord)>, IdentityError> {
        if !self.lifecycle_allowed(command) {
            return Err(IdentityError::Revoked);
        }
        let keys = command
            .targets
            .iter()
            .map(SourceRef::idempotency_key)
            .collect::<BTreeSet<_>>();
        let json = serde_json::to_string(&keys).map_err(failed)?;
        let rows:Vec<(String,String)>=self.reader.query(|c|c.query_map("SELECT DISTINCT heads.segment_key,heads.record_json FROM idn_identity_history history JOIN idn_identity_heads heads ON heads.segment_key=history.segment_key WHERE heads.source_key IN (SELECT value FROM json_each(?1)) OR (json_extract(history.record_json,'$.confirmation.source.device_id')||':'||json_extract(history.record_json,'$.confirmation.source.stream_id')||':'||json_extract(history.record_json,'$.confirmation.source.sequence')) IN (SELECT value FROM json_each(?1)) LIMIT 10001",[&json],|r|Ok((r.get(0)?,r.get(1)?)))).map_err(failed)?;
        let mut result = rows
            .into_iter()
            .map(|(k, s)| Ok((k, serde_json::from_str(&s).map_err(failed)?)))
            .collect::<Result<Vec<(String, IdentityRecord)>, IdentityError>>()?;
        let temporary = self.temporary.lock().map_err(failed)?;
        for run in temporary.runs.values() {
            for (key, record) in &run.heads {
                if keys.contains(&record.segment.source.idempotency_key())
                    || record
                        .confirmation
                        .as_ref()
                        .is_some_and(|p| keys.contains(&p.source.idempotency_key()))
                {
                    result.push((key.clone(), record.clone()))
                }
            }
        }
        if result.len() > 10000 {
            return Err(IdentityError::Pending);
        }
        Ok(result)
    }
    pub fn identity_dependencies(
        &self,
        command: &ports::LifecycleCommand,
    ) -> Result<Vec<ports::LifecycleDependency>, IdentityError> {
        let affected = self.affected_identities(command)?;
        let keys = serde_json::to_string(
            &command
                .targets
                .iter()
                .map(SourceRef::idempotency_key)
                .collect::<Vec<_>>(),
        )
        .map_err(failed)?;
        let rows:Vec<(String,String)>=self.reader.query(|c|c.query_map("SELECT DISTINCT segment_key,json_extract(record_json,'$.confirmation.source') FROM idn_identity_history WHERE (json_extract(record_json,'$.confirmation.source.device_id')||':'||json_extract(record_json,'$.confirmation.source.stream_id')||':'||json_extract(record_json,'$.confirmation.source.sequence')) IN (SELECT value FROM json_each(?1)) LIMIT 10001",[&keys],|r|Ok((r.get(0)?,r.get(1)?)))).map_err(failed)?;
        if rows.len() > 10000 {
            return Err(IdentityError::Pending);
        }
        let mut historical = BTreeMap::<String, Vec<SourceRef>>::new();
        for (key, raw) in rows {
            historical
                .entry(key)
                .or_default()
                .push(serde_json::from_str(&raw).map_err(failed)?);
        }
        affected
            .into_iter()
            .map(|(key, r)| {
                let mut sources = vec![r.segment.source];
                if let Some(p) = r.confirmation
                    && !sources.contains(&p.source)
                {
                    sources.push(p.source)
                };
                for source in historical.remove(&key).unwrap_or_default() {
                    if !sources.contains(&source) {
                        sources.push(source)
                    }
                }
                Ok(ports::LifecycleDependency {
                    object_id: r.revision.entity_id,
                    revision: Some(r.revision),
                    sources,
                    canonical_groups: vec![],
                })
            })
            .collect()
    }
    /// Erases local attribution/negative feedback together with its source or
    /// withdrawn feedback proof. Binary-only expiry leaves attribution intact.
    pub fn cleanup_identities(
        &self,
        command: &ports::LifecycleCommand,
    ) -> Result<u64, IdentityError> {
        let _lock = self.writes.lock().map_err(failed)?;
        if !self.lifecycle_allowed(command)
            || !matches!(
                command.action,
                ports::LifecycleAction::Delete | ports::LifecycleAction::Exclude
            )
        {
            return Err(IdentityError::Revoked);
        }
        if command.artifacts == ports::LifecycleArtifacts::BinaryOnly {
            return Ok(0);
        }
        let affected = self.affected_identities(command)?;
        let denied = command
            .targets
            .iter()
            .map(SourceRef::idempotency_key)
            .collect::<BTreeSet<_>>();
        {
            let mut local = self.denied.lock().map_err(failed)?;
            if local.union(&denied).count() > 65536 {
                return Err(IdentityError::Pending);
            };
            local.extend(denied.iter().cloned());
        }
        let segments = affected
            .iter()
            .map(|(k, _)| k.clone())
            .collect::<BTreeSet<_>>();
        let reset = |record: &IdentityRecord| reset_identity(record, &command.scope.epochs);
        let mut replacements = vec![];
        let mut cas = vec![];
        for (key, record) in &affected {
            if !matches!(record.use_scope, UseScope::RunOnly { .. }) {
                cas.push(CompareAndSwap {
                    entity_key: format!("identity:{key}"),
                    expected_revision: record.revision.number,
                });
                if !denied.contains(&record.segment.source.idempotency_key()) {
                    replacements.push((key.clone(), reset(record)?));
                }
            }
        }
        {
            let mut t = self.temporary.lock().map_err(failed)?;
            for run in t.runs.values_mut() {
                let changed = run
                    .heads
                    .iter()
                    .filter(|(k, _)| segments.contains(*k))
                    .map(|(k, r)| {
                        Ok((
                            k.clone(),
                            if denied.contains(&r.segment.source.idempotency_key()) {
                                None
                            } else {
                                Some(reset(r)?)
                            },
                        ))
                    })
                    .collect::<Result<Vec<_>, IdentityError>>()?;
                for (key, record) in changed {
                    if let Some(value) = record {
                        run.heads.insert(key, value);
                    } else {
                        run.heads.remove(&key);
                    }
                }
            }
        }
        let spec = CommandSpec {
            idempotency_key: format!("idn:identity-lifecycle:{}", command.operation_id),
            input_hash: digest(command)?,
            epochs: command.scope.epochs.clone(),
            compare_and_swap: cas,
        };
        let result=self.writer.command(&spec,||if self.lifecycle_allowed(command){Ok(())}else{Err(StorageError::Rejected("identity-lifecycle-revoked".into()))},|tx|{
            for source in &denied{tx.execute("INSERT OR IGNORE INTO idn_identity_denials VALUES(?1)",[source])?;}
            for key in &segments {
                tx.execute("DELETE FROM idn_identity_history WHERE segment_key=?1",[key])?;
                tx.execute("DELETE FROM idn_identity_heads WHERE segment_key=?1",[key])?;
            }
            for (key,record) in &replacements {
                let raw=serde_json::to_string(record).map_err(|_|StorageError::Rejected("identity-withdrawal".into()))?;
                tx.execute("INSERT INTO idn_identity_heads VALUES(?1,?2,?3,?4)",(key,record.segment.source.idempotency_key(),record.revision.number as i64,&raw))?;
                tx.execute("INSERT INTO idn_identity_history VALUES(?1,?2,?3)",(key,record.revision.number as i64,&raw))?;
            }
            tx.emit("identity.sources_withdrawn",serde_json::json!({"operation":command.operation_id,"count":affected.len()}))?;
            Ok(serde_json::json!({"removed":affected.len()}))
        }).map_err(failed)?;
        result.result["removed"]
            .as_u64()
            .ok_or(IdentityError::Pending)
    }
}
fn advance_identity(record: &IdentityRecord, epochs: &Epochs) -> Result<IdentityRecord, IdentityError> {
    let mut value = record.clone();
    value.revision.number = value.revision.number.checked_add(1)
        .filter(|n| *n <= MAX_WIRE_INTEGER).ok_or(IdentityError::Invalid)?;
    value.revision.revision_id = RevisionId::new();
    value.epochs = epochs.clone();
    Ok(value)
}

fn reset_identity(record: &IdentityRecord, epochs: &Epochs) -> Result<IdentityRecord, IdentityError> {
    let mut value = advance_identity(record, epochs)?;
    value.decision = IdentityMatch {
        cluster: value.decision.cluster,
        status: MatchStatus::NeedsReview,
        person: None,
        candidates: vec![],
        rejection: None,
        user_confirmation: None,
        threshold_version: None,
    };
    value.rejected_people.clear();
    value.manually_corrected = true;
    value.confirmation = None;
    value.confirmation_sha256 = None;
    Ok(value)
}

fn digest_text(s: &str) -> String {
    format!("{:x}", Sha256::digest(s))
}

//! Read signed, previously committed outcomes without recreating their producer grants.
use super::*;
use crate::lifecycle::{PortableDraft, portable::digest, references_allowed};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OutcomeIdentity {
    pub operation: JobId,
    pub epochs: Epochs,
    pub fingerprint: String,
    pub fingerprint_version: u32,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RecoveredEventPermit {
    pub digest: String,
    pub dependencies: Vec<EvidenceRef>,
    pub history_from: Option<TimeMark>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RecoveredOutcomeReads(pub(crate) BTreeMap<EntityId, RecoveredEventPermit>);

pub(crate) struct RecoveredEventAccess {
    pub live: Arc<dyn Fn(&Epochs) -> bool + Send + Sync>,
    pub permits: Arc<RecoveredOutcomeReads>,
    pub archive_only: bool,
}

pub(crate) fn current_reference(sources: &SourceStore, reference: &EvidenceRef) -> bool {
    sources
        .resolve(reference, &UseScope::LongTerm)
        .is_ok_and(|result| result.current_revision == reference.source_revision)
}

impl OutcomeStore {
    pub fn recovered_read_proofs(&self) -> RecoveredOutcomeReads {
        self.recovery
            .as_ref()
            .map_or_else(RecoveredOutcomeReads::default, |access| {
                access.permits.as_ref().clone()
            })
    }

    pub fn with_published_recovery(
        mut self,
        permits: Arc<RecoveredOutcomeReads>,
        live: Arc<dyn Fn(&Epochs) -> bool + Send + Sync>,
    ) -> Self {
        self.recovery = Some(RecoveredEventAccess {
            live,
            permits,
            archive_only: false,
        });
        self
    }

    pub(super) fn uses_recovered_read(&self, event: EntityId) -> bool {
        self.recovery
            .as_ref()
            .is_some_and(|access| access.archive_only || access.permits.0.contains_key(&event))
    }

    pub(crate) fn recovery_drafts(
        &self,
    ) -> Result<Vec<(PortableDraft, OutcomeIdentity)>, UnderstandingError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT record_json FROM und_work_events ORDER BY event_id LIMIT 10001",
                    [],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(fail)?;
        if rows.len() > 10_000 {
            return Err(UnderstandingError::Unavailable);
        }
        let mut drafts = Vec::new();
        for raw in rows {
            let mut row: WorkEventRecord = serde_json::from_str(&raw).map_err(fail)?;
            if self.check_archived_original(&row).is_err() {
                continue;
            }
            let identity = OutcomeIdentity {
                operation: row.command.operation,
                epochs: row.command.epochs.clone(),
                fingerprint: row.fingerprint.clone(),
                fingerprint_version: row.fingerprint_version,
            };
            if row.fingerprint_version == 1 {
                row.verification_scope = None;
            }
            let projected = match self.project_projection(row, None) {
                Ok(row) => row,
                Err(UnderstandingError::Unavailable) => continue,
                Err(error) => return Err(error),
            };
            drafts.push((self.portable_draft(&projected)?, identity));
        }
        Ok(drafts)
    }

    fn archived_sources_live(&self, row: &WorkEventRecord) -> bool {
        let fields = row
            .event
            .evidence
            .iter()
            .chain(&row.command.proposal.evidence);
        let references = fields
            .clone()
            .map(|field| &field.reference)
            .chain(&row.contribution.evidence)
            .collect::<Vec<_>>();
        if !references_allowed(&self.reader, &references) {
            return false;
        }
        let mut groups = BTreeSet::new();
        let mut occurrence = None;
        for (index, field) in fields.enumerate() {
            let Ok(resolved) = self.sources.resolve(&field.reference, &UseScope::LongTerm) else {
                return false;
            };
            if resolved.current_revision != field.reference.source_revision
                || field
                    .exact_quote
                    .as_ref()
                    .is_some_and(|quote| resolved.exact_text.as_ref() != Some(quote))
            {
                return false;
            }
            if index < row.event.evidence.len() {
                groups.insert(resolved.canonical_group);
                occurrence.get_or_insert(resolved.time.occurred);
            }
        }
        occurrence.as_ref() == Some(&row.occurred)
            && groups.iter().eq(row.canonical_groups.iter())
            && row
                .contribution
                .evidence
                .iter()
                .all(|reference| current_reference(&self.sources, reference))
    }

    pub(crate) fn check_archived_original(
        &self,
        row: &WorkEventRecord,
    ) -> Result<(), UnderstandingError> {
        if row.event.use_scope != UseScope::LongTerm
            || row.command.proposal.use_scope != UseScope::LongTerm
            || row.event.episode_id != row.command.proposal.episode_id
            || row.event.thread_id != row.command.proposal.thread_id
            || row.event.project != row.command.proposal.project
            || row.known_at.validate().is_err()
            || row.command.epochs.validate().is_err()
            || row.adds_independent_support
            || !self.archived_sources_live(row)
            || fingerprint(
                &row.command,
                &row.event,
                &row.contribution,
                &row.canonical_groups,
                &row.verification_scope,
                row.fingerprint_version,
            )? != row.fingerprint
        {
            return Err(UnderstandingError::Unavailable);
        }
        Self::validate_outcome_entities(&self.memory, &row.command)
            .map_err(|_| UnderstandingError::Unavailable)?;
        let episode = self
            .episodes
            .episode(row.event.episode_id, &UseScope::LongTerm)?;
        if !row.command.proposal.evidence.iter().any(|field| {
            episode
                .record
                .episode
                .observations
                .contains(&field.reference)
        }) || row.event.thread_id.is_some_and(|id| {
            !self
                .episodes
                .thread(id, &UseScope::LongTerm)
                .is_ok_and(|thread| {
                    thread.thread.project == row.command.proposal.project
                        && thread.thread.episodes.contains(&row.event.episode_id)
                })
        }) {
            return Err(UnderstandingError::Unavailable);
        }
        Ok(())
    }

    pub(super) fn check_recovered(
        &self,
        row: &WorkEventRecord,
        epochs: &Epochs,
        known: Option<&TimeMark>,
    ) -> Result<(), UnderstandingError> {
        let access = self
            .recovery
            .as_ref()
            .ok_or(UnderstandingError::Unavailable)?;
        let proof = access
            .permits
            .0
            .get(&row.id)
            .ok_or(UnderstandingError::Unavailable)?;
        if !(access.live)(epochs)
            || digest(row).map_err(fail)? != proof.digest
            || known.is_some_and(|known| {
                proof
                    .history_from
                    .as_ref()
                    .is_some_and(|floor| known.utc < floor.utc)
            })
            || !references_allowed(&self.reader, &proof.dependencies.iter().collect::<Vec<_>>())
            || !proof
                .dependencies
                .iter()
                .all(|reference| current_reference(&self.sources, reference))
        {
            return Err(UnderstandingError::Unavailable);
        }
        self.check_archived_original(row)
    }

    pub(super) fn restrict_recovered_links(
        &self,
        row: &mut WorkEventRecord,
        epochs: &Epochs,
        known: Option<&TimeMark>,
    ) {
        if self.uses_recovered_read(row.id) {
            row.command.links.retain(|link| {
                self.raw_event(link.previous, &UseScope::LongTerm)
                    .is_ok_and(|previous| {
                        known.is_none_or(|known| previous.known_at.utc <= known.utc)
                            && if self.uses_recovered_read(previous.id) {
                                self.check_recovered(&previous, epochs, known).is_ok()
                            } else {
                                self.checked_original(previous.clone(), epochs).is_ok()
                            }
                            && self.project_projection(previous, known).is_ok()
                    })
            });
        }
    }
}

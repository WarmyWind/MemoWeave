//! Restore attested UND projections in an isolated receiving library.
use crate::{
    UnderstandingError, WorkEventProposal,
    contributions::ContributionRecord,
    episodes::{EpisodeRecord, EpisodeSummary, ObservationRecord},
    lifecycle::{
        PortableDraft,
        portable::{digest, existing_revision},
        references_allowed,
    },
    outcomes::{
        EventLink, OutcomeCommand, OutcomeStore, WorkEventRecord,
        recovery::{
            OutcomeIdentity, RecoveredEventAccess, RecoveredEventPermit, RecoveredOutcomeReads,
            current_reference,
        },
    },
    project_reviews::{ProjectReview, project_review_confirmation},
    work_threads::{EpisodeStore, ThreadRecord, topic_key},
};
use memoweave_domain::{
    ports::{LifecycleCommand, PortableKind, PortableObject},
    *,
};
use memoweave_ingestion::{EvidenceRef, EvidenceResolver, SourceStore};
use memoweave_memory::{EntityKind, MemoryRepository, VerificationScope};
use memoweave_policy::UseScope;
use memoweave_storage::{CommandSpec, InitialRevision, StorageError, TxContext};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Projection {
    revision: RevisionRef,
    draft_hash: String,
    dependencies: Vec<EvidenceRef>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OutcomeProof {
    projection: Projection,
    original: OutcomeIdentity,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnderstandingRecoveryControl {
    episodes: BTreeMap<EntityId, Projection>,
    events: BTreeMap<EntityId, OutcomeProof>,
}

impl UnderstandingRecoveryControl {
    pub fn is_empty(&self) -> bool {
        self.episodes.is_empty() && self.events.is_empty()
    }

    pub fn attests_event(&self, id: EntityId) -> bool {
        self.events.contains_key(&id)
    }

    pub fn collect(
        episodes: &EpisodeStore,
        outcomes: &OutcomeStore,
        command: &LifecycleCommand,
        event_allowed: impl Fn(EntityId) -> bool,
    ) -> Result<Self, UnderstandingError> {
        let attest = |mut draft: PortableDraft| {
            if draft.dependencies.is_empty()
                || !draft.dependencies.iter().all(|reference| {
                    command.targets.contains(&reference.source)
                        && command.scope.allowed_sources.contains(&reference.source)
                        && current_reference(&episodes.sources, reference)
                })
                || !references_allowed(
                    &episodes.reader,
                    &draft.dependencies.iter().collect::<Vec<_>>(),
                )
            {
                return Ok(None);
            }
            draft.related.sort();
            draft.related.dedup();
            let Some(revision) = existing_revision(&episodes.reader, &draft)? else {
                return Ok(None);
            };
            Ok::<_, UnderstandingError>(Some(Projection {
                revision,
                draft_hash: digest(&draft).map_err(persistence)?,
                dependencies: draft.dependencies,
            }))
        };
        let mut control = Self::default();
        for draft in episodes.portable_drafts(command)? {
            if let Some(projection) = attest(draft)? {
                control
                    .episodes
                    .insert(projection.revision.entity_id, projection);
            }
        }
        for (draft, original) in outcomes.recovery_drafts()? {
            if event_allowed(draft.id)
                && let Some(projection) = attest(draft)?
            {
                control.events.insert(
                    projection.revision.entity_id,
                    OutcomeProof {
                        projection,
                        original,
                    },
                );
            }
        }
        Ok(control)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PortableEpisode {
    schema_version: u32,
    projection: String,
    record: EpisodeRecord,
    observations: Vec<ObservationRecord>,
    threads: Vec<ThreadRecord>,
    summary: Option<EpisodeSummary>,
    restored_execution_authority: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PortableOutcome {
    schema_version: u32,
    projection: String,
    id: EntityId,
    logical_action: RunId,
    event: WorkEventProposal,
    original_proposal: WorkEventProposal,
    object: Option<RevisionRef>,
    links: Vec<EventLink>,
    contribution: ContributionRecord,
    occurred: OccurrenceTime,
    known_at: TimeMark,
    canonical_groups: Vec<String>,
    verification_scope: Option<VerificationScope>,
    adds_independent_support: bool,
    project_review: Option<ProjectReview>,
    restored_execution_authority: bool,
}

#[derive(Serialize)]
struct SelectedOutcome {
    row: WorkEventRecord,
    project_review: Option<ProjectReview>,
}

#[derive(Default, Serialize)]
pub struct PreparedUnderstanding {
    episodes: BTreeMap<EntityId, (PortableEpisode, Projection)>,
    events: BTreeMap<EntityId, (SelectedOutcome, Projection)>,
    threads: BTreeMap<EntityId, ThreadRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnderstandingRecoveryReceipt {
    pub episodes: usize,
    pub observations: usize,
    pub threads: usize,
    pub events: usize,
    pub sequence: u64,
}

type RecoveryReadGate = Arc<dyn Fn(&Epochs) -> bool + Send + Sync>;

fn persistence(_: impl std::fmt::Display) -> UnderstandingError {
    UnderstandingError::Persistence
}

fn available(
    proof: &Projection,
    object: &PortableObject,
    sources: &SourceStore,
) -> Result<bool, UnderstandingError> {
    if object.revision != proof.revision {
        return Ok(false);
    }
    let draft = PortableDraft {
        id: object.revision.entity_id,
        kind: object.kind.clone(),
        dependencies: proof.dependencies.clone(),
        related: object.related_entities.clone(),
        body: object.body.clone(),
    };
    if digest(&draft).map_err(persistence)? != proof.draft_hash {
        return Err(UnderstandingError::Invalid);
    }
    Ok(proof
        .dependencies
        .iter()
        .all(|reference| current_reference(sources, reference)))
}

impl PreparedUnderstanding {
    pub fn prepare(
        objects: impl IntoIterator<Item = PortableObject>,
        control: &UnderstandingRecoveryControl,
        sources: &SourceStore,
        memory: &MemoryRepository,
    ) -> Result<Self, UnderstandingError> {
        let mut plan = Self::default();
        for object in objects {
            let id = object.revision.entity_id;
            if object.module_id != "UND" {
                return Err(UnderstandingError::Invalid);
            }
            match object.kind {
                PortableKind::Episode => {
                    let Some(proof) = control.episodes.get(&id) else {
                        continue;
                    };
                    if !available(proof, &object, sources)? {
                        continue;
                    }
                    let episode: PortableEpisode =
                        serde_json::from_value(object.body).map_err(persistence)?;
                    if episode.schema_version != 1
                        || episode.projection != "current_episode"
                        || episode.restored_execution_authority
                        || episode.record.episode.id != id
                        || episode.record.use_scope != UseScope::LongTerm
                        || episode.observations.is_empty()
                        || episode
                            .record
                            .observation_keys
                            .iter()
                            .map(String::as_str)
                            .ne(episode.observations.iter().map(|o| o.key.as_str()))
                        || episode.observations.iter().any(|observation| {
                            observation.episode_id != id
                                || observation.input.use_scope != UseScope::LongTerm
                                || observation.key != observation.input.key()
                                || observation.fingerprint != observation.input.fingerprint()
                        })
                        || episode
                            .summary
                            .as_ref()
                            .is_some_and(|summary| summary.episode_id != id)
                        || plan.episodes.insert(id, (episode, proof.clone())).is_some()
                    {
                        return Err(UnderstandingError::Invalid);
                    }
                }
                PortableKind::Outcome => {
                    let Some(proof) = control.events.get(&id) else {
                        continue;
                    };
                    if !available(&proof.projection, &object, sources)? {
                        continue;
                    }
                    if let Some(outcome) = decode_outcome(object, &proof.original, sources, memory)?
                        && plan
                            .events
                            .insert(id, (outcome, proof.projection.clone()))
                            .is_some()
                    {
                        return Err(UnderstandingError::Invalid);
                    }
                }
                _ => return Err(UnderstandingError::Invalid),
            }
        }
        for (id, (episode, _)) in &plan.episodes {
            for thread in &episode.threads {
                if thread.use_scope != UseScope::LongTerm
                    || !episode
                        .record
                        .episode
                        .thread_ids
                        .contains(&thread.thread.id)
                    || !thread.thread.episodes.contains(id)
                {
                    return Err(UnderstandingError::Invalid);
                }
                if let Some(existing) = plan.threads.get(&thread.thread.id) {
                    if digest(existing).map_err(persistence)?
                        != digest(thread).map_err(persistence)?
                    {
                        return Err(UnderstandingError::Invalid);
                    }
                } else {
                    plan.threads.insert(thread.thread.id, thread.clone());
                }
            }
        }
        for thread in plan.threads.values_mut() {
            thread.thread.episodes.retain(|id| {
                plan.episodes.get(id).is_some_and(|(episode, _)| {
                    episode
                        .record
                        .episode
                        .thread_ids
                        .contains(&thread.thread.id)
                })
            });
        }
        plan.events.retain(|_, (event, _)| {
            plan.episodes.contains_key(&event.row.event.episode_id)
                && event
                    .row
                    .event
                    .thread_id
                    .is_none_or(|id| plan.threads.contains_key(&id))
        });
        Ok(plan)
    }

    pub fn restore(
        &self,
        episodes: &EpisodeStore,
        outcomes: &mut OutcomeStore,
        operation: RunId,
        epochs: Epochs,
        live: impl Fn() -> bool,
        read: RecoveryReadGate,
    ) -> Result<UnderstandingRecoveryReceipt, UnderstandingError> {
        let valid = || {
            live()
                && self
                    .episodes
                    .values()
                    .map(|(_, p)| p)
                    .chain(self.events.values().map(|(_, p)| p))
                    .all(|proof| {
                        proof
                            .dependencies
                            .iter()
                            .all(|reference| current_reference(&episodes.sources, reference))
                    })
        };
        if !valid() {
            return Err(UnderstandingError::Unavailable);
        }
        let mut permits = BTreeMap::new();
        for (id, (event, proof)) in &self.events {
            permits.insert(
                *id,
                RecoveredEventPermit {
                    digest: digest(&event.row).map_err(persistence)?,
                    dependencies: proof.dependencies.clone(),
                    history_from: event
                        .project_review
                        .as_ref()
                        .filter(|review| review.command.intent.expected_review.is_some())
                        .map(|review| review.command.intent.known_at.clone()),
                },
            );
        }
        let sequence = if self.episodes.is_empty() {
            episodes.writer.memory_seq().map_err(persistence)?
        } else {
            let revisions = self
                .events
                .values()
                .filter_map(|(event, _)| event.project_review.as_ref())
                .map(|review| InitialRevision {
                    entity_key: format!("project-review:{}", review.revision.entity_id),
                    revision: review.revision.number,
                })
                .collect::<Vec<_>>();
            episodes
                .writer
                .restore_command(
                    &CommandSpec {
                        idempotency_key: format!("und:restore:{operation}"),
                        input_hash: digest(self).map_err(persistence)?,
                        epochs,
                        compare_and_swap: vec![],
                    },
                    &revisions,
                    || {
                        valid().then_some(()).ok_or_else(|| {
                            StorageError::Rejected("understanding_restore_revoked".into())
                        })
                    },
                    |tx| self.insert(tx),
                )
                .map_err(persistence)?
                .memory_seq
        };
        outcomes.recovery = Some(RecoveredEventAccess {
            live: read,
            permits: Arc::new(RecoveredOutcomeReads(permits)),
            archive_only: true,
        });
        Ok(UnderstandingRecoveryReceipt {
            episodes: self.episodes.len(),
            observations: self
                .episodes
                .values()
                .map(|(episode, _)| episode.observations.len())
                .sum(),
            threads: self.threads.len(),
            events: self.events.len(),
            sequence,
        })
    }

    fn insert(&self, tx: &TxContext<'_>) -> memoweave_storage::Result<serde_json::Value> {
        for (id, (episode, proof)) in &self.episodes {
            let record = &episode.record;
            tx.execute(
                "INSERT INTO und_episodes VALUES(?1,?2,?3,?4,?5)",
                params![
                    id.to_string(),
                    record.track_key,
                    record.start_ms,
                    record.end_ms,
                    encoded(record)?
                ],
            )?;
            for observation in &episode.observations {
                let body = encoded(observation)?;
                tx.execute(
                    "INSERT INTO und_observations VALUES(?1,?2,?3,?4)",
                    params![
                        observation.key,
                        observation.fingerprint,
                        id.to_string(),
                        body
                    ],
                )?;
                tx.execute(
                    "INSERT INTO und_observation_history VALUES(?1,?2,?3)",
                    params![
                        observation.key,
                        i64::try_from(observation.revision).map_err(|_| StorageError::Conflict)?,
                        body
                    ],
                )?;
            }
            if let Some(summary) = &episode.summary {
                let body = encoded(summary)?;
                tx.execute(
                    "INSERT INTO und_summaries VALUES(?1,?2)",
                    params![id.to_string(), body],
                )?;
                tx.execute(
                    "INSERT INTO und_summary_history VALUES(?1,?2,?3)",
                    params![summary.operation_id.to_string(), id.to_string(), body],
                )?;
            }
            insert_projection(tx, PortableKind::Episode, proof)?;
        }
        for (id, thread) in &self.threads {
            tx.execute(
                "INSERT INTO und_threads VALUES(?1,?2,?3)",
                params![
                    id.to_string(),
                    thread.binding.as_ref().map(topic_key),
                    encoded(thread)?
                ],
            )?;
            for episode in &thread.thread.episodes {
                tx.execute(
                    "INSERT INTO und_thread_episodes VALUES(?1,?2)",
                    params![id.to_string(), episode.to_string()],
                )?;
            }
        }
        for (id, (event, proof)) in &self.events {
            let row = &event.row;
            let occurred = match &row.occurred {
                OccurrenceTime::Known { at } => Some(at.utc.timestamp_millis()),
                _ => None,
            };
            tx.execute(
                "INSERT INTO und_work_events VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    id.to_string(),
                    row.command.logical_action.to_string(),
                    row.event.project.map(|p| p.to_string()),
                    occurred,
                    row.known_at.utc.timestamp_millis(),
                    encoded(row)?
                ],
            )?;
            if let Some(review) = &event.project_review {
                tx.execute(
                    "INSERT INTO und_project_reviews VALUES(?1,?2,?3,?4)",
                    params![
                        id.to_string(),
                        i64::try_from(review.revision.number)
                            .map_err(|_| StorageError::Conflict)?,
                        review.command.intent.known_at.utc.timestamp_millis(),
                        encoded(review)?
                    ],
                )?;
            }
            insert_projection(tx, PortableKind::Outcome, proof)?;
        }
        tx.emit(
            "understanding.restore.committed",
            json!({"episodes": self.episodes.len(), "events": self.events.len()}),
        )?;
        Ok(json!(true))
    }
}

fn decode_outcome(
    object: PortableObject,
    identity: &OutcomeIdentity,
    sources: &SourceStore,
    memory: &MemoryRepository,
) -> Result<Option<SelectedOutcome>, UnderstandingError> {
    let mut body: PortableOutcome = serde_json::from_value(object.body).map_err(persistence)?;
    if body.schema_version != 1
        || body.projection != "current_outcome"
        || body.id != object.revision.entity_id
        || body.restored_execution_authority
        || body.adds_independent_support
        || body.event.use_scope != UseScope::LongTerm
        || body.original_proposal.use_scope != UseScope::LongTerm
        || body.known_at.validate().is_err()
        || body.occurred.validate().is_err()
    {
        return Err(UnderstandingError::Invalid);
    }
    if let Some(review) = &body.project_review {
        let intent = &review.command.intent;
        if intent.event != body.id
            || review.revision.entity_id != body.id
            || intent.expected_fingerprint != identity.fingerprint
            || intent.project != body.event.project
            || intent.use_scope != UseScope::LongTerm
            || intent.known_at.validate().is_err()
            || intent.known_at.utc < body.known_at.utc
        {
            return Err(UnderstandingError::Invalid);
        }
        if intent.project.is_some_and(|id| {
            !memory.entity(id).is_ok_and(|project| {
                project.entity.kind == EntityKind::Project && project.entity.redirected_to.is_none()
            })
        }) || !sources
            .resolve(&review.command.confirmation, &UseScope::LongTerm)
            .is_ok_and(|resolved| {
                resolved.source_kind == SourceKind::UserCorrection
                    && resolved.exact_text.as_deref()
                        == Some(project_review_confirmation(intent).as_str())
            })
        {
            return Ok(None);
        }
    } else if body.event.project != body.original_proposal.project {
        return Err(UnderstandingError::Invalid);
    }
    body.event.project = body.original_proposal.project;
    let selected = SelectedOutcome {
        row: WorkEventRecord {
            project_review: None,
            project_review_confirmation: None,
            id: body.id,
            command: OutcomeCommand {
                operation: identity.operation,
                logical_action: body.logical_action,
                proposal: body.original_proposal,
                object: body.object,
                links: body.links,
                epochs: identity.epochs.clone(),
            },
            event: body.event,
            contribution: body.contribution,
            occurred: body.occurred,
            known_at: body.known_at,
            canonical_groups: body.canonical_groups,
            verification_scope: body.verification_scope,
            adds_independent_support: false,
            fingerprint: identity.fingerprint.clone(),
            fingerprint_version: identity.fingerprint_version,
        },
        project_review: body.project_review,
    };
    if OutcomeStore::validate_outcome_entities(memory, &selected.row.command).is_err() {
        return Ok(None);
    }
    Ok(Some(selected))
}

fn encoded(value: &impl Serialize) -> memoweave_storage::Result<String> {
    serde_json::to_string(value).map_err(|_| StorageError::Conflict)
}

fn insert_projection(
    tx: &TxContext<'_>,
    kind: PortableKind,
    proof: &Projection,
) -> memoweave_storage::Result<()> {
    tx.execute(
        "INSERT INTO und_portable_revisions VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            proof.revision.entity_id.to_string(),
            encoded(&kind)?,
            i64::try_from(proof.revision.number).map_err(|_| StorageError::Conflict)?,
            proof.revision.revision_id.to_string(),
            proof.draft_hash,
            encoded(&proof.dependencies)?
        ],
    )?;
    Ok(())
}

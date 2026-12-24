//! Publish the minimum desktop work view under the current paired-device policy.
use super::PhoneControlState;
use crate::{
    desktop_import_activity::ImportActivities,
    desktop_root::text_retention_key,
    profile::memory_resource,
    timeline::{TimelineAuthority, TimelineService},
};
use chrono::{DateTime, Utc};
use memoweave_domain::{DeviceId, SourceKind, SourceRef, TimeMark};
use memoweave_ingestion::SourceStore;
use memoweave_policy::{
    DataRoute, PolicyCacheStamp, PolicySnapshot, Resource, ScopeQuery, Stage, UseScope,
};
use memoweave_sync::{
    primary_session::{ReadProjection, TimelineProvider, WorkViewProvider},
    timeline_view::{MAX_TIMELINE_EVENTS, PhoneEventStage, PhoneTimelineEvent},
    transfers::TransferError,
    work_view::{MAX_WORK_TASKS, PhoneTaskState, PhoneTaskView},
};
use memoweave_tasks::{TaskRepository, TaskState};
use memoweave_understanding::{contracts::WorkStage, outcomes::OutcomeStore};
use std::{collections::BTreeSet, sync::Arc};

struct PhoneRead {
    state: Arc<PhoneControlState>,
    stamp: PolicyCacheStamp,
    policy: PolicySnapshot,
    now: DateTime<Utc>,
    route: DataRoute,
    memory_seq: u64,
    retention_revision: u64,
}

impl PhoneRead {
    fn new(state: Arc<PhoneControlState>, device: DeviceId) -> Result<Self, TransferError> {
        let profile = &state.profile;
        Ok(Self {
            stamp: profile.policy().cache_stamp().map_err(|_| TransferError::Denied)?,
            policy: profile.policy().snapshot().map_err(|_| TransferError::Denied)?,
            now: Utc::now(),
            route: DataRoute::PairedDevice { device_id: device.to_string() },
            memory_seq: profile.storage().memory_seq().map_err(|_| TransferError::Storage)?,
            retention_revision: profile.retention().readable_policy_revision()
                .map_err(|_| TransferError::Denied)?,
            state,
        })
    }

    fn authorize(&self, resource: Resource) -> Option<Option<DateTime<Utc>>> {
        let decision = self.state.profile.policy().decide(
            &ScopeQuery {
                stage: Stage::QueryDisplay,
                resource,
                purpose: "work_memory".into(),
                use_scope: UseScope::LongTerm,
                route: self.route.clone(),
                epochs: self.stamp.epochs.clone(),
            },
            self.now,
        ).ok()?;
        decision.allowed.then(|| {
            self.policy.grants.iter()
                .filter(|grant| decision.grants.contains(&grant.id))
                .filter_map(|grant| grant.expires_at)
                .min()
        })
    }

    fn memory_deadline(&self) -> Option<Option<DateTime<Utc>>> {
        if !self.state.admission.processing_allowed()
            || self.state.lifecycle.deletion_epoch() != self.stamp.epochs.deletion
        {
            return None;
        }
        self.authorize(memory_resource())
    }

    fn sources<'a>(
        &self,
        store: &SourceStore,
        sources: impl IntoIterator<Item = &'a SourceRef>,
        mut deadline: Option<DateTime<Utc>>,
        verified_copy_inputs: bool,
    ) -> Option<(Vec<String>, DateTime<Utc>)> {
        let retention = self.state.profile.retention();
        let mut keys = BTreeSet::new();
        let mut authorized_original = false;
        for source in sources {
            let key = text_retention_key(source);
            if !keys.insert(key.clone()) {
                continue;
            }
            let record = store.current(source, &UseScope::LongTerm).ok()?;
            if !self.state.lifecycle.allows_source(source) || !retention.allows(&key) {
                return None;
            }
            // The native-copy read gate already verified the immutable proof.
            // Its disclosure also requires every original in the input closure.
            if !verified_copy_inputs || record.kind != SourceKind::AgentArtifact {
                deadline = earliest(deadline, self.authorize(record.resource)?);
                authorized_original = true;
            }
        }
        if !authorized_original {
            return None;
        }
        let keys: Vec<_> = keys.into_iter().collect();
        let retain_until = DateTime::from_timestamp_millis(retention.next_deadline(&keys).ok()??)?;
        Some((keys, deadline.map_or(retain_until, |d| d.min(retain_until))))
    }

    fn finish<T>(
        self,
        items: Vec<T>,
        truncated: bool,
        keys: BTreeSet<String>,
        readable_until: Option<DateTime<Utc>>,
    ) -> ReadProjection<T> {
        let require_permission = !items.is_empty();
        ReadProjection {
            memory_seq: self.memory_seq,
            readable_until: readable_until.map(mark),
            items,
            truncated,
            still_current: Box::new(move || {
                let profile = &self.state.profile;
                profile.policy().cache_is_current(&self.stamp)
                    && profile.storage().memory_seq().is_ok_and(|seq| seq == self.memory_seq)
                    && self.state.lifecycle.deletion_epoch() == self.stamp.epochs.deletion
                    && (!require_permission || self.state.admission.processing_allowed())
                    && profile.retention().readable_policy_revision()
                        .is_ok_and(|revision| revision == self.retention_revision)
                    && keys.iter().all(|key| profile.retention().allows(key))
                    && readable_until.is_none_or(|until| until > Utc::now())
            }),
        }
    }
}

pub(super) fn provider(
    state: Arc<PhoneControlState>,
    sources: Arc<SourceStore>,
    tasks: Arc<TaskRepository>,
) -> WorkViewProvider {
    Arc::new(move |device, requested| {
        let access = PhoneRead::new(state.clone(), device)?;
        let mut views = Vec::new();
        let mut readable_until = None;
        let mut keys = BTreeSet::new();
        let mut truncated = false;
        if !requested.is_empty()
            && let Some(until) = access.memory_deadline()
        {
            let (mut records, more) = tasks.for_origins(requested).map_err(|_| TransferError::Storage)?;
            truncated = more;
            records.sort_by_key(|record| std::cmp::Reverse(record.recorded_at.as_ref().map(|time| time.utc)));
            for record in records {
                let Some((support, deadline)) = access.sources(&sources, record.source_refs(), until, false) else {
                    continue;
                };
                let title: String = record.task.title.chars().filter(|ch| !ch.is_control()).take(128).collect();
                if title.trim().is_empty() {
                    continue;
                }
                if views.len() == MAX_WORK_TASKS {
                    truncated = true;
                    break;
                }
                readable_until = earliest(readable_until, Some(deadline));
                keys.extend(support);
                views.push(PhoneTaskView {
                    revision: record.task.revision.clone(),
                    title,
                    state: phone_state(&record.task.state),
                    sources: requested.iter().filter(|source| {
                        record.origins.iter().any(|origin| origin.quote.source == **source)
                    }).cloned().collect(),
                });
            }
        }
        Ok(access.finish(views, truncated, keys, readable_until))
    })
}

pub(super) fn timeline_provider(
    state: Arc<PhoneControlState>,
    sources: Arc<SourceStore>,
    timeline: Arc<TimelineService>,
    outcomes: Arc<OutcomeStore>,
    imports: Arc<ImportActivities>,
) -> TimelineProvider {
    Arc::new(move |device, day| {
        let date = day.date().ok_or(TransferError::Invalid)?;
        let zone = day.timezone.parse().map_err(|_| TransferError::Invalid)?;
        let access = PhoneRead::new(state.clone(), device)?;
        if date > access.now.with_timezone(&zone).date_naive() {
            return Err(TransferError::Invalid);
        }
        let mut events = Vec::new();
        let mut keys = BTreeSet::new();
        let mut readable_until = None;
        let mut truncated = false;
        if let Some(until) = access.memory_deadline() {
            let authority = TimelineAuthority {
                scope: UseScope::LongTerm,
                epochs: access.stamp.epochs.clone(),
                now: mark(access.now),
                memory_seq: access.memory_seq,
                allowed: true,
            };
            for record in timeline.for_phone(date, zone, &authority).map_err(|_| TransferError::Storage)? {
                let (stage, support) = match record.stage.as_str() {
                    "import_started" | "import_receipt_recovered" => {
                        let stage = if record.stage == "import_started" {
                            PhoneEventStage::ImportStarted
                        } else {
                            PhoneEventStage::ImportReceiptRecovered
                        };
                        let required = imports.sources_for_timeline(record.id, &authority)
                            .map_err(|_| TransferError::Storage)?;
                        (stage, access.sources(&sources, &required, until, false))
                    }
                    _ => {
                        let Ok(outcome) = outcomes.event(record.id, &UseScope::LongTerm, &authority.epochs) else {
                            continue;
                        };
                        let proof = outcome.supporting_evidence().iter()
                            .map(|item| sources.evidence_inputs(item, &UseScope::LongTerm, 64))
                            .collect::<Result<Vec<_>, _>>();
                        let Ok(proof) = proof else { continue };
                        if proof.iter().flatten().any(|input| input.stored_scope != UseScope::LongTerm) {
                            continue;
                        }
                        let closure = proof.iter().flatten().map(|input| &input.reference.source);
                        (phone_stage(&outcome.event.stage), access.sources(&sources, closure, until, true))
                    }
                };
                let Some((support, deadline)) = support else {
                    continue;
                };
                if events.len() == MAX_TIMELINE_EVENTS {
                    truncated = true;
                    break;
                }
                keys.extend(support);
                readable_until = earliest(readable_until, Some(deadline));
                let clean_summary: String = record
                    .extent
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .take(120)
                    .collect();
                let summary = (!clean_summary.trim().is_empty()).then_some(clean_summary);
                events.push(PhoneTimelineEvent {
                    id: record.id,
                    occurred: record.occurred,
                    stage,
                    summary,
                });
            }
        }
        Ok(access.finish(events, truncated, keys, readable_until))
    })
}

fn mark(utc: DateTime<Utc>) -> TimeMark {
    TimeMark { utc, original_timezone: "UTC".into(), uncertainty_ms: 1 }
}

fn earliest(a: Option<DateTime<Utc>>, b: Option<DateTime<Utc>>) -> Option<DateTime<Utc>> {
    a.into_iter().chain(b).min()
}

fn phone_stage(stage: &WorkStage) -> PhoneEventStage {
    match stage {
        WorkStage::Mentioned => PhoneEventStage::Mentioned,
        WorkStage::Assigned => PhoneEventStage::Assigned,
        WorkStage::Planned => PhoneEventStage::Planned,
        WorkStage::Viewed => PhoneEventStage::Viewed,
        WorkStage::Editing => PhoneEventStage::Editing,
        WorkStage::ContentsChanged => PhoneEventStage::ContentsChanged,
        WorkStage::ArtifactAvailable => PhoneEventStage::ArtifactAvailable,
        WorkStage::DraftCreated => PhoneEventStage::DraftCreated,
        WorkStage::SavedCopy => PhoneEventStage::SavedCopy,
        WorkStage::SubmissionAttempted => PhoneEventStage::SubmissionAttempted,
        WorkStage::SubmissionFailed => PhoneEventStage::SubmissionFailed,
        WorkStage::Delivered => PhoneEventStage::Delivered,
        WorkStage::Accepted => PhoneEventStage::Accepted,
        WorkStage::UnknownResult => PhoneEventStage::UnknownResult,
        WorkStage::Cancelled => PhoneEventStage::Cancelled,
    }
}

fn phone_state(state: &TaskState) -> PhoneTaskState {
    match state {
        TaskState::AwaitingClarification => PhoneTaskState::AwaitingClarification,
        TaskState::Pending => PhoneTaskState::Pending,
        TaskState::InProgress => PhoneTaskState::InProgress,
        TaskState::WaitingOthers => PhoneTaskState::WaitingOthers,
        TaskState::Blocked => PhoneTaskState::Blocked,
        TaskState::AwaitingAcceptance => PhoneTaskState::AwaitingAcceptance,
        TaskState::Completed => PhoneTaskState::Completed,
        TaskState::Cancelled => PhoneTaskState::Cancelled,
    }
}

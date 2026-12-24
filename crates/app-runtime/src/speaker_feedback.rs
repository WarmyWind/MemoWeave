//! Explicit attribution of one visible transcript segment. Only the native
//! confirmation path can admit the exact typed command to the identity owner.
use crate::{
    desktop_modules::ScopeRead,
    event_details::{EventDetailService, SpeakerPoint, stable_id},
    feedback_dispatch::IdentityFeedbackHandler,
    native_user_input::NativeUserInputs,
    work_registry::{RootWorkRegistry, WorkGate},
};
use memoweave_desktop::{DesktopView, DetailContext, DetailPerson, UiError, error};
use memoweave_domain::*;
use memoweave_identity::{PersonRef, revisions::*};
use memoweave_ingestion::{RepresentationExtension, TextArtifact};
use memoweave_memory::{Entity, EntityKind, EntityRevision, MemoryError, feedback::*};
use memoweave_policy::UseScope;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

const REVIEW_LIFETIME_MS: i64 = 120_000;
const REVIEW_LIMIT: usize = 64;

fn stale() -> UiError {
    error(
        "speaker_review_stale",
        "语音片段、人物或授权已变化，请刷新后重新核对。",
    )
}

#[derive(Default)]
pub(crate) struct SpeakerAdmission {
    active: Mutex<Option<(String, WorkGate)>>,
}

impl SpeakerAdmission {
    pub(crate) fn allows(&self, command: &IdentityCorrectionCommand) -> bool {
        self.active.lock().is_ok_and(|active| {
            active.as_ref().is_some_and(|(hash, live)| {
                feedback_payload_hash(command)
                    .as_ref()
                    .is_ok_and(|value| value == hash)
                    && live()
            })
        })
    }

    fn confirm<T>(
        &self,
        hash: String,
        live: WorkGate,
        apply: impl FnOnce() -> T,
    ) -> Result<T, UiError> {
        if !live() {
            return Err(stale());
        }
        {
            let mut active = self.active.lock().map_err(|_| stale())?;
            if active.is_some() {
                return Err(stale());
            }
            *active = Some((hash, live));
        }
        struct Clear<'a>(&'a SpeakerAdmission);
        impl Drop for Clear<'_> {
            fn drop(&mut self) {
                if let Ok(mut active) = self.0.active.lock() {
                    *active = None;
                }
            }
        }
        let _clear = Clear(self);
        Ok(apply())
    }
}

struct Plan {
    context: DetailContext,
    record: EntityId,
    version: String,
    key: String,
    point: SpeakerPoint,
    person: EntityId,
    person_revision: RevisionRef,
    epochs: Epochs,
    expires_ms: i64,
}

struct Applied {
    plan: Plan,
    revision: RevisionRef,
    epochs: Epochs,
}

pub(crate) struct RootSpeakerFeedbackService {
    details: Arc<EventDetailService>,
    user_inputs: Arc<NativeUserInputs>,
    works: Arc<RootWorkRegistry>,
    admission: Arc<SpeakerAdmission>,
    write_scope: ScopeRead,
    plans: Mutex<BTreeMap<RunId, Plan>>,
    applied: Mutex<BTreeMap<RunId, Applied>>,
    serial: Mutex<()>,
}

impl RootSpeakerFeedbackService {
    pub(crate) fn new(
        details: Arc<EventDetailService>,
        user_inputs: Arc<NativeUserInputs>,
        works: Arc<RootWorkRegistry>,
        admission: Arc<SpeakerAdmission>,
        write_scope: ScopeRead,
    ) -> Self {
        Self {
            details,
            user_inputs,
            works,
            admission,
            write_scope,
            plans: Mutex::default(),
            applied: Mutex::default(),
            serial: Mutex::default(),
        }
    }

    fn person(&self, id: EntityId) -> Result<EntityRevision, UiError> {
        let person = self.details.memory.entity(id).map_err(|_| stale())?;
        if person.entity.kind != EntityKind::Person || person.entity.redirected_to.is_some() {
            return Err(stale());
        }
        Ok(person)
    }

    pub(crate) fn search(&self, name: &str) -> Result<DesktopView, UiError> {
        let state = self.details.current()?;
        if name.trim().is_empty() || name.len() > 256 {
            return Err(error("invalid_person", "请输入人物称呼。"));
        }
        let options = self
            .details
            .memory
            .find_entities(name.trim(), None)
            .map_err(|_| stale())?
            .into_iter()
            .filter(|person| {
                person.entity.kind == EntityKind::Person && person.entity.redirected_to.is_none()
            })
            .take(32)
            .map(|person| DetailPerson {
                id: person.entity.id,
                name: person.entity.name,
                status: "person".into(),
            })
            .collect();
        if self.details.current()?.epochs != state.epochs {
            return Err(stale());
        }
        Ok(DesktopView::SpeakerPeople { options })
    }

    pub(crate) fn create_person(
        &self,
        context: DetailContext,
        record: EntityId,
        version: &str,
        key: &str,
        name: &str,
        request: RunId,
    ) -> Result<DesktopView, UiError> {
        let state = self.details.current()?;
        if !(self.write_scope)(&state.scope, &state.epochs) {
            return Err(stale());
        }
        self.details.speaker_point(context, record, version, key)?;
        let id = EntityId::try_from(stable_id(&("user-created-speaker", request)).as_uuid())
            .map_err(|_| stale())?;
        let write = self.write_scope.clone();
        let scope = state.scope.clone();
        let epochs = state.epochs.clone();
        let gate: WorkGate = Arc::new(move || write(&scope, &epochs));
        let person = self
            .works
            .execute(state.scope, gate, |work| {
                self.details.memory.create_entity_guarded(
                    Entity {
                        id,
                        kind: EntityKind::Person,
                        name: name.trim().into(),
                        scope_project: None,
                        aliases: vec![],
                        redirected_to: None,
                    },
                    state.epochs,
                    || work.is_live(),
                )
            })
            .map_err(|_| stale())?
            .map_err(|_| stale())?;
        Ok(DesktopView::SpeakerPeople {
            options: vec![DetailPerson {
                id,
                name: person.entity.name,
                status: "person".into(),
            }],
        })
    }

    pub(crate) fn preview(
        &self,
        context: DetailContext,
        record: EntityId,
        version: &str,
        key: &str,
        person: EntityId,
    ) -> Result<DesktopView, UiError> {
        let state = self.details.current()?;
        if !(self.write_scope)(&state.scope, &state.epochs) {
            return Err(stale());
        }
        let (detail, point) = self.details.speaker_point(context, record, version, key)?;
        let person = self.person(person)?;
        let unit = detail
            .sources
            .iter()
            .flat_map(|source| &source.units)
            .find(|unit| unit.speaker_review_key.as_deref() == Some(key))
            .ok_or_else(stale)?;
        let before = unit
            .speaker
            .as_ref()
            .map_or_else(|| "尚未确认".into(), |speaker| speaker.name.clone());
        let impacts = detail
            .tasks
            .iter()
            .map(|task| format!("关联任务《{}》待复核。", task.title))
            .collect();
        let token = RunId::new();
        let now = state.now.utc.timestamp_millis();
        let mut plans = self.plans.lock().map_err(|_| stale())?;
        plans.retain(|_, plan| plan.expires_ms > now && plan.epochs == state.epochs);
        if plans.len() >= REVIEW_LIMIT {
            return Err(error("speaker_review_busy", "待确认片段过多，请稍后重试。"));
        }
        plans.insert(
            token,
            Plan {
                context,
                record,
                version: version.into(),
                key: key.into(),
                point,
                person: person.entity.id,
                person_revision: person.revision,
                epochs: state.epochs,
                expires_ms: now + REVIEW_LIFETIME_MS,
            },
        );
        Ok(DesktopView::SpeakerReviewPreview {
            token,
            record_id: record,
            before,
            after: person.entity.name,
            impacts,
        })
    }

    pub(crate) fn apply(&self, token: RunId) -> Result<DesktopView, UiError> {
        let _serial = self.serial.try_lock().map_err(|_| stale())?;
        let state = self.details.current()?;
        let identities = self.details.identities.as_ref().ok_or_else(stale)?;
        let now = state.now.utc.timestamp_millis();
        if state.scope != UseScope::LongTerm || !(self.write_scope)(&state.scope, &state.epochs) {
            return Err(stale());
        }
        {
            let mut applied = self.applied.lock().map_err(|_| stale())?;
            applied.retain(|_, applied| {
                applied.plan.expires_ms > now && applied.epochs == state.epochs
            });
            if let Some(applied) = applied.get(&token) {
                self.details
                    .context_detail(applied.plan.context, applied.plan.record)?;
                let point = &applied.plan.point;
                let head = identities
                    .current(point.cluster, &point.segment, &state.scope)
                    .map_err(|_| stale())?;
                if head.revision != applied.revision {
                    return Err(stale());
                }
                return Ok(DesktopView::SpeakerReviewApplied {
                    record_id: applied.plan.record,
                    revision: applied.revision.clone(),
                    requires_reassessment: true,
                });
            }
        }
        let plan = self
            .plans
            .lock()
            .map_err(|_| stale())?
            .remove(&token)
            .ok_or_else(stale)?;
        if plan.epochs != state.epochs
            || plan.expires_ms <= now
            || self
                .details
                .speaker_point(plan.context, plan.record, &plan.version, &plan.key)?
                .1
                != plan.point
            || self.person(plan.person)?.revision != plan.person_revision
        {
            return Err(stale());
        }
        let mut intent = IdentityCorrectionIntent {
            operation: token,
            cluster: plan.point.cluster,
            segment: plan.point.segment.clone(),
            expected_revision: plan.point.expected_revision.clone(),
            action: IdentityCorrectionAction::Assign {
                person: PersonRef {
                    entity_id: plan.person,
                },
            },
            use_scope: UseScope::LongTerm,
            epochs: state.epochs.clone(),
        };
        let (confirmation, epochs) = self.user_inputs.publish_linked(
            "用户确认语音片段发言人",
            state.epochs.policy,
            vec![RepresentationExtension {
                namespace: "IDN.speaker_review".into(),
                schema_version: 1,
                artifact: TextArtifact::Excerpt,
                payload: serde_json::json!({}),
                dependencies: vec![plan.point.transcript.clone()],
            }],
            |updated| {
                intent.epochs = updated.clone();
                correction_text(&intent)
            },
        )?;
        if epochs.deletion != state.epochs.deletion {
            return Err(stale());
        }
        let command = IdentityCorrectionCommand {
            intent,
            confirmation,
        };
        let hash = feedback_payload_hash(&command).map_err(|_| stale())?;
        let expires = plan.expires_ms;
        let scope_gate = self.write_scope.clone();
        let epoch_gate = epochs.clone();
        let live: WorkGate = Arc::new(move || {
            scope_gate(&UseScope::LongTerm, &epoch_gate)
                && chrono::Utc::now().timestamp_millis() < expires
        });
        let details = self.details.clone();
        let context = plan.context;
        let record = plan.record;
        let version = plan.version.clone();
        let key = plan.key.clone();
        let point = plan.point.clone();
        let person = plan.person;
        let person_revision = plan.person_revision.clone();
        let reader: FeedbackReader = Arc::new(move |intent| {
            if details
                .speaker_point(context, record, &version, &key)
                .map_err(|_| MemoryError::Unavailable)?
                .1
                != point
                || details
                    .memory
                    .entity(person)
                    .map_err(|_| MemoryError::Unavailable)?
                    .revision
                    != person_revision
            {
                return Err(MemoryError::Conflict);
            }
            Ok(FeedbackSnapshot {
                stamp: FeedbackStamp {
                    revision: point
                        .expected_revision
                        .as_ref()
                        .map_or(1, |revision| revision.number),
                    epochs: intent.epochs.clone(),
                },
                allowed_sources: vec![point.segment.source.clone()],
                impacts: point
                    .expected_revision
                    .iter()
                    .map(|revision| FeedbackImpact {
                        owner: FeedbackOwner::Idn,
                        revision: revision.clone(),
                        sources: vec![point.segment.source.clone()],
                        effect: FeedbackEffect::InvalidateContext,
                    })
                    .collect(),
            })
        });
        let result = self
            .works
            .execute(UseScope::LongTerm, live, |permit| {
                let live: WorkGate = Arc::new(move || permit.is_live());
                let service_live = live.clone();
                let service = FeedbackService::new(
                    self.details.memory.clone(),
                    reader,
                    Arc::new(move |_, _| service_live()),
                );
                let prepared = service
                    .prepare(FeedbackIntent {
                        operation: token,
                        kind: FeedbackKind::Identity,
                        target: FeedbackTarget::Evidence {
                            reference: plan.point.transcript.clone(),
                        },
                        change_sha256: hash.clone(),
                        use_scope: UseScope::LongTerm,
                        epochs: epochs.clone(),
                        known_at: state.now,
                        meaning_scope: None,
                        explicit_general_scope: false,
                    })
                    .map_err(|_| stale())?;
                self.admission
                    .confirm(hash, live, || {
                        service.dispatch_external(
                            &prepared,
                            &IdentityFeedbackHandler::new(identities.clone(), command),
                        )
                    })?
                    .map_err(|_| stale())
            })
            .map_err(|_| stale())??;
        let view = DesktopView::SpeakerReviewApplied {
            record_id: plan.record,
            revision: result.revision.clone(),
            requires_reassessment: result.requires_reassessment,
        };
        let mut applied = self.applied.lock().map_err(|_| stale())?;
        applied.retain(|_, applied| applied.epochs == epochs);
        applied.insert(
            token,
            Applied {
                plan,
                revision: result.revision,
                epochs,
            },
        );
        Ok(view)
    }
}

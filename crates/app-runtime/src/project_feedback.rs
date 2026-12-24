//! Root owns user-action previews and proof creation; UND owns the correction.
//! No UI-supplied path, revision object or serialized command is executable.
use crate::{
    desktop_modules::ScopeRead, event_details::EventDetailService,
    feedback_dispatch::ProjectFeedbackHandler, native_user_input::NativeUserInputs,
};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::{EntityKind, MemoryError, feedback::*};
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_understanding::project_reviews::*;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

struct Plan {
    event: EntityId,
    version: String,
    project: Option<EntityId>,
    project_revision: Option<RevisionRef>,
    scope: UseScope,
    epochs: Epochs,
    expires_ms: i64,
}
struct Applied {
    event: EntityId,
    revision: RevisionRef,
    scope: UseScope,
    epochs: Epochs,
    expires_ms: i64,
}
pub struct RootProjectFeedbackService {
    details: Arc<EventDetailService>,
    device: DeviceId,
    resource: Resource,
    native_inputs: Option<(Arc<NativeUserInputs>, ScopeRead)>,
    plans: Mutex<BTreeMap<RunId, Plan>>,
    applied: Mutex<BTreeMap<RunId, Applied>>,
}
fn unavailable() -> UiError {
    error("feedback_stale", "当前记录或授权已变化，请刷新后核对。")
}
impl RootProjectFeedbackService {
    pub fn new(
        details: Arc<EventDetailService>,
        device: DeviceId,
        resource: Resource,
    ) -> Result<Self, UiError> {
        if resource.channel != Channel::TextInput
            || resource.id.is_empty()
            || !details.outcomes.project_correction_available()
        {
            return Err(error("feedback_not_ready", "项目纠正服务尚未连接。"));
        }
        Ok(Self {
            details,
            device,
            resource,
            native_inputs: None,
            plans: Mutex::new(BTreeMap::new()),
            applied: Mutex::new(BTreeMap::new()),
        })
    }
    pub(crate) fn with_native_user_inputs(
        mut self,
        user_inputs: Arc<NativeUserInputs>,
        scope: ScopeRead,
    ) -> Self {
        self.native_inputs = Some((user_inputs, scope));
        self
    }
    pub fn search(&self, name: &str) -> Result<DesktopView, UiError> {
        self.details.current()?;
        if name.trim().is_empty() || name.len() > 256 {
            return Err(error("invalid_project", "请输入完整项目名称。"));
        }
        let options = self
            .details
            .memory
            .find_entities(name.trim(), None)
            .map_err(|_| unavailable())?
            .into_iter()
            .filter(|e| e.entity.kind == EntityKind::Project)
            .take(50)
            .map(|e| DetailPerson {
                id: e.entity.id,
                name: e.entity.name.clone(),
                status: "project".into(),
            })
            .collect();
        Ok(DesktopView::ProjectOptions { options })
    }
    pub fn preview(
        &self,
        event: EntityId,
        version: &str,
        project: Option<EntityId>,
    ) -> Result<DesktopView, UiError> {
        let state = self.details.current()?;
        let detail = self.details.detail(event)?;
        if detail.version != version {
            return Err(unavailable());
        }
        let chosen = project
            .map(|id| self.details.memory.entity(id).map_err(|_| unavailable()))
            .transpose()?;
        if chosen.as_ref().is_some_and(|e| {
            e.entity.kind != EntityKind::Project || e.entity.redirected_to.is_some()
        }) {
            return Err(unavailable());
        }
        let before = detail.project.map_or_else(|| "尚未关联".into(), |p| p.name);
        let after = chosen
            .as_ref()
            .map_or_else(|| "解除项目关联".into(), |p| p.entity.name.clone());
        let impacts = detail
            .tasks
            .iter()
            .map(|t| format!("关联任务《{}》需要复核；本次不改动任务字段。", t.title))
            .collect();
        let token = RunId::new();
        let mut plans = self.plans.lock().map_err(|_| unavailable())?;
        plans.retain(|_, p| {
            p.expires_ms > state.now.utc.timestamp_millis()
                && p.scope == state.scope
                && p.epochs == state.epochs
        });
        if plans.len() >= 64 {
            return Err(error("feedback_busy", "待确认反馈过多，请稍后重试。"));
        }
        plans.insert(
            token,
            Plan {
                event,
                version: version.into(),
                project,
                project_revision: chosen.map(|e| e.revision),
                scope: state.scope,
                epochs: state.epochs,
                expires_ms: state.now.utc.timestamp_millis() + 120000,
            },
        );
        Ok(DesktopView::ProjectReviewPreview {
            token,
            event_id: event,
            before,
            after,
            impacts,
        })
    }
    fn proof(&self, intent: &ProjectReviewIntent) -> Result<EvidenceRef, UiError> {
        let text = project_review_confirmation(intent);
        let pending = Availability::Unavailable {
            reason: UnavailableReason::Pending,
        };
        let t = intent.known_at.clone();
        let record = SourceRecord {
            schema_version: 1,
            source: SourceRef {
                device_id: self.device,
                stream_id: StreamId::new(),
                sequence: 1,
            },
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            kind: SourceKind::UserCorrection,
            resource: self.resource.clone(),
            display_name: "用户确认项目归属".into(),
            mime_type: "text/plain".into(),
            content_sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
            content_bytes: text.len() as u64,
            time: TemporalContext {
                occurred: OccurrenceTime::Known { at: t.clone() },
                captured_at: t.clone(),
                received_at: t.clone(),
                recorded_at: t,
                valid: None,
                monotonic: None,
            },
            provenance: None,
            purpose: if matches!(intent.use_scope, UseScope::RunOnly { .. }) {
                ImportPurpose::ThisRun
            } else {
                ImportPurpose::Background
            },
            use_scope: intent.use_scope.clone(),
            availability: SourceAvailability {
                raw: pending.clone(),
                transcript: pending.clone(),
                excerpt: pending.clone(),
                image: pending,
            },
            processing: ProcessingState::Received,
            lifecycle: SourceLifecycle::Active,
            epochs: intent.epochs.clone(),
        };
        let accepted = self
            .details
            .sources
            .accept(record, text.as_bytes())
            .map_err(|_| unavailable())?;
        let parsed = self
            .details
            .sources
            .publish_representation_checked(
                &accepted.source,
                &accepted.revision,
                RepresentationView {
                    source: accepted.source.clone(),
                    revision: accepted.revision.clone(),
                    units: vec![ParsedUnit {
                        unit: DocumentUnit::UserStatement,
                        text: text.clone(),
                        audio_range: None,
                    }],
                    gaps: vec![],
                    audio_layout: None,
                    image_layout: None,
                    extensions: vec![],
                },
                false,
                |_| {
                    self.details
                        .current()
                        .is_ok_and(|s| s.scope == intent.use_scope && s.epochs == intent.epochs)
                },
            )
            .map_err(|_| unavailable())?;
        Ok(EvidenceRef {
            source: parsed.source,
            source_revision: parsed.revision,
            locator: EvidenceLocator::Text {
                unit: DocumentUnit::UserStatement,
                start_char: 0,
                end_char: text.chars().count() as u32,
            },
        })
    }
    pub fn apply(&self, token: RunId) -> Result<DesktopView, UiError> {
        let state = self.details.current()?;
        {
            let mut applied = self.applied.lock().map_err(|_| unavailable())?;
            applied.retain(|_, p| p.expires_ms > state.now.utc.timestamp_millis());
            if let Some(p) = applied.get(&token) {
                if p.scope != state.scope
                    || p.epochs != state.epochs
                    || self
                        .details
                        .outcomes
                        .event(p.event, &p.scope, &p.epochs)
                        .map_err(|_| unavailable())?
                        .project_review
                        .as_ref()
                        != Some(&p.revision)
                {
                    return Err(unavailable());
                }
                return Ok(DesktopView::ProjectReviewApplied {
                    event_id: p.event,
                    revision: p.revision.clone(),
                    requires_reassessment: true,
                });
            }
        }
        let plan = self
            .plans
            .lock()
            .map_err(|_| unavailable())?
            .remove(&token)
            .ok_or_else(unavailable)?;
        if plan.scope != state.scope
            || plan.epochs != state.epochs
            || plan.expires_ms <= state.now.utc.timestamp_millis()
            || self.details.detail(plan.event)?.version != plan.version
        {
            return Err(unavailable());
        }
        if let Some(id) = plan.project
            && self
                .details
                .memory
                .entity(id)
                .map_err(|_| unavailable())?
                .revision
                != *plan.project_revision.as_ref().ok_or_else(unavailable)?
        {
            return Err(unavailable());
        }
        let event = self
            .details
            .outcomes
            .event(plan.event, &plan.scope, &plan.epochs)
            .map_err(|_| unavailable())?;
        let target = event
            .event
            .evidence
            .first()
            .ok_or_else(unavailable)?
            .reference
            .clone();
        let expected_token = event.current_token();
        let mut intent = ProjectReviewIntent {
            operation: RunId::new(),
            event: plan.event,
            expected_fingerprint: event.fingerprint.clone(),
            expected_review: event.project_review.clone(),
            project: plan.project,
            use_scope: plan.scope.clone(),
            epochs: plan.epochs.clone(),
            known_at: state.now,
        };
        let confirmation = if let Some((user_inputs, _)) = &self.native_inputs {
            let expected_deletion = intent.epochs.deletion;
            let (reference, epochs) =
                user_inputs.publish("用户确认项目归属", intent.epochs.policy, |epochs| {
                    intent.epochs = epochs.clone();
                    project_review_confirmation(&intent)
                })?;
            if epochs.deletion != expected_deletion {
                return Err(unavailable());
            }
            reference
        } else {
            self.proof(&intent)?
        };
        let command = ProjectReviewCommand {
            intent: intent.clone(),
            confirmation,
        };
        let outcomes = self.details.outcomes.clone();
        let read_intent = intent.clone();
        let reader: FeedbackReader = Arc::new(move |_| {
            let current = outcomes
                .event(
                    read_intent.event,
                    &read_intent.use_scope,
                    &read_intent.epochs,
                )
                .map_err(|_| MemoryError::Unavailable)?;
            if current.current_token() != expected_token {
                return Err(MemoryError::Conflict);
            }
            let sources = current
                .supporting_evidence()
                .iter()
                .map(|e| e.source.clone())
                .collect::<Vec<_>>();
            let impacts = current
                .project_review
                .as_ref()
                .map(|r| FeedbackImpact {
                    owner: FeedbackOwner::Und,
                    revision: r.clone(),
                    sources: sources.clone(),
                    effect: FeedbackEffect::InvalidateContext,
                })
                .into_iter()
                .collect();
            Ok(FeedbackSnapshot {
                stamp: FeedbackStamp {
                    revision: current.project_review.as_ref().map_or(1, |r| r.number + 1),
                    epochs: read_intent.epochs.clone(),
                },
                allowed_sources: sources,
                impacts,
            })
        });
        let details = self.details.clone();
        let scope = plan.scope.clone();
        let epochs = intent.epochs.clone();
        let expiry = plan.expires_ms;
        let selected_project = plan.project.zip(plan.project_revision);
        let native_scope = self.native_inputs.as_ref().map(|(_, scope)| scope.clone());
        let service = FeedbackService::new(
            self.details.memory.clone(),
            reader,
            Arc::new(move |_, _| {
                // The native gate also runs inside the storage writer. It checks
                // authorization independently of the timeline's read watermark.
                let authorized = match &native_scope {
                    Some(check) => {
                        check(&scope, &epochs) && chrono::Utc::now().timestamp_millis() < expiry
                    }
                    None => details.current().is_ok_and(|s| {
                        s.scope == scope
                            && s.epochs == epochs
                            && s.now.utc.timestamp_millis() < expiry
                    }),
                };
                authorized
                    && selected_project.as_ref().is_none_or(|(project, revision)| {
                        details
                            .memory
                            .entity(*project)
                            .is_ok_and(|current| current.revision == *revision)
                    })
            }),
        );
        let prepared = service
            .prepare(FeedbackIntent {
                operation: intent.operation,
                kind: FeedbackKind::ProjectAssociation,
                target: FeedbackTarget::Evidence { reference: target },
                change_sha256: feedback_payload_hash(&command).map_err(|_| unavailable())?,
                use_scope: plan.scope.clone(),
                epochs: intent.epochs.clone(),
                known_at: intent.known_at.clone(),
                meaning_scope: None,
                explicit_general_scope: false,
            })
            .map_err(|_| unavailable())?;
        let result = service
            .dispatch_external(
                &prepared,
                &ProjectFeedbackHandler::new(self.details.outcomes.clone(), command),
            )
            .map_err(|_| unavailable())?;
        let mut applied = self.applied.lock().map_err(|_| unavailable())?;
        if applied.len() >= 64 {
            applied.clear()
        }
        applied.insert(
            token,
            Applied {
                event: plan.event,
                revision: result.revision.clone(),
                scope: plan.scope,
                epochs: intent.epochs,
                expires_ms: plan.expires_ms,
            },
        );
        Ok(DesktopView::ProjectReviewApplied {
            event_id: plan.event,
            revision: result.revision,
            requires_reassessment: result.requires_reassessment,
        })
    }
}

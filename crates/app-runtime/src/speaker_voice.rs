//! Native consent and local inference for the exact audio selected by the user.
use crate::{
    desktop_import_speech::{ImportSpeech, bound},
    desktop_modules::ScopeRead,
    event_details::{EventDetailService, SpeakerPoint, stable_id},
    native_user_input::NativeUserInputs,
    work_registry::{RootWorkRegistry, WorkGate},
};
use memoweave_desktop::{DesktopView, DesktopVoiceProfile, DetailContext, UiError, error};
use memoweave_domain::*;
use memoweave_identity::{
    IdentityError, MatchStatus, PersonRef, SpeakerSegment, VoiceQuality, VoiceRejection,
    embedder::SpeakerEmbedder,
    enrollment::{
        EnrollmentCommand, EnrollmentConsent, EnrollmentHead, EnrollmentReceipt, EnrollmentRuntime,
        EnrollmentStore, consent_text,
    },
    lifecycle::{VoiceControlAction, VoiceControlCommand, VoiceControlIntent, voice_control_text},
    revisions::IdentityRecord,
};
use memoweave_ingestion::{
    Availability, RepresentationExtension, SourceRecord, TextArtifact,
    importers::ImportWorkerClient,
};
use memoweave_memory::{EntityKind, EntityRevision};
use memoweave_model_gateway::{LocalProvider, config_for_install};
use memoweave_policy::UseScope;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const REVIEW_LIFETIME: Duration = Duration::from_secs(120);

#[path = "speaker_voice_suggestion.rs"]
mod suggestion;
#[path = "speaker_voice_capture.rs"]
mod capture;
#[cfg(windows)]
#[path = "speaker_voice_cluster.rs"]
pub(crate) mod cluster;

fn stale() -> UiError {
    error(
        "voice_enrollment_stale",
        "声音、人物或授权已变化，请重新打开原音核对。",
    )
}
fn unavailable() -> UiError {
    error(
        "voice_enrollment_unavailable",
        "本地声纹组件暂不可用，请核对语音组件。",
    )
}
fn enroll_error(cause: IdentityError) -> UiError {
    match cause {
        IdentityError::Rejected(VoiceRejection::TooShort) => error(
            "voice_sample_too_short",
            "登记需要至少 8 秒有效单人语音，请选择较长的片段。",
        ),
        IdentityError::Rejected(_) => error(
            "voice_sample_quality",
            "这段声音未达到登记所需的清晰度，请换一段独立录音。",
        ),
        IdentityError::Invalid => error(
            "voice_sample_not_admitted",
            "这段声音无法登记，请核对是否已登记或换一段录音。",
        ),
        IdentityError::Revoked => stale(),
        _ => unavailable(),
    }
}

#[derive(Default)]
pub(crate) struct VoiceAdmission(Mutex<Option<Arc<VoiceProof>>>);

struct VoiceProof {
    command: [u8; 32],
    audio: Option<(SourceRef, RevisionRef, String)>,
    live: WorkGate,
}

fn fingerprint(kind: &str, command: &impl Serialize) -> Option<[u8; 32]> {
    let bytes = serde_json::to_vec(&(kind, command)).ok()?;
    Some(Sha256::digest(bytes).into())
}

impl VoiceAdmission {
    pub(crate) fn permits(&self, kind: &str, command: &impl Serialize) -> bool {
        let Some(expected) = fingerprint(kind, command) else {
            return false;
        };
        self.active()
            .is_some_and(|proof| proof.command == expected && (proof.live)())
    }

    fn active(&self) -> Option<Arc<VoiceProof>> {
        self.0.lock().ok().and_then(|value| value.clone())
    }

    pub(crate) fn permits_audio_read(&self, source: &SourceRecord) -> bool {
        self.active().is_some_and(|proof| {
            proof
                .audio
                .as_ref()
                .is_some_and(|(reference, revision, hash)| {
                    &source.source == reference
                        && &source.revision == revision
                        && &source.content_sha256 == hash
                        && source.use_scope == UseScope::LongTerm
                        && source.availability.raw == Availability::Available
                })
                && (proof.live)()
        })
    }

    fn execute<T>(
        &self,
        kind: &str,
        command: &impl Serialize,
        audio: Option<&SourceRecord>,
        live: WorkGate,
        action: impl FnOnce() -> T,
    ) -> Result<T, UiError> {
        let command = fingerprint(kind, command).ok_or_else(stale)?;
        let audio = audio.map(|source| {
            (
                source.source.clone(),
                source.revision.clone(),
                source.content_sha256.clone(),
            )
        });
        if !live() {
            return Err(stale());
        }
        {
            let mut active = self.0.lock().map_err(|_| stale())?;
            if active.is_some() {
                return Err(stale());
            }
            *active = Some(Arc::new(VoiceProof {
                command,
                audio,
                live,
            }));
        }
        struct Clear<'a>(&'a VoiceAdmission);
        impl Drop for Clear<'_> {
            fn drop(&mut self) {
                if let Ok(mut active) = self.0.0.lock() {
                    *active = None;
                }
            }
        }
        let _clear = Clear(self);
        Ok(action())
    }
}

struct Deployment {
    root: PathBuf,
    python: PathBuf,
    speaker: Option<Arc<LocalProvider>>,
}

#[derive(Clone)]
struct Review {
    context: DetailContext,
    record_id: EntityId,
    version: String,
    key: String,
    point: SpeakerPoint,
    person: PersonRef,
    person_revision: RevisionRef,
    profile_id: EntityId,
    profile: Option<EnrollmentHead>,
    epochs: Epochs,
    expiry: Instant,
}

struct Saved {
    record_id: EntityId,
    receipt: EnrollmentReceipt,
    expiry: Instant,
}

pub(crate) struct SpeakerVoice {
    details: Arc<EventDetailService>,
    store: Arc<EnrollmentStore>,
    inputs: Arc<NativeUserInputs>,
    works: Arc<RootWorkRegistry>,
    speech: Arc<ImportSpeech>,
    decoder: Option<Arc<ImportWorkerClient>>,
    admission: Arc<VoiceAdmission>,
    write: ScopeRead,
    deployment: Mutex<Option<Deployment>>,
    plans: Mutex<BTreeMap<RunId, Review>>,
    saved: Mutex<BTreeMap<RunId, Saved>>,
    serial: Mutex<()>,
}

pub(crate) struct VoiceOwners {
    pub details: Arc<EventDetailService>,
    pub store: Arc<EnrollmentStore>,
    pub inputs: Arc<NativeUserInputs>,
    pub works: Arc<RootWorkRegistry>,
    pub speech: Arc<ImportSpeech>,
    pub decoder: Option<Arc<ImportWorkerClient>>,
    pub admission: Arc<VoiceAdmission>,
    pub write: ScopeRead,
}

impl SpeakerVoice {
    pub(crate) fn new(owners: VoiceOwners) -> Self {
        Self {
            details: owners.details,
            store: owners.store,
            inputs: owners.inputs,
            works: owners.works,
            speech: owners.speech,
            decoder: owners.decoder,
            admission: owners.admission,
            write: owners.write,
            deployment: Mutex::default(),
            plans: Mutex::default(),
            saved: Mutex::default(),
            serial: Mutex::default(),
        }
    }

    pub(crate) fn configure(&self, root: &Path, python: &Path) {
        if let Ok(mut state) = self.deployment.lock() {
            *state = Some(Deployment {
                root: root.to_owned(),
                python: python.to_owned(),
                speaker: None,
            });
        }
    }

    fn models(&self) -> Result<(Arc<LocalProvider>, Arc<LocalProvider>), UiError> {
        let vad = self.speech.vad_provider().ok_or_else(unavailable)?;
        let mut state = self.deployment.lock().map_err(|_| unavailable())?;
        let deployment = state.as_mut().ok_or_else(unavailable)?;
        if let Some(speaker) = &deployment.speaker {
            return Ok((vad, speaker.clone()));
        }
        let speaker = Arc::new(
            LocalProvider::open(config_for_install(
                &deployment.root,
                deployment.python.clone(),
                "speaker",
            ))
            .map_err(|_| unavailable())?,
        );
        deployment.speaker = Some(speaker.clone());
        Ok((vad, speaker))
    }

    fn anchor(&self, point: &SpeakerPoint) -> Result<(IdentityRecord, EntityRevision), UiError> {
        let identities = self.details.identities.as_ref().ok_or_else(stale)?;
        let identity = identities
            .current(point.cluster, &point.segment, &UseScope::LongTerm)
            .map_err(|_| stale())?;
        if !identity.manually_corrected
            || identity.decision.status != MatchStatus::UserConfirmed
            || Some(&identity.revision) != point.expected_revision.as_ref()
            || identity.segment != point.segment
        {
            return Err(stale());
        }
        let person_id = identity.decision.person.ok_or_else(stale)?.entity_id;
        let person = self.details.memory.entity(person_id).map_err(|_| stale())?;
        if person.entity.kind != EntityKind::Person || person.entity.redirected_to.is_some() {
            return Err(stale());
        }
        Ok((identity, person))
    }

    pub(crate) fn preview(
        &self,
        context: DetailContext,
        record_id: EntityId,
        version: &str,
        key: &str,
    ) -> Result<DesktopView, UiError> {
        let state = self.details.current()?;
        if !(self.write)(&UseScope::LongTerm, &state.epochs) {
            return Err(stale());
        }
        let (_, point) = self
            .details
            .speaker_point(context, record_id, version, key)?;
        let (identity, person) = self.anchor(&point)?;
        let segment = speaker_segment(&point);
        let samples = segment.sample_count().map_err(enroll_error)?;
        if !(128_000..=480_000).contains(&samples) {
            return Err(error(
                "voice_sample_length",
                "请选择 8 至 30 秒的单人语音片段。",
            ));
        }
        let source = self
            .details
            .sources
            .current(&segment.evidence.source, &UseScope::LongTerm)
            .map_err(|_| stale())?;
        if source.availability.raw != Availability::Available
            || source.revision != segment.evidence.source_revision
        {
            return Err(stale());
        }
        if source.mime_type != "audio/x-pcm-f32le" && self.decoder.is_none() {
            return Err(unavailable());
        }
        self.models()?;
        let person_id = identity.decision.person.ok_or_else(stale)?;
        let profile_id = enrollment_profile_id(person_id)?;
        let profile = self
            .store
            .enrollment_head(profile_id)
            .map_err(enroll_error)?;
        if profile
            .as_ref()
            .is_some_and(|head| head.person != person_id)
        {
            return Err(stale());
        }
        let mut plans = self.plans.lock().map_err(|_| stale())?;
        let now = Instant::now();
        plans.retain(|_, plan| plan.expiry > now && plan.epochs == state.epochs);
        if plans.len() >= 64 {
            return Err(error(
                "voice_review_busy",
                "有多段声音等待核对，请稍后重试。",
            ));
        }
        let token = RunId::new();
        plans.insert(
            token,
            Review {
                context,
                record_id,
                version: version.into(),
                key: key.into(),
                point,
                person: person_id,
                person_revision: person.revision,
                profile_id,
                profile,
                epochs: state.epochs,
                expiry: now + REVIEW_LIFETIME,
            },
        );
        Ok(DesktopView::VoiceEnrollmentPreview {
            token,
            record_id,
            person: person.entity.name,
            duration_ms: samples / 16,
        })
    }

    pub(crate) fn apply(&self, token: RunId, permitted: bool) -> Result<DesktopView, UiError> {
        if !permitted {
            return Err(error(
                "voice_consent_required",
                "请确认你获准登记，且片段中只有这位发言人。",
            ));
        }
        let _serial = self.serial.try_lock().map_err(|_| stale())?;
        let state = self.details.current()?;
        if !(self.write)(&UseScope::LongTerm, &state.epochs) {
            return Err(stale());
        }
        let now = Instant::now();
        {
            let mut saved = self.saved.lock().map_err(|_| stale())?;
            saved.retain(|_, result| result.expiry > now);
            if let Some(result) = saved.get(&token) {
                let receipt = &result.receipt;
                let profile = self
                    .store
                    .profile(receipt.profile_revision.entity_id)
                    .map_err(enroll_error)?;
                if profile.revision != receipt.profile_revision {
                    return Err(stale());
                }
                return Ok(enrolled(result.record_id, receipt));
            }
        }
        let plan = self
            .plans
            .lock()
            .map_err(|_| stale())?
            .remove(&token)
            .ok_or_else(stale)?;
        if plan.expiry <= now
            || plan.epochs != state.epochs
            || self
                .details
                .speaker_point(plan.context, plan.record_id, &plan.version, &plan.key)?
                .1
                != plan.point
            || self
                .store
                .enrollment_head(plan.profile_id)
                .map_err(enroll_error)?
                != plan.profile
        {
            return Err(stale());
        }
        let (identity, person) = self.anchor(&plan.point)?;
        if person.revision != plan.person_revision {
            return Err(stale());
        }
        let source = self
            .details
            .sources
            .current(&plan.point.segment.source, &UseScope::LongTerm)
            .map_err(|_| stale())?;
        let (vad, speaker) = self.models()?;
        let action = if plan.profile.as_ref().is_some_and(|head| !head.enabled) {
            "reenroll_voice"
        } else {
            "enroll_voice"
        };
        let consent = EnrollmentConsent {
            action: action.into(),
            person: plan.person,
            segment: plan.point.segment.clone(),
            retain_original: false,
            allow_feature_long_term: true,
            single_speaker_confirmed: true,
        };
        let dependencies = [Some(plan.point.transcript.clone()), identity.confirmation]
            .into_iter()
            .flatten()
            .collect();
        let (witness, epochs) = self.inputs.publish_linked(
            "用户授权登记这段声音",
            state.epochs.policy,
            vec![RepresentationExtension {
                namespace: "IDN.voice_consent".into(),
                schema_version: 1,
                artifact: TextArtifact::Excerpt,
                payload: serde_json::json!({}),
                dependencies,
            }],
            |_| consent_text(&consent),
        )?;
        if epochs.deletion != state.epochs.deletion {
            return Err(stale());
        }
        let command = EnrollmentCommand {
            operation_id: JobId::try_from(token.as_uuid()).map_err(|_| stale())?,
            profile_id: plan.profile_id,
            expected_profile: plan.profile.map(|head| head.revision),
            consent,
            consent_witness: witness,
            segment: speaker_segment(&plan.point),
            input_scope: UseScope::LongTerm,
        };
        let details = self.details.clone();
        let write = self.write.clone();
        let point = plan.point.clone();
        let person_revision = plan.person_revision;
        let live_epochs = epochs.clone();
        let gate: WorkGate = Arc::new(move || {
            Instant::now() < plan.expiry
                && write(&UseScope::LongTerm, &live_epochs)
                && details
                    .sources
                    .current(&point.segment.source, &UseScope::LongTerm)
                    .is_ok_and(|row| {
                        row.revision == point.segment.source_revision
                            && row.availability.raw == Availability::Available
                    })
                && details.identities.as_ref().is_some_and(|owner| {
                    owner
                        .current(point.cluster, &point.segment, &UseScope::LongTerm)
                        .is_ok_and(|head| Some(&head.revision) == point.expected_revision.as_ref())
                })
                && details
                    .memory
                    .entity(person_revision.entity_id)
                    .is_ok_and(|person| person.revision == person_revision)
        });
        let receipt = self
            .works
            .execute(UseScope::LongTerm, gate, |work| {
                let bound_work = work.clone();
                let live: WorkGate = Arc::new(move || bound_work.is_live());
                let vad = bound(
                    vad,
                    &source,
                    command.operation_id,
                    &work,
                    live.clone(),
                    epochs.clone(),
                )?;
                let port = bound(
                    speaker,
                    &source,
                    command.operation_id,
                    &work,
                    live.clone(),
                    epochs,
                )?;
                let embedder = SpeakerEmbedder::new(Arc::new(port), 192).map_err(enroll_error)?;
                self.admission
                    .execute("enroll", &command, Some(&source), live, || {
                        self.store.enroll_with_runtime(
                            &command,
                            EnrollmentRuntime {
                                embedder: &embedder,
                                vad: &vad,
                                decoder: self.decoder.as_deref(),
                                cancellation: work.cancellation(),
                            },
                        )
                    })?
                    .map_err(enroll_error)
            })
            .map_err(|_| stale())??;
        let view = enrolled(plan.record_id, &receipt);
        self.saved.lock().map_err(|_| stale())?.insert(
            token,
            Saved {
                record_id: plan.record_id,
                receipt,
                expiry: plan.expiry,
            },
        );
        Ok(view)
    }

    pub(crate) fn profile_for_person(
        &self,
        person: EntityId,
    ) -> Result<Option<RevisionRef>, UiError> {
        let state = self.details.current()?;
        let person = PersonRef { entity_id: person };
        let id = enrollment_profile_id(person)?;
        let head = self.store.enrollment_head(id).map_err(enroll_error)?;
        if self.details.current()?.epochs != state.epochs {
            return Err(stale());
        }
        Ok(head
            .filter(|head| head.enabled && head.person == person)
            .map(|head| head.revision))
    }

    pub(crate) fn profiles(&self, after: Option<EntityId>) -> Result<DesktopView, UiError> {
        let state = self.details.current()?;
        let (heads, next) = self.store.enrolled_heads(after).map_err(enroll_error)?;
        let items = heads
            .into_iter()
            .map(|head| {
                let person = self
                    .details
                    .memory
                    .entity(head.person.entity_id)
                    .ok()
                    .filter(|row| {
                        row.entity.kind == EntityKind::Person && row.entity.redirected_to.is_none()
                    })
                    .map_or_else(|| "人物已不可用".into(), |row| row.entity.name);
                DesktopVoiceProfile {
                    revision: head.revision,
                    person,
                }
            })
            .collect();
        if self.details.current()?.epochs != state.epochs {
            return Err(stale());
        }
        Ok(DesktopView::VoiceProfiles { items, next })
    }

    pub(crate) fn revoke(&self, expected: &RevisionRef) -> Result<DesktopView, UiError> {
        let _serial = self.serial.try_lock().map_err(|_| stale())?;
        let state = self.details.current()?;
        let profile = expected.entity_id;
        if !(self.write)(&UseScope::LongTerm, &state.epochs)
            || !self
                .store
                .enrollment_head(profile)
                .map_err(enroll_error)?
                .is_some_and(|head| head.enabled && &head.revision == expected)
        {
            return Err(stale());
        }
        let mut intent = VoiceControlIntent {
            operation: RunId::new(),
            expected_profile: expected.clone(),
            action: VoiceControlAction::RevokeProfileFeatures {
                profile_id: profile,
            },
            epochs: state.epochs.clone(),
        };
        let (confirmation, epochs) = self.inputs.publish(
            "用户撤销人物声纹授权",
            state.epochs.policy,
            |epochs| {
                intent.epochs = epochs.clone();
                voice_control_text(&intent)
            },
        )?;
        if epochs.deletion != state.epochs.deletion {
            return Err(stale());
        }
        let command = VoiceControlCommand {
            intent,
            confirmation,
        };
        let write = self.write.clone();
        let gate: WorkGate = Arc::new(move || write(&UseScope::LongTerm, &epochs));
        self.works
            .execute(UseScope::LongTerm, gate, |work| {
                self.admission
                    .execute(
                        "revoke",
                        &command,
                        None,
                        Arc::new(move || work.is_live()),
                        || self.store.control_voice(&command),
                    )?
                    .map_err(enroll_error)
            })
            .map_err(|_| stale())??;
        Ok(DesktopView::VoiceProfileRevoked { profile })
    }
}

fn speaker_segment(point: &SpeakerPoint) -> SpeakerSegment {
    SpeakerSegment {
        cluster: point.cluster,
        evidence: point.segment.clone(),
        recording_device: point.segment.source.device_id,
        // The identity owner remeasures the exact authorized audio with local VAD.
        quality: VoiceQuality {
            voiced_ms: 0,
            snr_db: None,
            overlap: None,
            clipped_fraction: 0.0,
        },
    }
}

fn enrollment_profile_id(person: PersonRef) -> Result<EntityId, UiError> {
    EntityId::try_from(stable_id(&("voice-profile-v1", person)).as_uuid()).map_err(|_| stale())
}

fn enrolled(record_id: EntityId, receipt: &EnrollmentReceipt) -> DesktopView {
    DesktopView::VoiceEnrolled {
        record_id,
        sample_count: receipt.sample_count,
        independent_recordings: receipt.independent_recordings,
        voiced_ms: receipt.voiced_ms,
    }
}

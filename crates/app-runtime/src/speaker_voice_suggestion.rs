//! Local comparison of reviewed single-speaker audio with current profiles.
use super::{REVIEW_LIFETIME, SpeakerVoice, bound, speaker_segment, stale, unavailable};
use crate::work_registry::{WorkGate, WorkPermit};
use base64::{Engine, engine::general_purpose::STANDARD};
use memoweave_desktop::{DesktopView, DetailContext, DetailPerson, UiError, error};
use memoweave_domain::*;
use memoweave_identity::{
    EmbeddingOutcome, IdentityCandidate, IdentityJobGate, IdentityMatch, MatchingJob,
    MatchingPolicy, QueryAdmission, SpeakerEmbedder, SpeakerSegment, VoiceQuality,
    lifecycle::CurrentMatchRequest, quality::assess_quality,
};
use memoweave_ingestion::{
    Availability, SourceRecord, import_media::decode_import_audio_segment,
    importers::ImportCommitGate,
};
use memoweave_memory::EntityKind;
use memoweave_model_gateway::{
    Capability, InferenceInput, InferenceOutput, InferenceRequest, ModelProvider,
};
use memoweave_policy::UseScope;
use std::{sync::Arc, time::Instant};
use zeroize::{Zeroize, Zeroizing};

const REVIEWED_DOMAIN: &str = "native-reviewed-single-speaker";
pub(super) const PROCESS_CAPTURE_DOMAIN: &str = "windows-process-capture-r3";
const FROZEN_HEADSET_MODEL: &str =
    "54d7c26c9be862e4eb4e001a38fcdf124d57a2a217c24624c4131ec2f960912b";

pub(super) struct ComparedVoice {
    pub segment: SpeakerSegment,
    pub decision: IdentityMatch,
    suggestion: Option<IdentityCandidate>,
}

pub(super) struct VoiceQuery<'a> {
    pub source: &'a SourceRecord,
    pub segment: SpeakerSegment,
    pub profile_ids: &'a [EntityId],
    pub epochs: &'a Epochs,
    pub audio: VoiceQueryAudio<'a>,
}

pub(super) enum VoiceQueryAudio<'a> {
    ReviewedOriginal,
    IsolatedCapture(&'a [f32]),
}

impl SpeakerVoice {
    pub(crate) fn suggest(
        &self,
        context: DetailContext,
        record_id: EntityId,
        version: &str,
        key: &str,
        single_speaker_reviewed: bool,
    ) -> Result<DesktopView, UiError> {
        if !single_speaker_reviewed {
            return Err(error(
                "voice_query_review_required",
                "请先回听，确认这段录音中只有一位发言人。",
            ));
        }
        let state = self.details.current()?;
        if state.scope != UseScope::LongTerm || !(self.write)(&state.scope, &state.epochs) {
            return Err(stale());
        }
        let (_, point) = self
            .details
            .speaker_point(context, record_id, version, key)?;
        let segment = speaker_segment(&point);
        let source = self
            .details
            .sources
            .current(&segment.evidence.source, &state.scope)
            .map_err(|_| stale())?;
        if source.revision != segment.evidence.source_revision
            || source.availability.raw != Availability::Available
        {
            return Err(stale());
        }
        let sample_count = segment.sample_count().map_err(|_| stale())?;
        let profile_ids = self.query_profiles()?;
        if profile_ids.is_empty() || !(40000..=480000).contains(&sample_count) {
            return Ok(DesktopView::VoicePersonSuggestion {
                record_id,
                candidate: None,
            });
        }

        let deadline = Instant::now() + REVIEW_LIFETIME;
        let sources = self.details.sources.clone();
        let write = self.write.clone();
        let scope = state.scope.clone();
        let epochs = state.epochs.clone();
        let recorded = source.clone();
        let gate: WorkGate = Arc::new(move || {
            Instant::now() < deadline
                && write(&scope, &epochs)
                && sources
                    .current(&recorded.source, &scope)
                    .is_ok_and(|current| {
                        current.revision == recorded.revision
                            && current.availability.raw == Availability::Available
                    })
        });
        let result = self
            .works
            .execute(state.scope.clone(), gate, |work| {
                self.compare_selected(
                    VoiceQuery {
                        source: &source,
                        segment,
                        profile_ids: &profile_ids,
                        epochs: &state.epochs,
                        audio: VoiceQueryAudio::ReviewedOriginal,
                    },
                    &work,
                )
            })
            .map_err(|_| stale())??;
        self.details
            .speaker_point(context, record_id, version, key)?;
        if self.details.current()?.epochs != state.epochs {
            return Err(stale());
        }
        let candidate = result
            .and_then(|matched| matched.suggestion)
            .and_then(|candidate| {
                let current = self
                    .store
                    .enrollment_head(candidate.profile_revision.entity_id)
                    .ok()??;
                if !current.enabled
                    || current.revision != candidate.profile_revision
                    || current.person != candidate.person
                {
                    return None;
                }
                let person = self
                    .details
                    .memory
                    .entity(candidate.person.entity_id)
                    .ok()?;
                (person.entity.kind == EntityKind::Person && person.entity.redirected_to.is_none())
                    .then_some(DetailPerson {
                        id: person.entity.id,
                        name: person.entity.name,
                        status: "voice_suggestion".into(),
                    })
            });
        Ok(DesktopView::VoicePersonSuggestion {
            record_id,
            candidate,
        })
    }

    pub(super) fn query_profiles(&self) -> Result<Vec<EntityId>, UiError> {
        let (mut profiles, next) = self.store.enrolled_heads(None).map_err(|_| unavailable())?;
        if let Some(cursor) = next {
            let (page, more) = self
                .store
                .enrolled_heads(Some(cursor))
                .map_err(|_| unavailable())?;
            if more.is_some() {
                return Err(error(
                    "voice_query_capacity",
                    "已登记人物超过本次声纹核对的上限。",
                ));
            }
            profiles.extend(page);
        }
        Ok(profiles
            .into_iter()
            .map(|head| head.revision.entity_id)
            .collect())
    }

    pub(super) fn compare_selected(
        &self,
        query: VoiceQuery<'_>,
        work: &WorkPermit,
    ) -> Result<Option<ComparedVoice>, UiError> {
        let VoiceQuery {
            source,
            mut segment,
            profile_ids,
            epochs,
            audio,
        } = query;
        let domain = match audio {
            VoiceQueryAudio::ReviewedOriginal => REVIEWED_DOMAIN,
            VoiceQueryAudio::IsolatedCapture(_) => PROCESS_CAPTURE_DOMAIN,
        };
        let (vad, speaker) = self.models()?;
        let job = JobId::new();
        let permit = work.clone();
        let live: WorkGate = Arc::new(move || permit.is_live());
        let vad = bound(vad, source, job, work, live.clone(), epochs.clone())?;
        let speaker = bound(speaker, source, job, work, live.clone(), epochs.clone())?;
        let embedder = SpeakerEmbedder::new(Arc::new(speaker), 192).map_err(|_| unavailable())?;
        if embedder.space().model_identity != FROZEN_HEADSET_MODEL {
            return Err(unavailable());
        }
        let policy = MatchingPolicy {
            version: "desktop-process-capture-camplus-v1".into(),
            space: embedder.space().clone(),
            calibrated_domain: PROCESS_CAPTURE_DOMAIN.into(),
            accept_cosine: 0.68,
            review_cosine: 0.68,
            minimum_margin: 0.16,
            query_admission: Some(QueryAdmission {
                minimum_voiced_ms: 2500,
                weak_snr_cosine_penalty: 0.06,
                weak_snr_margin_penalty: 0.04,
            }),
        };
        let command = (job, segment.evidence.clone(), profile_ids, epochs, domain);
        let read_original = matches!(audio, VoiceQueryAudio::ReviewedOriginal).then_some(source);
        self.admission
            .execute("query-voice", &command, read_original, live.clone(), || {
                let decoded;
                let pcm = match audio {
                    VoiceQueryAudio::IsolatedCapture(pcm) => pcm,
                    VoiceQueryAudio::ReviewedOriginal => {
                        let decoder = self.decoder.as_ref().ok_or_else(unavailable)?;
                        let raw = Zeroizing::new(
                            self.details
                                .sources
                                .raw_bytes(&source.source, &source.use_scope)
                                .map_err(|_| stale())?,
                        );
                        let parse_live = live.clone();
                        let parse_gate: ImportCommitGate =
                            Arc::new(move |id, _| id == job && parse_live());
                        decoded = decode_import_audio_segment(
                            decoder,
                            source,
                            &raw,
                            &segment.evidence,
                            job,
                            work.cancellation(),
                            &parse_gate,
                        )
                        .map_err(|_| {
                            error("voice_query_decode_failed", "当前原音暂无法用于声纹核对。")
                        })?;
                        decoded.as_slice()
                    }
                };
                segment.quality = measure_query(&vad, source, job, pcm)?;
                let gate: IdentityJobGate = Arc::new(move |id, _, _| id == job && live());
                let outcome = embedder
                    .extract_for_matching(
                        source,
                        &segment,
                        pcm,
                        job,
                        MatchingJob {
                            live: &gate,
                            policy: &policy,
                        },
                    )
                    .map_err(|cause| match cause {
                        memoweave_identity::IdentityError::Revoked => stale(),
                        _ => error(
                            "voice_query_feature_failed",
                            "无法从这段声音提取用于核对的特征。",
                        ),
                    })?;
                let EmbeddingOutcome::Ready(mut feature) = outcome else {
                    return Ok(None);
                };
                let decision = self.store.match_current(
                    CurrentMatchRequest {
                        segment: &segment,
                        feature: &feature,
                        profile_ids,
                        scope: &source.use_scope,
                        domain,
                        policy: &policy,
                    },
                    &|| work.is_live(),
                );
                feature.values.zeroize();
                let decision = decision.map_err(|_| {
                    error(
                        "voice_query_profiles_unavailable",
                        "当前已登记声纹暂无法核对。",
                    )
                })?;
                let suggestion = policy
                    .confident_first(&segment.quality, &decision.identity.candidates)
                    .cloned();
                Ok(Some(ComparedVoice {
                    segment,
                    decision: decision.identity,
                    suggestion,
                }))
            })?
    }
}

fn measure_query(
    vad: &dyn ModelProvider,
    source: &SourceRecord,
    job: JobId,
    pcm: &[f32],
) -> Result<VoiceQuality, UiError> {
    let bytes = Zeroizing::new(
        pcm.iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect::<Vec<_>>(),
    );
    let request = InferenceRequest {
        schema_version: 1,
        request_id: job,
        capability: Capability::Vad,
        model_identity: vad.model_identity().into(),
        input_revision: source.revision.clone(),
        source: source.source.clone(),
        epochs: vad.request_epochs(job, &source.epochs),
        use_scope: source.use_scope.clone(),
        input: InferenceInput::Audio {
            pcm_f32_base64: STANDARD.encode(bytes.as_slice()),
            sample_rate: 16000,
            channels: 1,
            offset_ms: 0,
        },
    };
    let result = vad
        .infer(&request)
        .map_err(|_| error("voice_query_activity_failed", "本机语音分段组件暂不可用。"))?;
    let InferenceOutput::Vad {
        segments,
        covered_samples,
    } = result.output
    else {
        return Err(unavailable());
    };
    if covered_samples != pcm.len() as u64 {
        return Err(unavailable());
    }
    assess_quality(pcm, &segments, true).map_err(|_| unavailable())
}

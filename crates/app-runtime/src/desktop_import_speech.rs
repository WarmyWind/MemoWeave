//! The actual import parent owns VAD/ASR stages and waits for every local worker.
use crate::work_registry::{WorkGate, WorkPermit};
use base64::{Engine, engine::general_purpose::STANDARD};
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_model_gateway::*;
use memoweave_notifications::{Action, Category, Producer, SharedCenter, State, Title};
use memoweave_speech::*;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

fn failed() -> memoweave_desktop::UiError {
    memoweave_desktop::error("speech_unavailable", "本地语音组件或资料状态暂不可用。")
}
pub(crate) struct SpeechAudio<'a> {
    pub pcm: &'a [f32],
    pub core: std::ops::Range<usize>,
    pub pre_segmented: bool,
}
pub(crate) fn effective_speech_core(audio: &SpeechAudio<'_>) -> std::ops::Range<usize> {
    if audio.pre_segmented {
        0..audio.pcm.len()
    } else {
        audio.core.clone()
    }
}
pub(crate) struct ImportSpeech {
    state: Mutex<&'static str>,
    models: Mutex<Option<Arc<SpeechModels>>>,
    notifications: Mutex<Option<SharedCenter>>,
    on_ready: Mutex<Vec<Box<dyn FnOnce() + Send>>>,
}
struct SpeechModels {
    vad: Arc<LocalProvider>,
    asr: Arc<LocalProvider>,
}
pub(crate) struct SpeechImportResult {
    pub record: SourceRecord,
    pub view: RepresentationView,
    pub processing_ms: u64,
}
impl ImportSpeech {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new("not_configured"),
            models: Mutex::new(None),
            notifications: Mutex::new(None),
            on_ready: Mutex::new(Vec::new()),
        })
    }
    pub fn register_on_ready(&self, callback: Box<dyn FnOnce() + Send>) {
        let already_ready = self.state.lock().is_ok_and(|s| *s == "ready");
        if already_ready {
            callback();
            return;
        }
        if let Ok(mut list) = self.on_ready.lock() {
            list.push(callback);
        }
    }
    pub fn observe(&self, center: SharedCenter) {
        if let Ok(mut notifications) = self.notifications.lock() {
            *notifications = Some(center);
        }
    }
    pub fn state(&self) -> Result<String, memoweave_desktop::UiError> {
        Ok(self.state.lock().map_err(|_| failed())?.to_string())
    }
    pub fn identity(&self) -> Option<String> {
        self.models
            .lock()
            .ok()?
            .as_ref()
            .map(|m| m.asr.model_identity().to_owned())
    }
    pub(crate) fn vad_provider(&self) -> Option<Arc<LocalProvider>> {
        self.models.lock().ok()?.as_ref().map(|models| models.vad.clone())
    }
    pub fn configure(
        &self,
        root: &Path,
        python: PathBuf,
    ) -> Result<(), memoweave_desktop::UiError> {
        if !root.is_absolute() || !python.is_absolute() {
            return Err(failed());
        }
        let mut state = self.state.lock().map_err(|_| failed())?;
        if *state != "not_configured" {
            return Err(failed());
        }
        *state = "checking";
        drop(state);
        self.load(root, python)
    }
    fn load(&self, root: &Path, python: PathBuf) -> Result<(), memoweave_desktop::UiError> {
        let opened = (|| {
            let vad = Arc::new(
                LocalProvider::open(config_for_install(root, python.clone(), "vad"))
                    .map_err(|_| failed())?,
            );
            let asr = Arc::new(
                LocalProvider::open(config_for_install(root, python, "asr"))
                    .map_err(|_| failed())?,
            );
            if vad.capability() != Capability::Vad || asr.capability() != Capability::Asr {
                return Err(failed());
            }
            Ok(Arc::new(SpeechModels { vad, asr }))
        })();
        match opened {
            Ok(models) => {
                *self.models.lock().map_err(|_| failed())? = Some(models);
                *self.state.lock().map_err(|_| failed())? = "ready";
                let callbacks: Vec<_> = self
                    .on_ready
                    .lock()
                    .map(|mut list| std::mem::take(&mut *list))
                    .unwrap_or_default();
                for cb in callbacks {
                    cb();
                }
                Ok(())
            }
            Err(e) => {
                *self.state.lock().map_err(|_| failed())? = "failed";
                Err(e)
            }
        }
    }
    /// Lightweight local Silero VAD check returning total detected voiced milliseconds.
    /// Quiet ambient audio short-circuits without IPC so standby overhead stays near zero.
    pub(crate) fn probe_speech_vad_ms(
        &self,
        pcm: &[f32],
        device_id: DeviceId,
        stream_id: StreamId,
        sequence: u64,
        epochs: &Epochs,
        cancel: &std::sync::atomic::AtomicBool,
        live: &dyn Fn() -> bool,
    ) -> u32 {
        if pcm.len() < 512 || !live() {
            return 0;
        }
        let peak = pcm.iter().map(|v| v.abs()).fold(0.0_f32, f32::max);
        let energy: f64 = pcm.iter().map(|x| f64::from(*x) * f64::from(*x)).sum();
        let rms = (energy / pcm.len() as f64).sqrt();
        if peak < 0.012 && rms < 0.003 {
            return 0;
        }
        let Some(vad) = self.vad_provider() else {
            return 0;
        };
        let gain = vad_gain(pcm).min(4.0);
        let raw = Zeroizing::new(
            pcm.iter()
                .flat_map(|x| (x * gain).clamp(-1.0, 1.0).to_le_bytes())
                .collect::<Vec<_>>(),
        );
        let request = InferenceRequest {
            schema_version: 1,
            request_id: JobId::new(),
            capability: Capability::Vad,
            model_identity: vad.model_identity().into(),
            input_revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            source: SourceRef {
                device_id,
                stream_id,
                sequence: sequence.max(1),
            },
            epochs: epochs.clone(),
            use_scope: memoweave_policy::UseScope::LongTerm,
            input: InferenceInput::Audio {
                pcm_f32_base64: STANDARD.encode(&raw),
                sample_rate: SAMPLE_RATE,
                channels: 1,
                offset_ms: 0,
            },
        };
        match vad.infer_checked(&request, cancel, live) {
            Ok(InferenceResult {
                output: InferenceOutput::Vad { segments, .. },
                ..
            }) => {
                let samples: u64 = segments
                    .iter()
                    .map(|s| s.end_sample.saturating_sub(s.start_sample))
                    .sum();
                ((samples * 1000) / u64::from(SAMPLE_RATE)).min(u64::from(u32::MAX)) as u32
            }
            _ => 0,
        }
    }
    pub fn start(
        self: &Arc<Self>,
        root: PathBuf,
        python: PathBuf,
    ) -> Result<(), memoweave_desktop::UiError> {
        if !root.is_absolute() || !python.is_absolute() {
            return Err(failed());
        }
        let mut state = self.state.lock().map_err(|_| failed())?;
        if *state != "not_configured" {
            return Err(failed());
        }
        *state = "checking";
        drop(state);
        let own = Arc::downgrade(self);
        if std::thread::Builder::new()
            .name("speech-component-validation".into())
            .spawn(move || {
                if let Some(owner) = own.upgrade() {
                    let _ = owner.load(&root, python);
                }
            })
            .is_err()
        {
            *self.state.lock().map_err(|_| failed())? = "failed";
            return Err(failed());
        }
        Ok(())
    }
    /// A stage permit is fixed to a current source revision and the still-live
    /// parent lease/RAM work. Its operation ID is data until this native binding.
    pub fn recognize(
        &self,
        sources: Arc<SourceStore>,
        record: SourceRecord,
        pcm: &[f32],
        parent: WorkGate,
        work: &WorkPermit,
    ) -> Result<SpeechImportResult, memoweave_desktop::UiError> {
        let epochs = record.epochs.clone();
        self.recognize_at(sources, record, pcm, parent, work, epochs)
    }
    pub fn recognize_at(
        &self,
        sources: Arc<SourceStore>,
        record: SourceRecord,
        pcm: &[f32],
        parent: WorkGate,
        work: &WorkPermit,
        processing_epochs: Epochs,
    ) -> Result<SpeechImportResult, memoweave_desktop::UiError> {
        let notice = if record.kind == SourceKind::ImportedAudio
            && record.use_scope == memoweave_policy::UseScope::LongTerm
            && parent()
            && work.is_live()
        {
            self.notifications
                .lock()
                .ok()
                .and_then(|n| n.clone())
                .and_then(|center| {
                    let digest = Sha256::digest(
                        serde_json::to_vec(&(
                            "import-transcription",
                            &record.source,
                            record.revision.entity_id,
                        ))
                        .ok()?,
                    );
                    let mut bytes: [u8; 16] = digest[..16].try_into().ok()?;
                    bytes[6] = (bytes[6] & 15) | 0x50;
                    bytes[8] = (bytes[8] & 63) | 0x80;
                    let task = RunId::try_from(uuid::Uuid::from_bytes(bytes)).ok()?;
                    Producer::begin(
                        center,
                        task,
                        Category::Transcription,
                        Title::Transcribing,
                        Some(Action::OpenImports),
                    )
                    .ok()
                })
        } else {
            None
        };
        let configured = self.models.lock().is_ok_and(|m| m.is_some());
        if let Some(notice) = &notice {
            let _ = notice.report(
                if configured {
                    State::Running
                } else {
                    State::WaitingInput
                },
                Some(if configured {
                    Action::OpenImports
                } else {
                    Action::OpenSettings
                }),
            );
        }
        let result = self.recognize_inner(
            sources,
            record,
            SpeechAudio {
                pcm,
                core: 0..pcm.len(),
                pre_segmented: false,
            },
            parent.clone(),
            work,
            processing_epochs,
        );
        if let Some(notice) = notice {
            let state = if !parent() || !work.is_live() {
                State::Cancelled
            } else {
                match &result {
                    Ok(_) if !configured => State::WaitingInput,
                    Ok(result) if result.view.gaps.is_empty() => State::Completed,
                    Ok(_) => State::PartialFailure,
                    Err(_) => State::Failed,
                }
            };
            let action = if matches!(
                state,
                State::Failed | State::PartialFailure | State::WaitingInput
            ) {
                Action::OpenSettings
            } else {
                Action::OpenImports
            };
            let _ = notice.report(state, Some(action));
        }
        result
    }
    pub(crate) fn recognize_inner(
        &self,
        sources: Arc<SourceStore>,
        record: SourceRecord,
        audio: SpeechAudio<'_>,
        parent: WorkGate,
        work: &WorkPermit,
        processing_epochs: Epochs,
    ) -> Result<SpeechImportResult, memoweave_desktop::UiError> {
        let began = Instant::now();
        let mut source = record;
        let view = sources
            .view(&source.source, &source.use_scope)
            .map_err(|_| failed())?;
        if !matches!(
            source.kind,
            SourceKind::ImportedAudio | SourceKind::Microphone | SourceKind::SystemAudio
        ) {
            return Ok(SpeechImportResult {
                record: source,
                view,
                processing_ms: 0,
            });
        }
        let Some(models) = self.models.lock().map_err(|_| failed())?.clone() else {
            return Ok(SpeechImportResult {
                record: source,
                view,
                processing_ms: 0,
            });
        };
        let layout = view.audio_layout.clone().ok_or_else(failed)?;
        if layout.sample_rate != SAMPLE_RATE
            || layout.channels != 1
            || layout.samples_per_channel != audio.pcm.len() as u64
            || audio.core.is_empty()
            || audio.core.end > audio.pcm.len()
        {
            return Err(failed());
        }
        let mut complete = true;
        let mut commits = 0usize;
        let mut windows = vec![];
        let mut failure = None;
        let effective_core = effective_speech_core(&audio);
        let core_slice = &audio.pcm[effective_core.clone()];
        const WIN_SAMPLES: usize = SAMPLE_RATE as usize * 30;
        const STEP_SAMPLES: usize = SAMPLE_RATE as usize * 28;
        const MERGE_GAP_SAMPLES: u64 = 2560;

        let mut voiced_spans: Vec<SpeechSpan> = vec![];
        let mut win_start = 0usize;
        while win_start < core_slice.len() {
            if !parent() || !work.is_live() {
                return Err(failed());
            }
            if began.elapsed() > Duration::from_secs(180) {
                complete = false;
                break;
            }
            let win_end = (win_start + WIN_SAMPLES).min(core_slice.len());
            let chunk = &core_slice[win_start..win_end];
            if chunk.len() < 160 {
                break;
            }
            let offset = (effective_core.start + win_start) as u64;
            let job = JobId::new();
            let gate = stage_gate(sources.clone(), &source, parent.clone(), work.clone());
            let provider = bound(
                models.vad.clone(),
                &source,
                job,
                work,
                gate.clone(),
                processing_epochs.clone(),
            )?;
            let gain = vad_gain(chunk);
            let raw = Zeroizing::new(
                chunk
                    .iter()
                    .flat_map(|x| (x * gain).clamp(-1.0, 1.0).to_le_bytes())
                    .collect::<Vec<_>>(),
            );
            let request = InferenceRequest {
                schema_version: 1,
                request_id: job,
                capability: Capability::Vad,
                model_identity: provider.model_identity().into(),
                input_revision: source.revision.clone(),
                source: source.source.clone(),
                epochs: processing_epochs.clone(),
                use_scope: source.use_scope.clone(),
                input: InferenceInput::Audio {
                    pcm_f32_base64: STANDARD.encode(&raw),
                    sample_rate: SAMPLE_RATE,
                    channels: 1,
                    offset_ms: 0,
                },
            };
            let result = match provider.infer(&request) {
                Ok(r) => r,
                Err(_) => {
                    failure = Some("vad_request_unavailable");
                    complete = false;
                    break;
                }
            };
            let InferenceOutput::Vad {
                segments,
                covered_samples,
            } = result.output
            else {
                return Err(failed());
            };
            if covered_samples != chunk.len() as u64 {
                return Err(failed());
            }
            windows.push(serde_json::json!({"start_sample":offset,"covered_samples":covered_samples,"vad_gain":gain,"detected_spans":segments.len()}));
            let mut previous = 0;
            for span in &segments {
                if span.start_sample < previous
                    || span.start_sample >= span.end_sample
                    || span.end_sample > covered_samples
                {
                    return Err(failed());
                }
                previous = span.start_sample;
                let abs_start = offset + span.start_sample;
                let abs_end = offset + span.end_sample;
                if let Some(last) = voiced_spans.last_mut()
                    && abs_start <= last.end_sample + MERGE_GAP_SAMPLES
                {
                    last.end_sample = last.end_sample.max(abs_end);
                } else {
                    voiced_spans.push(SpeechSpan {
                        start_sample: abs_start,
                        end_sample: abs_end,
                    });
                }
            }
            if win_end == core_slice.len() {
                break;
            }
            win_start += STEP_SAMPLES;
        }
        let core_min = effective_core.start as u64;
        let core_max = effective_core.end as u64;
        let fallback_full_core =
            complete && should_fallback_full_core(audio.pre_segmented, core_slice, &voiced_spans);
        let effective_spans = if fallback_full_core {
            vec![SpeechSpan {
                start_sample: core_min,
                end_sample: core_max,
            }]
        } else {
            voiced_spans
        };
        let sentences = plan_speech_sentences(&effective_spans, core_min, core_max);
        let sentence_count = sentences.len();
        let had_sentences = sentence_count > 0;
        for (core_start, core_end, forced_split) in sentences {
            if !parent() || !work.is_live() {
                return Err(failed());
            }
            if began.elapsed() > Duration::from_secs(180) || commits >= 4096 {
                complete = false;
                break;
            }
            let operation = JobId::new();
            let stage = stage_gate(sources.clone(), &source, parent.clone(), work.clone());
            let port = bound(
                models.asr.clone(),
                &source,
                operation,
                work,
                stage.clone(),
                processing_epochs.clone(),
            )?;
            let expected = source.clone();
            let store = TranscriptStore::new(
                sources.clone(),
                Arc::new(move |id, r| id == operation && same_input(r, &expected) && stage()),
            );
            let recognizer = SpeechRecognizer::new(
                Arc::new(port),
                AsrCapabilities::sense_voice(models.asr.model_identity().into()),
            )
            .map_err(|_| failed())?;
            let edit = TranscriptEdit {
                operation_id: operation,
                expected_source_revision: source.revision.clone(),
                utterance_id: None,
                segment: AudioSegment {
                    core_start,
                    core_end,
                    input_start: core_start,
                    input_end: core_end,
                    forced_split,
                    quality: SegmentQuality::Normal,
                },
                audio_layout: layout.clone(),
                channel: 0,
                text: String::new(),
                input_fingerprint: None,
            };
            let pcm_slice = &audio.pcm[core_start as usize..core_end as usize];
            match recognizer.transcribe_pcm(
                &store,
                &source,
                edit,
                pcm_slice,
                &RecognitionOptions::default(),
            ) {
                Ok(commit) => {
                    source = commit.source;
                    commits += 1;
                }
                Err(SpeechError::Invalid)
                    if fallback_full_core
                        || (sentence_count > 1
                            && core_end - core_start < u64::from(SAMPLE_RATE) * 2) =>
                {
                    continue;
                }
                Err(e) => {
                    failure = Some(match e {
                        SpeechError::Invalid => "recognition_result_invalid_or_empty",
                        SpeechError::Conflict => "recognition_revision_conflict",
                        SpeechError::Pending => "recognition_request_unavailable",
                        SpeechError::Source(_) => "transcript_commit_unavailable",
                        SpeechError::Unsupported => "recognition_options_unsupported",
                    });
                    complete = false;
                    break;
                }
            }
        }
        if had_sentences && commits == 0 && complete && !fallback_full_core {
            complete = false;
            failure = Some("recognition_result_invalid_or_empty");
        }
        if !parent() || !work.is_live() {
            return Err(failed());
        }
        let mut view = sources
            .view(&source.source, &source.use_scope)
            .map_err(|_| failed())?;
        if complete {
            view.gaps.retain(|g| {
                !(g.unit.is_none()
                    && g.audio_range.is_none()
                    && g.reason == UnavailableReason::Pending)
            });
        }
        if let Some(import) = view.extensions.iter_mut().find(|e| {
            matches!(
                e.namespace.as_str(),
                "ING.import" | "WAC.capture" | "SYN.capture"
            )
        }) {
            import.payload["metadata"]["speech"] = serde_json::json!({"status":if complete{"complete"}else{"partial"},"failure":failure,"fallback_full_core":fallback_full_core,"processing_epochs":processing_epochs,"vad_model":models.vad.model_identity(),"asr_model":models.asr.model_identity(),"vad_preprocessing":"peak-0.9-gain-capped-8-v1","windows":windows,"recognition_stage":"provisional","utterances":commits,"processing_ms":began.elapsed().as_millis()});
            if complete
                && let Some(meta) = import.payload.get_mut("metadata").and_then(|v| v.as_object_mut())
            {
                meta.remove("gap_reasons");
            }
        }
        let final_gate = stage_gate(sources.clone(), &source, parent, work.clone());
        source = sources
            .publish_representation_checked(
                &source.source,
                &source.revision,
                view.clone(),
                !view.gaps.is_empty(),
                |_| final_gate(),
            )
            .map_err(|_| failed())?;
        view.revision = source.revision.clone();
        Ok(SpeechImportResult {
            record: source,
            view,
            processing_ms: began.elapsed().as_millis().min(u64::MAX as u128) as u64,
        })
    }
}
fn vad_gain(chunk: &[f32]) -> f32 {
    let peak = chunk.iter().map(|v| v.abs()).fold(0.0_f32, f32::max);
    if peak <= 1.0 / 32768.0 {
        1.0
    } else {
        (0.9 / peak).min(8.0)
    }
}
fn same_input(r: &SourceRecord, expected: &SourceRecord) -> bool {
    r.source == expected.source
        && r.revision.entity_id == expected.revision.entity_id
        && (r.revision == expected.revision || r.revision.number == expected.revision.number + 1)
        && r.content_sha256 == expected.content_sha256
        && r.content_bytes == expected.content_bytes
        && r.resource == expected.resource
        && r.use_scope == expected.use_scope
        && r.epochs == expected.epochs
        && r.time == expected.time
        && r.kind == expected.kind
        && r.purpose == expected.purpose
}
fn stage_gate(
    sources: Arc<SourceStore>,
    source: &SourceRecord,
    parent: WorkGate,
    work: WorkPermit,
) -> WorkGate {
    let expected = source.clone();
    Arc::new(move || {
        parent()
            && work.is_live()
            && sources
                .current(&expected.source, &expected.use_scope)
                .is_ok_and(|s| {
                    s.revision == expected.revision
                        && same_input(&s, &expected)
                        && s.availability.raw == Availability::Available
                })
    })
}
pub(crate) fn bound(
    local: Arc<LocalProvider>,
    source: &SourceRecord,
    job: JobId,
    work: &WorkPermit,
    gate: WorkGate,
    processing_epochs: Epochs,
) -> Result<JobBoundLocalProvider, memoweave_desktop::UiError> {
    let permit = ModelJobPermit {
        job,
        epochs: processing_epochs,
        use_scope: source.use_scope.clone(),
        inputs: vec![BoundModelInput {
            source: source.source.clone(),
            revision: source.revision.clone(),
        }],
    };
    let serialized = serde_json::to_vec(&permit).map_err(|_| failed())?;
    JobBoundLocalProvider::new(
        local,
        permit,
        work.cancellation_signal(),
        Arc::new(move |p| serde_json::to_vec(p).is_ok_and(|s| s == serialized) && gate()),
    )
    .map_err(|_| failed())
}

fn has_missed_speech(core_slice: &[f32], voiced_spans: &[SpeechSpan]) -> bool {
    if !voiced_spans.is_empty() || core_slice.len() < SAMPLE_RATE as usize {
        return false;
    }
    let energy = core_slice
        .iter()
        .map(|x| f64::from(*x) * f64::from(*x))
        .sum::<f64>();
    let rms = (energy / core_slice.len() as f64).sqrt();
    rms > 0.005
}

fn should_fallback_full_core(
    pre_segmented: bool,
    core_slice: &[f32],
    voiced_spans: &[SpeechSpan],
) -> bool {
    if pre_segmented {
        if core_slice.len() < 160 {
            return false;
        }
        let energy = core_slice
            .iter()
            .map(|x| f64::from(*x) * f64::from(*x))
            .sum::<f64>();
        let rms = (energy / core_slice.len() as f64).sqrt();
        if rms <= 0.002 {
            return false;
        }
        let core_len = core_slice.len() as u64;
        let vad_covered: u64 = voiced_spans
            .iter()
            .map(|span| span.end_sample.saturating_sub(span.start_sample))
            .sum();
        voiced_spans.is_empty() || vad_covered.saturating_mul(10) < core_len.saturating_mul(6)
    } else {
        has_missed_speech(core_slice, voiced_spans)
    }
}

fn plan_speech_sentences(
    voiced_spans: &[SpeechSpan],
    core_min: u64,
    core_max: u64,
) -> Vec<(u64, u64, bool)> {
    const SENTENCE_GAP_SAMPLES: u64 = 16_000;
    const MAX_SENTENCE_CORE: u64 = 288_000;
    const MAX_SEGMENT_CORE: u64 = 448_000;
    const CONTEXT_PAD: u64 = 2560;
    const MAX_ASR_INPUT: u64 = 480_000;

    let mut grouped: Vec<(u64, u64, bool)> = vec![];
    for span in voiced_spans {
        if span.end_sample.saturating_sub(span.start_sample) < 160 {
            continue;
        }
        if let Some(last) = grouped.last_mut()
            && !last.2
            && span.start_sample <= last.1 + SENTENCE_GAP_SAMPLES
            && span.end_sample - last.0 <= MAX_SENTENCE_CORE
        {
            last.1 = last.1.max(span.end_sample);
            continue;
        }
        let mut cur = span.start_sample;
        while cur < span.end_sample {
            let end = (cur + MAX_SEGMENT_CORE).min(span.end_sample);
            if end - cur >= 160 {
                grouped.push((cur, end, end < span.end_sample));
            }
            cur = end;
        }
    }
    let mut result = vec![];
    let mut min_next_start = core_min;
    for (raw_start, raw_end, forced_split) in grouped {
        let core_start = raw_start.saturating_sub(CONTEXT_PAD / 2).max(min_next_start);
        let max_pad_end = if forced_split { raw_end } else { raw_end + CONTEXT_PAD / 2 };
        let mut core_end = max_pad_end.min(core_max);
        if core_end.saturating_sub(core_start) > MAX_ASR_INPUT {
            core_end = core_start + MAX_ASR_INPUT;
        }
        if core_end.saturating_sub(core_start) < 160 {
            continue;
        }
        min_next_start = core_end;
        result.push((core_start, core_end, forced_split));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_short_pauses_and_splits_overlong_spans_without_overlap() {
        let spans = vec![
            SpeechSpan { start_sample: 4000, end_sample: 80_000 },
            SpeechSpan { start_sample: 84_000, end_sample: 160_000 },
            SpeechSpan { start_sample: 200_000, end_sample: 700_000 },
        ];
        let planned = plan_speech_sentences(&spans, 0, 720_000);
        assert_eq!(planned.len(), 3);
        assert_eq!(planned[0], (2720, 161_280, false));
        assert_eq!(planned[1].2, true);
        assert!(planned[1].1 <= planned[2].0);
        assert_eq!(planned[2].0, planned[1].1);
    }

    #[test]
    fn brief_trailing_audio_is_not_flagged_as_missed_speech() {
        let brief = vec![0.02_f32; 8800];
        assert!(!has_missed_speech(&brief, &[]));
        let loud_long = vec![0.05_f32; 20_000];
        assert!(has_missed_speech(&loud_long, &[]));
    }

    #[test]
    fn pre_segmented_phone_audio_falls_back_when_desktop_vad_misses_or_undercovers_speech() {
        let speech = vec![0.04_f32; 136_000];
        let silence = vec![0.0_f32; 136_000];
        assert!(should_fallback_full_core(true, &speech, &[]));
        assert!(should_fallback_full_core(
            true,
            &speech,
            &[SpeechSpan {
                start_sample: 35_000,
                end_sample: 55_000,
            }]
        ));
        assert!(!should_fallback_full_core(
            true,
            &speech,
            &[SpeechSpan {
                start_sample: 5_000,
                end_sample: 120_000,
            }]
        ));
        assert!(!should_fallback_full_core(true, &silence, &[]));
        assert!(should_fallback_full_core(false, &speech, &[]));
        assert!(!should_fallback_full_core(false, &silence, &[]));
    }

    #[test]
    fn pre_segmented_effective_core_retains_preroll_and_tail_pad() {
        let mut pcm = vec![0.0_f32; 135_168];
        // Place opening syllable ("请") inside 0..12_800 pre-roll (800 ms at 16 kHz).
        for sample in &mut pcm[8_000..11_200] {
            *sample = 0.08;
        }
        let mobile = SpeechAudio {
            pcm: &pcm,
            core: 12_800..131_072,
            pre_segmented: true,
        };
        let range = effective_speech_core(&mobile);
        assert_eq!(range, 0..135_168);
        assert!(pcm[range.clone()][8_000..11_200].iter().all(|s| *s > 0.05));
        let spans = vec![SpeechSpan {
            start_sample: 8_000,
            end_sample: 130_000,
        }];
        let planned = plan_speech_sentences(&spans, range.start as u64, range.end as u64);
        assert_eq!(planned.len(), 1);
        assert!(planned[0].0 <= 8_000);
        assert!(planned[0].1 >= 131_072);

        let local = SpeechAudio {
            pcm: &pcm,
            core: 12_800..131_072,
            pre_segmented: false,
        };
        assert_eq!(effective_speech_core(&local), 12_800..131_072);
    }
}

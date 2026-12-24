//! Bounded native processing of durable phone audio. Keyed by committed SYN sources.
use super::{PhoneControlState, TransferStore};
use crate::{
    desktop_import_index::ImportIndexPort,
    desktop_import_speech::{ImportSpeech, SpeechAudio},
    desktop_observations::NativeObservations,
    desktop_root::text_retention_key,
    work_registry::{RootWorkRegistry, WorkGate, WorkPermit},
};
use memoweave_desktop::{AudioKnowledgeActivity, UiError, error};
use memoweave_domain::{Epochs, JobId, RunId};
use memoweave_ingestion::{
    importers::{ImportCommitGate, ImportFormat, ImportWorkerClient},
    *,
};
use memoweave_policy::UseScope;
use memoweave_sync::{AudioQuality, SourceManifest};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub(crate) struct PhoneAudioServices {
    pub decoder: Arc<ImportWorkerClient>,
    pub speech: Arc<ImportSpeech>,
    pub index: ImportIndexPort,
    pub observations: Arc<NativeObservations>,
    pub works: Arc<RootWorkRegistry>,
    pub speaker_voice: Option<Arc<crate::speaker_voice::SpeakerVoice>>,
    pub perception: Option<Arc<crate::perception_policy::PerceptionStore>>,
    pub coalescer: Option<Arc<crate::perception_coalescer::PerceptionCoalescer>>,
    pub activity: Option<Arc<crate::desktop_audio_processing::AudioActivityTracker>>,
}

pub(super) struct PhoneAudioWorker {
    stopped: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

struct Processor {
    state: Arc<PhoneControlState>,
    sources: Arc<SourceStore>,
    transfers: Arc<TransferStore>,
    services: PhoneAudioServices,
    stopped: Arc<AtomicBool>,
}

fn pending() -> UiError {
    error(
        "phone_audio_pending",
        "手机原音已安全落盘，当前为待整理状态，将在本机组件就绪且空闲时自动完成转写与整理。",
    )
}

impl PhoneAudioWorker {
    pub(super) fn start(
        state: Arc<PhoneControlState>,
        sources: Arc<SourceStore>,
        transfers: Arc<TransferStore>,
        services: PhoneAudioServices,
    ) -> Result<Self, UiError> {
        let stopped = Arc::new(AtomicBool::new(false));
        let processor = Arc::new(Processor {
            state,
            sources,
            transfers,
            services,
            stopped: stopped.clone(),
        });
        let thread = thread::Builder::new()
            .name("phone-audio-processing".into())
            .spawn(move || processor.run())
            .map_err(|_| pending())?;
        Ok(Self {
            stopped,
            thread: Some(thread),
        })
    }

    pub(super) fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(worker) = &self.thread {
            worker.thread().unpark();
        }
    }
}

impl Drop for PhoneAudioWorker {
    fn drop(&mut self) {
        self.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Processor {
    fn run(self: &Arc<Self>) {
        let mut cursor = None;
        let mut retry_after = BTreeMap::<String, Instant>::new();
        while !self.stopped.load(Ordering::Acquire) {
            if !self.state.admission.processing_allowed()
                || self.services.speech.identity().is_none()
            {
                thread::park_timeout(Duration::from_millis(500));
                continue;
            }
            let page = self
                .transfers
                .unprocessed_page(cursor.as_deref(), 16)
                .unwrap_or_default();
            cursor = page.last().map(|entry| entry.source.idempotency_key());
            if page.is_empty() {
                retry_after.retain(|_, until| *until > Instant::now());
                thread::park_timeout(Duration::from_millis(500));
                continue;
            }
            for manifest in page {
                if self.stopped.load(Ordering::Acquire)
                    || !self.state.admission.processing_allowed()
                {
                    break;
                }
                let key = manifest.source.idempotency_key();
                if retry_after.get(&key).is_some_and(|at| *at > Instant::now())
                    || !self.state.permits_manifest(&manifest)
                {
                    continue;
                }
                if let Err(failure) = self.process(manifest) {
                    if std::env::var("MEMOWEAVE_PHONE_AUDIO_TRACE").as_deref() == Ok("1") {
                        eprintln!("SYN_PHONE_PROCESS waiting={}", failure.code);
                    }
                    if retry_after.len() >= 4096 {
                        retry_after.retain(|_, until| *until > Instant::now());
                    }
                    if retry_after.len() < 4096 {
                        retry_after.insert(key, Instant::now() + Duration::from_secs(30));
                    }
                }
            }
            // Give the foreground a scheduling opportunity even across a large recovery catalog.
            thread::park_timeout(Duration::from_millis(60));
        }
    }

    fn process(self: &Arc<Self>, manifest: SourceManifest) -> Result<(), UiError> {
        let profile = &self.state.profile;
        let stamp = profile.policy().cache_stamp().map_err(|_| pending())?;
        let epochs = stamp.epochs.clone();
        let source = manifest.source.clone();
        let retention = text_retention_key(&source);
        let input = manifest.clone();
        let owner = self.clone();
        let gate: WorkGate = Arc::new(move || {
            !owner.stopped.load(Ordering::Acquire)
                && owner.state.profile.policy().cache_is_current(&stamp)
                && owner.state.profile.retention().allows(&retention)
                && owner.state.permits_manifest(&input)
        });
        self.services
            .works
            .execute(UseScope::LongTerm, gate, |work| {
                let record = self
                    .sources
                    .current(&source, &UseScope::LongTerm)
                    .map_err(|_| pending())?;
                let live: WorkGate = Arc::new({
                    let ticket = work.clone();
                    move || ticket.is_live()
                });
                if record.processing != ProcessingState::Understood {
                    if record.content_sha256 != manifest.content_sha256
                        || record.kind != memoweave_domain::SourceKind::Microphone
                    {
                        return Err(pending());
                    }
                    self.state
                        .admission
                        .with_record(&record, live.clone(), || {
                            self.process_text(
                                &manifest,
                                record.clone(),
                                &work,
                                live.clone(),
                                &epochs,
                            )
                        })?;
                }
                if !live() {
                    return Err(pending());
                }
                let proof = self
                    .sources
                    .processing_receipt(&source, &UseScope::LongTerm)
                    .map_err(|_| pending())?;
                self.transfers
                    .record_processed(&proof)
                    .map_err(|_| pending())?;
                Ok(())
            })
            .map_err(|_| pending())?
    }

    fn process_text(
        &self,
        manifest: &SourceManifest,
        mut record: SourceRecord,
        work: &WorkPermit,
        live: WorkGate,
        epochs: &Epochs,
    ) -> Result<(), UiError> {
        let label = if record.display_name.trim().is_empty() {
            "手机麦克风".to_owned()
        } else {
            record.display_name.trim().to_owned()
        };
        let anchor_ms = record.time.captured_at.utc.timestamp_millis();
        let activity_id = format!("phone-act-{}", RunId::new());
        let complete = |view: &RepresentationView| {
            view.gaps.is_empty()
                && view.extensions.iter().any(|ext| {
                    ext.namespace == "SYN.capture"
                        && ext.payload["metadata"]["speech"]["status"] == "complete"
                })
        };
        struct PhoneActivityFailureGuard<'a> {
            tracker: Option<&'a Arc<crate::desktop_audio_processing::AudioActivityTracker>>,
            id: String,
            anchor_ms: i64,
            duration_ms: u64,
            source_label: String,
            armed: bool,
        }
        impl Drop for PhoneActivityFailureGuard<'_> {
            fn drop(&mut self) {
                if self.armed
                    && let Some(tracker) = self.tracker
                {
                    tracker.record(AudioKnowledgeActivity {
                        id: self.id.clone(),
                        recorded_at_ms: self.anchor_ms,
                        duration_ms: self.duration_ms,
                        source_label: self.source_label.clone(),
                        stage: "failed".into(),
                        transcript_excerpt: String::new(),
                        project_id: None,
                        project_title: None,
                        timeline_entry_id: None,
                        entities_extracted: 0,
                        detail: "手机原音已安全同步落盘，当前为待整理状态：本机工作记忆与语音转写组件就绪后将在空闲时自动完成转写与知识归档，也可在「图谱 → 智能梳理」立即整理".into(),
                    });
                }
            }
        }
        let est_ms = manifest
            .audio_layout
            .as_ref()
            .map(|l| (l.core_end.saturating_sub(l.core_start) * 1000) / 16_000)
            .unwrap_or(0);
        let mut fail_guard = PhoneActivityFailureGuard {
            tracker: self.services.activity.as_ref(),
            id: activity_id.clone(),
            anchor_ms,
            duration_ms: est_ms,
            source_label: label.clone(),
            armed: false,
        };
        let mut transcribing_guard = None;
        let view = match self.sources.view(&record.source, &UseScope::LongTerm) {
            Ok(view) if complete(&view) => view,
            _ => {
                if let Some(tracker) = &self.services.activity {
                    transcribing_guard = Some(tracker.begin_transcribing());
                    fail_guard.armed = true;
                    tracker.record(AudioKnowledgeActivity {
                        id: activity_id.clone(),
                        recorded_at_ms: anchor_ms,
                        duration_ms: est_ms,
                        source_label: label.clone(),
                        stage: "persisted_transcribing".into(),
                        transcript_excerpt: String::new(),
                        project_id: None,
                        project_title: None,
                        timeline_entry_id: None,
                        entities_extracted: 0,
                        detail: "手机原音已同步落盘，正在本机转写并整理为知识…".into(),
                    });
                }
                let layout = manifest
                    .audio_layout
                    .as_ref()
                    .filter(|layout| matches!(layout.quality, AudioQuality::Normal))
                    .ok_or_else(pending)?;
                let raw = Zeroizing::new(
                    self.sources
                        .raw_bytes(&record.source, &UseScope::LongTerm)
                        .map_err(|_| pending())?,
                );
                let job = JobId::new();
                let expected = record.clone();
                let parser_live = live.clone();
                let gate: ImportCommitGate = Arc::new(move |id, source| {
                    id == job
                        && source.source == expected.source
                        && source.revision == expected.revision
                        && source.content_sha256 == expected.content_sha256
                        && parser_live()
                });
                let parsed = self
                    .services
                    .decoder
                    .parse(
                        &record,
                        &raw,
                        ImportFormat::OggOpus,
                        job,
                        work.cancellation(),
                        &gate,
                    )
                    .map_err(|_| error("phone_ogg_decode_pending", "手机原音尚待本地解码。"))?;
                let core_start = (layout.core_start - layout.input_start) as usize;
                let raw_core_end = (layout.core_end - layout.input_start) as usize;
                let expected_samples = (layout.input_end - layout.input_start) as usize;
                let decoded = parsed
                    .audio_layout
                    .as_ref()
                    .filter(|actual| {
                        actual.sample_rate == 16000
                            && actual.channels == 1
                            && actual.samples_per_channel == parsed.pcm.len() as u64
                    })
                    .ok_or_else(pending)?;
                let core_end = raw_core_end.min(parsed.pcm.len());
                if parsed.pcm.len().abs_diff(expected_samples) > 2400 || core_start >= core_end {
                    return Err(error(
                        "phone_audio_core_pending",
                        "解码后的音频尚未核对语音范围。",
                    ));
                }
                let _core = core_start..core_end;
                let initial = RepresentationView {
                    source: record.source.clone(),
                    revision: record.revision.clone(),
                    units: vec![],
                    gaps: vec![ParseGap {
                        unit: None,
                        audio_range: None,
                        reason: UnavailableReason::Pending,
                    }],
                    audio_layout: Some(decoded.clone()),
                    image_layout: None,
                    extensions: vec![RepresentationExtension {
                        namespace: "SYN.capture".into(),
                        schema_version: 1,
                        artifact: TextArtifact::Transcript,
                        payload: serde_json::json!({"layout":layout,"decoder":parsed.parser_version,"metadata":{}}),
                        dependencies: vec![],
                    }],
                };
                record = self
                    .sources
                    .publish_representation_checked(
                        &record.source,
                        &record.revision,
                        initial,
                        true,
                        |_| live(),
                    )
                    .map_err(|_| pending())?;
                // Preserve Android's pre-roll (e.g. 800 ms) and tail pad (e.g. 256 ms)
                // during VAD/ASR while retaining `layout` core_start/core_end metadata above.
                let speech_core = 0..parsed.pcm.len();
                let speech = self.services.speech.recognize_inner(
                    self.sources.clone(),
                    record,
                    SpeechAudio {
                        pcm: &parsed.pcm,
                        core: speech_core,
                        pre_segmented: true,
                    },
                    live.clone(),
                    work,
                    epochs.clone(),
                )?;
                if !complete(&speech.view) {
                    return Err(error(
                        "phone_transcript_pending",
                        "手机原音已安全落盘，当前为待整理状态：待本机语音转写组件空闲时将自动完成转写与知识归档。",
                    ));
                }
                let mut speech_record = speech.record;
                let mut speech_view = speech.view;
                let hw_cfg = crate::perception_coalescer::build_runtime_hotword_config(
                    self.services.perception.as_ref(),
                    self.services.coalescer.as_ref(),
                );
                if crate::hotword_corrector::apply_to_representation_view(
                    &mut speech_view,
                    "SYN.capture",
                    &hw_cfg,
                ) {
                    let partial = !speech_view.gaps.is_empty();
                    speech_record = self
                        .sources
                        .publish_representation_checked(
                            &speech_record.source,
                            &speech_record.revision,
                            speech_view.clone(),
                            partial,
                            |_| live(),
                        )
                        .map_err(|_| pending())?;
                    speech_view.revision = speech_record.revision.clone();
                }
                if let Some(speakers) = &self.services.speaker_voice {
                    let _ = speakers.match_captured_speaker(
                        &speech_record,
                        &speech_view,
                        &parsed.pcm,
                        epochs,
                        live.clone(),
                    );
                }
                record = speech_record;
                speech_view
            }
        };
        drop(transcribing_guard);
        let kept_texts: Vec<String> = view
            .units
            .iter()
            .map(|u| u.text.trim().to_owned())
            .filter(|t| !crate::perception_coalescer::is_asr_hallucination(t))
            .collect();
        let clip_duration_ms = view
            .audio_layout
            .as_ref()
            .map(|a| (a.samples_per_channel * 1000) / u64::from(a.sample_rate.max(1)))
            .unwrap_or(0);
        let joined = kept_texts.join(" ");
        let filtered_short_noise = kept_texts.is_empty()
            || (clip_duration_ms > 0
                && clip_duration_ms <= crate::perception_coalescer::SHORT_NOISE_CLIP_MAX_MS
                && crate::perception_coalescer::is_short_noise_transcript(&joined, clip_duration_ms));
        if filtered_short_noise {
            if let Some(tracker) = &self.services.activity {
                tracker.record(AudioKnowledgeActivity {
                    id: activity_id,
                    recorded_at_ms: anchor_ms,
                    duration_ms: clip_duration_ms,
                    source_label: label,
                    stage: "filtered_noise".into(),
                    transcript_excerpt: String::new(),
                    project_id: None,
                    project_title: None,
                    timeline_entry_id: None,
                    entities_extracted: 0,
                    detail: "手机语音已过滤短噪音/静音片段，未写入知识库".into(),
                });
            }
        } else {
            let _filing_guard = self.services.activity.as_ref().map(|t| t.begin_filing());
            self.services
                .index
                .authority
                .index(
                    &self.services.index.index,
                    &record,
                    &view,
                    epochs.clone(),
                    live.clone(),
                )
                .map_err(|_| pending())?;
            self.services
                .observations
                .observe(&record, &view, epochs.clone(), live.clone())?;
            if let Some(coalescer) = &self.services.coalescer {
                if let Some(seg) = coalescer.record_mobile_audio_segment_detailed(
                    &label,
                    &joined,
                    Some(record.source.clone()),
                    anchor_ms,
                ) {
                    let source_key = record.source.idempotency_key();
                    let attached_bms = crate::audio_bookmarks::attach_pending_mobile_bookmarks(
                        coalescer.kb(),
                        seg.entry_id,
                        &source_key,
                        anchor_ms,
                    )
                    .unwrap_or(0);
                    if attached_bms > 0
                        && let Some(tracker) = &self.services.activity
                    {
                        tracker.emit_topics(&["data"]);
                    }
                    let filing = crate::audio_project_filing::evaluate_and_file_audio(
                        coalescer.kb(),
                        coalescer.memory(),
                        &source_key,
                        Some(seg.entry_id),
                        &joined,
                        anchor_ms,
                    )
                    .ok();
                    if let Some(tracker) = &self.services.activity {
                        tracker.record(crate::desktop_audio_processing::build_filed_audio_activity(
                            activity_id,
                            anchor_ms,
                            clip_duration_ms,
                            &label,
                            &joined,
                            Some(seg.entry_id),
                            seg.entities_extracted,
                            filing.as_ref(),
                        ));
                        tracker.emit_topics(&["data", "notifications"]);
                    }
                    self.state.notify_state_changed();
                }
            } else if let Some(tracker) = &self.services.activity {
                tracker.record(crate::desktop_audio_processing::build_filed_audio_activity(
                    activity_id,
                    anchor_ms,
                    clip_duration_ms,
                    &label,
                    &joined,
                    None,
                    0,
                    None,
                ));
                tracker.emit_topics(&["data", "notifications"]);
            }
        }
        fail_guard.armed = false;
        self.sources
            .mark_understood_checked(&record.source, &record.revision, |_| live())
            .map_err(|_| pending())?;
        Ok(())
    }
}

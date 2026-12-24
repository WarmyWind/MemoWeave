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

enum PhoneDecoder {
    Live(Arc<ImportWorkerClient>),
    #[cfg(test)]
    UnavailableForTest,
}

impl PhoneDecoder {
    fn parse(
        &self,
        record: &SourceRecord,
        raw: &[u8],
        format: ImportFormat,
        job: JobId,
        cancel: &AtomicBool,
        gate: &ImportCommitGate,
    ) -> Result<memoweave_ingestion::importers::ImportResult, UiError> {
        match self {
            Self::Live(client) => client
                .parse(record, raw, format, job, cancel, gate)
                .map_err(|_| error("phone_ogg_decode_pending", "手机原音尚待本地解码。")),
            #[cfg(test)]
            Self::UnavailableForTest => Err(error("phone_ogg_decode_pending", "手机原音尚待本地解码。")),
        }
    }
}

struct ProcessorServices {
    decoder: PhoneDecoder,
    speech: Arc<ImportSpeech>,
    index: Option<ImportIndexPort>,
    observations: Option<Arc<NativeObservations>>,
    works: Arc<RootWorkRegistry>,
    speaker_voice: Option<Arc<crate::speaker_voice::SpeakerVoice>>,
    perception: Option<Arc<crate::perception_policy::PerceptionStore>>,
    coalescer: Option<Arc<crate::perception_coalescer::PerceptionCoalescer>>,
    activity: Option<Arc<crate::desktop_audio_processing::AudioActivityTracker>>,
}

impl From<PhoneAudioServices> for ProcessorServices {
    fn from(s: PhoneAudioServices) -> Self {
        Self {
            decoder: PhoneDecoder::Live(s.decoder),
            speech: s.speech,
            index: Some(s.index),
            observations: Some(s.observations),
            works: s.works,
            speaker_voice: s.speaker_voice,
            perception: s.perception,
            coalescer: s.coalescer,
            activity: s.activity,
        }
    }
}

pub(super) struct PhoneAudioWorker {
    stopped: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

struct Processor {
    state: Arc<PhoneControlState>,
    sources: Arc<SourceStore>,
    transfers: Arc<TransferStore>,
    services: ProcessorServices,
    stopped: Arc<AtomicBool>,
}

fn is_terminal_non_speech_quality(manifest: &SourceManifest) -> bool {
    manifest.audio_layout.as_ref().is_some_and(|layout| {
        matches!(
            layout.quality,
            AudioQuality::SourceUnavailable | AudioQuality::TooShort
        )
    })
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
        Self::start_with_services(state, sources, transfers, services.into())
    }

    fn start_with_services(
        state: Arc<PhoneControlState>,
        sources: Arc<SourceStore>,
        transfers: Arc<TransferStore>,
        services: ProcessorServices,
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
            if !self.state.admission.processing_allowed() {
                thread::park_timeout(Duration::from_millis(500));
                continue;
            }
            let speech_ready = self.services.speech.identity().is_some();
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
            let mut attempted_any = false;
            for manifest in page {
                if self.stopped.load(Ordering::Acquire)
                    || !self.state.admission.processing_allowed()
                {
                    break;
                }
                if !speech_ready && !is_terminal_non_speech_quality(&manifest) {
                    continue;
                }
                let key = manifest.source.idempotency_key();
                if retry_after.get(&key).is_some_and(|at| *at > Instant::now())
                    || !self.state.permits_manifest(&manifest)
                {
                    continue;
                }
                attempted_any = true;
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
            if !speech_ready && !attempted_any {
                thread::park_timeout(Duration::from_millis(500));
            } else {
                thread::park_timeout(Duration::from_millis(60));
            }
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
        if let Some(layout) = manifest.audio_layout.as_ref().filter(|layout| {
            matches!(
                layout.quality,
                AudioQuality::SourceUnavailable | AudioQuality::TooShort
            )
        }) {
            let already_complete = matches!(
                self.sources.view(&record.source, &UseScope::LongTerm),
                Ok(ref existing) if complete(existing)
            );
            let (quality_code, detail) = match layout.quality {
                AudioQuality::SourceUnavailable => (
                    "source_unavailable",
                    "手机麦克风当时被通话或系统静音，已跳过空音片段，未写入知识库",
                ),
                AudioQuality::TooShort => (
                    "too_short",
                    "手机语音片段过短，已跳过，未写入知识库",
                ),
                AudioQuality::Normal => unreachable!(),
            };
            if !already_complete {
                let sample_count = layout.input_end.saturating_sub(layout.input_start);
                let terminal_view = RepresentationView {
                    source: record.source.clone(),
                    revision: record.revision.clone(),
                    units: vec![],
                    gaps: vec![],
                    audio_layout: Some(AudioLayout {
                        sample_rate: layout.sample_rate,
                        channels: 1,
                        samples_per_channel: sample_count,
                    }),
                    image_layout: None,
                    extensions: vec![RepresentationExtension {
                        namespace: "SYN.capture".into(),
                        schema_version: 1,
                        artifact: TextArtifact::Transcript,
                        payload: serde_json::json!({
                            "layout": layout,
                            "metadata": {
                                "speech": {
                                    "status": "complete",
                                    "quality": quality_code,
                                    "gap": quality_code,
                                }
                            }
                        }),
                        dependencies: vec![],
                    }],
                };
                record = self
                    .sources
                    .publish_representation_checked(
                        &record.source,
                        &record.revision,
                        terminal_view,
                        false,
                        |_| live(),
                    )
                    .map_err(|_| pending())?;
            }
            if let Some(tracker) = &self.services.activity {
                tracker.record(AudioKnowledgeActivity {
                    id: activity_id,
                    recorded_at_ms: anchor_ms,
                    duration_ms: est_ms,
                    source_label: label,
                    stage: "filtered_noise".into(),
                    transcript_excerpt: String::new(),
                    project_id: None,
                    project_title: None,
                    timeline_entry_id: None,
                    entities_extracted: 0,
                    detail: detail.into(),
                });
            }
            self.sources
                .mark_understood_checked(&record.source, &record.revision, |_| live())
                .map_err(|_| pending())?;
            return Ok(());
        }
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
                let parsed = self.services.decoder.parse(
                    &record,
                    &raw,
                    ImportFormat::OggOpus,
                    job,
                    work.cancellation(),
                    &gate,
                )?;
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
            let index = self.services.index.as_ref().ok_or_else(pending)?;
            index
                .authority
                .index(&index.index, &record, &view, epochs.clone(), live.clone())
                .map_err(|_| pending())?;
            let observations = self.services.observations.as_ref().ok_or_else(pending)?;
            observations.observe(&record, &view, epochs.clone(), live.clone())?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        desktop_audio_processing::AudioActivityTracker,
        desktop_capture_admission::CaptureAdmission,
        desktop_global_control::DesktopGlobalControl,
        desktop_phone_sync::{ACTIVE_RECEIPT_TTL_MS, PhoneControlState},
        profile::{LocalProfile, memory_resource},
        work_registry::RootWorkRegistry,
    };
    use memoweave_domain::{
        BootId, DeviceId, GrantId, OccurrenceTime, SourceKind, SourceRef, StreamId,
        TemporalContext, TimeMark,
    };
    use memoweave_lifecycle::{DeletionCoordinator, ParticipantRegistry};
    use memoweave_policy::{Grant, Permission};
    use memoweave_sync::{
        AudioLayout as SyncAudioLayout, ChunkDigest, ControlVersion,
        cache_receipts::CacheReceiptLedger,
        control_ledger::ControlLedger,
        device_trust::DeviceTrust,
        primary_host::PrimaryHost,
        primary_session::PrimarySession,
        purge_ledger::PurgeLedger,
        transfers::{TransferError, phone_microphone},
        transport::{HostIdentity, PhoneChannel, PhoneIdentity},
    };
    use sha2::{Digest, Sha256};
    use std::{
        collections::{BTreeMap, BTreeSet},
        sync::{Mutex, atomic::AtomicU64},
    };

    #[test]
    fn desktop_phone_audio_source_unavailable_completes_terminally_in_one_pass() {
        let dir = tempfile::tempdir().unwrap();
        let profile = LocalProfile::open(&dir.path().join("profile")).unwrap();
        let storage = profile.storage();
        let phone_id = DeviceId::new();

        // Grant long-term memory + phone microphone perception grants so SYN transfer and processing are authorized.
        let snap = profile.policy().snapshot().unwrap();
        let mut grants = snap.grants;
        grants.push(Grant {
            id: GrantId::new(),
            permission: Permission::Memory,
            resources: [memory_resource()].into_iter().collect(),
            purposes: ["work_memory".into()].into_iter().collect(),
            use_scope: UseScope::LongTerm,
            external_providers: Default::default(),
            expires_at: None,
            revoked: false,
        });
        grants.push(Grant {
            id: GrantId::new(),
            permission: Permission::Perception,
            resources: [phone_microphone(phone_id)].into_iter().collect(),
            purposes: ["work_memory".into()].into_iter().collect(),
            use_scope: UseScope::LongTerm,
            external_providers: Default::default(),
            expires_at: None,
            revoked: false,
        });
        let policy_epoch = profile
            .policy()
            .replace_grants(snap.epochs.policy, grants, "test-source-unavailable")
            .unwrap()
            .policy;

        let lifecycle = Arc::new(
            DeletionCoordinator::new(
                storage.module_writer("LIF").unwrap(),
                storage.read_view(),
                Arc::new(ParticipantRegistry::default()),
                Arc::new(|_, _| true),
                Arc::new(|_| Ok(())),
            )
            .unwrap(),
        );
        let global = DesktopGlobalControl::open(profile.clone()).unwrap();
        let sources = Arc::new(SourceStore::new(
            storage.module_writer("ING").unwrap(),
            storage.read_view(),
            Arc::new(profile.blobs().unwrap()),
            Arc::new(|_, _| true),
        ));
        let admission = CaptureAdmission::new();
        let writer = storage.module_writer("SYN").unwrap();
        let reader = storage.read_view();
        let trust = Arc::new(DeviceTrust::open(writer.clone(), storage.read_view()).unwrap());
        let ledger = ControlLedger::open(writer.clone(), &reader).unwrap();
        let cache_receipts = CacheReceiptLedger::new(writer.clone(), storage.read_view());
        let purges = PurgeLedger::open(writer.clone(), &reader).unwrap();

        let state = Arc::new(PhoneControlState {
            profile: profile.clone(),
            lifecycle,
            global,
            trust: trust.clone(),
            ledger,
            cache_receipts,
            purges,
            admission,
            capture_edits: Mutex::new(()),
            leases: Mutex::new(BTreeMap::new()),
            paused_devices: Mutex::new(BTreeSet::new()),
            receipts: Mutex::new(BTreeMap::new()),
            global_stop: Mutex::new(None),
            capture_pause: Mutex::new(None),
            active_receipt_ttl_ms: AtomicU64::new(ACTIVE_RECEIPT_TTL_MS),
            state_changed: Arc::new(Mutex::new(None)),
        });
        let receive = state.clone();
        let read_receipt = state.clone();
        let ingest = state.clone();
        let transfers = Arc::new(
            TransferStore::new(
                writer.clone(),
                reader,
                sources.clone(),
                Arc::new(move |manifest| receive.permits_manifest(manifest)),
            )
            .with_receipt_gate(Arc::new(move |manifest| {
                read_receipt.permits_receipt(manifest)
            }))
            .with_verified_ingest(Arc::new(move |manifest, record, permit, commit| {
                ingest.bind_ingest(manifest, record, permit, commit)
            })),
        );

        // Pair the phone through the real auto-approve TLS host so DeviceTrust records generation 1.
        let identity =
            Arc::new(HostIdentity::load_or_create(&writer, &storage.read_view()).unwrap());
        let pair_session = Arc::new(PrimarySession {
            device_id: profile.identity().device,
            boot_id: BootId::new(),
            certificate_sha256: identity.fingerprint(),
            controls: Arc::new(|_| Err(TransferError::Denied)),
            transfers: transfers.clone(),
            work_view: None,
            timeline: None,
            mobile_companion: None,
        });
        let pair_host = PrimaryHost::start_auto_approve(
            "127.0.0.1:0".parse().unwrap(),
            identity.clone(),
            trust.clone(),
            pair_session,
            Arc::new(|| true),
            Arc::new(|_| ()),
            None,
        )
        .unwrap();
        let qr = pair_host.issue_pairing().unwrap();
        let phone = PhoneIdentity::generate(phone_id);
        let ch = PhoneChannel::connect(
            pair_host.address(),
            identity.certificate(),
            &identity.fingerprint(),
            &phone,
            Some(&qr.token),
        )
        .unwrap();
        let generation = ch.generation;
        drop(ch);
        drop(pair_host);

        state
            .grant_capture(phone_id, generation, policy_epoch, 60, false)
            .unwrap();
        let (epochs, restriction) = state.context().unwrap();
        let resolved = state.resolve(phone_id, epochs, restriction).unwrap();
        state
            .ledger
            .confirm_capture(phone_id, generation, &resolved.control, || true)
            .unwrap();

        // Stage a silenced phone clip with AudioQuality::SourceUnavailable (e.g. incoming phone call).
        let payload = b"OggS-silenced-phone-call-clip";
        let sha = format!("{:x}", Sha256::digest(payload));
        let now_mark = TimeMark {
            utc: chrono::Utc::now(),
            original_timezone: "UTC".into(),
            uncertainty_ms: 0,
        };
        let source_ref = SourceRef {
            device_id: phone_id,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let manifest = SourceManifest {
            source: source_ref.clone(),
            kind: SourceKind::Microphone,
            mime_type: "audio/ogg".into(),
            content_sha256: sha.clone(),
            total_bytes: payload.len() as u64,
            chunks: vec![ChunkDigest {
                index: 0,
                bytes: payload.len() as u32,
                sha256: sha,
            }],
            time: TemporalContext {
                occurred: OccurrenceTime::Known {
                    at: now_mark.clone(),
                },
                captured_at: now_mark.clone(),
                received_at: now_mark.clone(),
                recorded_at: now_mark.clone(),
                valid: None,
                monotonic: None,
            },
            control: ControlVersion {
                version: resolved.control.version,
                epochs: resolved.control.epochs.clone(),
            },
            use_scope: UseScope::LongTerm,
            audio_layout: Some(SyncAudioLayout {
                sample_rate: 16_000,
                input_start: 0,
                input_end: 32_000,
                core_start: 1_600,
                core_end: 30_400,
                quality: AudioQuality::SourceUnavailable,
            }),
        };
        let mhash = manifest.canonical_sha256().unwrap();
        transfers.begin(phone_id, &manifest, now_mark).unwrap();
        transfers
            .put_chunk(phone_id, &source_ref, &mhash, 0, payload)
            .unwrap();
        transfers.finalize(phone_id, &source_ref, &mhash).unwrap();

        assert_eq!(transfers.unprocessed_page(None, 16).unwrap().len(), 1);
        assert_eq!(transfers.device_counts(phone_id).unwrap(), (1, 0));

        let activity = AudioActivityTracker::new();
        let processor = Arc::new(Processor {
            state: state.clone(),
            sources: sources.clone(),
            transfers: transfers.clone(),
            services: ProcessorServices {
                decoder: PhoneDecoder::UnavailableForTest,
                speech: ImportSpeech::new(),
                index: None,
                observations: None,
                works: RootWorkRegistry::new(8).unwrap(),
                speaker_voice: None,
                perception: None,
                coalescer: None,
                activity: Some(activity.clone()),
            },
            stopped: Arc::new(AtomicBool::new(false)),
        });

        // Single pass must succeed terminally without invoking decoder/speech or retrying.
        processor
            .process(manifest)
            .expect("SourceUnavailable clip must complete terminally in 1 pass");

        let rec = sources.current(&source_ref, &UseScope::LongTerm).unwrap();
        assert_eq!(rec.processing, ProcessingState::Understood);
        let view = sources.view(&source_ref, &UseScope::LongTerm).unwrap();
        assert!(view.units.is_empty());
        assert!(view.gaps.is_empty());
        assert!(view.extensions.iter().any(|ext| {
            ext.namespace == "SYN.capture"
                && ext.payload["metadata"]["speech"]["status"] == "complete"
                && ext.payload["metadata"]["speech"]["quality"] == "source_unavailable"
        }));

        // Processed receipt committed and unprocessed queue drained so Android gets ProcessedAtMemorySeq!
        assert!(transfers.unprocessed_page(None, 16).unwrap().is_empty());
        assert_eq!(transfers.device_counts(phone_id).unwrap(), (1, 1));
        let pos = transfers.position(phone_id, &source_ref, &mhash).unwrap();
        let receipt = pos.processed.expect("processed receipt");
        assert!(
            matches!(
                receipt.receipt,
                memoweave_sync::ReceiptKind::ProcessedAtMemorySeq { memory_seq, .. } if memory_seq > 0
            ),
            "Android ReceiptLedger must receive ProcessedAtMemorySeq: {:?}",
            receipt
        );
        let (stored_wm, processed_wm) = transfers
            .watermarks(phone_id, source_ref.stream_id)
            .unwrap();
        assert_eq!(stored_wm.contiguous, 1);
        assert_eq!(processed_wm.contiguous, 1);

        let (acts, _) = activity.snapshot_with_kb_hydration(None);
        assert_eq!(acts.len(), 1);
        assert_eq!(acts[0].stage, "filtered_noise");
        assert!(
            acts.iter().all(|a| a.stage != "failed"),
            "SourceUnavailable must never emit a bogus failed audio knowledge activity"
        );
    }
}

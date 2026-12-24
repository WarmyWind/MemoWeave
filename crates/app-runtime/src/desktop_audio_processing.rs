//! Bounded native audio sink. WASAPI never waits for storage, DSP or models.
use crate::{
    audio_project_filing::AudioFilingOutcome,
    desktop_capture_admission::CaptureAdmission,
    desktop_import_index::ImportIndexPort,
    desktop_import_speech::ImportSpeech,
    kb_store::KbStore,
    profile::LocalProfile,
    work_registry::{RootWorkRegistry, WorkGate},
};
use memoweave_capture_audio_windows::{buffer::RawAudioBlock, ingest::*, resample::BlockResampler};
use memoweave_desktop::{AudioKnowledgeActivity, UiError, error};
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_job_runtime::*;
use memoweave_lifecycle::retention::*;
use memoweave_policy::{Stage, UseScope};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicU32, AtomicU64, Ordering},
    },
    time::Instant,
};
fn failed() -> UiError {
    error("audio_processing_pending", "音频片段已停止处理或仍待识别。")
}
pub(crate) const PROACTIVE_PHASE_OFF: u8 = 0;
pub(crate) const PROACTIVE_PHASE_STANDBY: u8 = 1;
pub(crate) const PROACTIVE_PHASE_RECORDING: u8 = 2;
pub(crate) const PROACTIVE_PHASE_PAUSED: u8 = 3;
pub(crate) const MAX_RECENT_AUDIO_ACTIVITIES: usize = 12;
pub(crate) const AUDIO_PENDING_ORGANIZE_DETAIL: &str = "原音已安全落盘，当前为待整理状态：本机工作记忆与语音转写组件就绪后将在空闲时自动完成转写与知识归档，也可在「图谱 → 智能梳理」立即整理";

type JsonCallback = Arc<dyn Fn(serde_json::Value) + Send + Sync>;
type TopicsCallback = Arc<dyn Fn(&'static [&'static str]) + Send + Sync>;

pub(crate) struct ProcessingStageGuard {
    tracker: Arc<AudioActivityTracker>,
    is_filing: bool,
}

impl Drop for ProcessingStageGuard {
    fn drop(&mut self) {
        if self.is_filing {
            self.tracker.filing_count.fetch_sub(1, Ordering::AcqRel);
        } else {
            self.tracker.transcribing_count.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

/// Shared real-time audio persistence & knowledge filing activity tracker.
/// Used by both desktop (`AudioSink`) and phone (`desktop_phone_audio`) pipelines.
pub(crate) struct AudioActivityTracker {
    transcribing_count: AtomicU32,
    filing_count: AtomicU32,
    hydrated_from_kb: AtomicBool,
    recent: Mutex<VecDeque<AudioKnowledgeActivity>>,
    last_activity_at_ms: AtomicI64,
    activity_callback: Mutex<Option<JsonCallback>>,
    topics_callback: Mutex<Option<TopicsCallback>>,
}

impl AudioActivityTracker {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            transcribing_count: AtomicU32::new(0),
            filing_count: AtomicU32::new(0),
            hydrated_from_kb: AtomicBool::new(false),
            recent: Mutex::new(VecDeque::with_capacity(MAX_RECENT_AUDIO_ACTIVITIES)),
            last_activity_at_ms: AtomicI64::new(0),
            activity_callback: Mutex::new(None),
            topics_callback: Mutex::new(None),
        })
    }

    pub(crate) fn set_activity_callback(&self, callback: JsonCallback) {
        if let Ok(mut slot) = self.activity_callback.lock() {
            *slot = Some(callback);
        }
    }

    pub(crate) fn set_topics_callback(&self, callback: TopicsCallback) {
        if let Ok(mut slot) = self.topics_callback.lock() {
            *slot = Some(callback);
        }
    }

    pub(crate) fn emit_topics(&self, topics: &'static [&'static str]) {
        if topics.is_empty() {
            return;
        }
        let cb = self.topics_callback.lock().ok().and_then(|s| s.clone());
        if let Some(callback) = cb {
            callback(topics);
        }
    }

    pub(crate) fn begin_transcribing(self: &Arc<Self>) -> ProcessingStageGuard {
        self.transcribing_count.fetch_add(1, Ordering::AcqRel);
        ProcessingStageGuard {
            tracker: self.clone(),
            is_filing: false,
        }
    }

    pub(crate) fn begin_filing(self: &Arc<Self>) -> ProcessingStageGuard {
        self.filing_count.fetch_add(1, Ordering::AcqRel);
        ProcessingStageGuard {
            tracker: self.clone(),
            is_filing: true,
        }
    }

    pub(crate) fn processing_stage(&self, has_recording: bool, has_listening: bool) -> &'static str {
        if self.filing_count.load(Ordering::Acquire) > 0 {
            "filing"
        } else if self.transcribing_count.load(Ordering::Acquire) > 0 {
            "transcribing"
        } else if has_recording {
            "recording"
        } else if has_listening {
            "listening"
        } else {
            "idle"
        }
    }

    pub(crate) fn record(&self, activity: AudioKnowledgeActivity) {
        let ts = if activity.recorded_at_ms > 0 {
            activity.recorded_at_ms
        } else {
            chrono::Utc::now().timestamp_millis()
        };
        self.last_activity_at_ms.fetch_max(ts, Ordering::AcqRel);
        if let Ok(mut ring) = self.recent.lock() {
            if let Some(pos) = ring.iter().position(|item| item.id == activity.id) {
                ring.remove(pos);
            }
            ring.push_front(activity.clone());
            while ring.len() > MAX_RECENT_AUDIO_ACTIVITIES {
                ring.pop_back();
            }
        }
        let cb = self.activity_callback.lock().ok().and_then(|s| s.clone());
        if let Some(callback) = cb
            && let Ok(val) = serde_json::to_value(&activity)
        {
            callback(val);
        }
    }

    /// Returns recent activities (most recent first, max 12) and last activity timestamp.
    /// After a cold restart, hydrates once from recent `audio` / `mobile` KB timeline entries.
    pub(crate) fn snapshot_with_kb_hydration(
        &self,
        kb: Option<&KbStore>,
    ) -> (Vec<AudioKnowledgeActivity>, Option<i64>) {
        let is_empty = self.recent.lock().map(|r| r.is_empty()).unwrap_or(true);
        if is_empty
            && !self.hydrated_from_kb.load(Ordering::Acquire)
            && let Some(store) = kb
            && store.is_readable()
        {
            let hydrated = hydrate_activities_from_kb(store);
            self.hydrated_from_kb.store(true, Ordering::Release);
            if !hydrated.is_empty()
                && let Ok(mut ring) = self.recent.lock()
                && ring.is_empty()
            {
                for item in hydrated {
                    self.last_activity_at_ms
                        .fetch_max(item.recorded_at_ms, Ordering::AcqRel);
                    ring.push_back(item);
                }
            }
        }
        let items: Vec<AudioKnowledgeActivity> = self
            .recent
            .lock()
            .map(|r| r.iter().cloned().collect())
            .unwrap_or_default();
        let last = self.last_activity_at_ms.load(Ordering::Acquire);
        let last_activity_at_ms = if last > 0 {
            Some(last)
        } else {
            items.first().map(|a| a.recorded_at_ms)
        };
        (items, last_activity_at_ms)
    }
}

pub(crate) fn truncate_activity_excerpt(text: &str, max_chars: usize) -> String {
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = clean.chars().count();
    if count <= max_chars {
        clean
    } else {
        format!(
            "{}…",
            clean
                .chars()
                .take(max_chars.saturating_sub(1))
                .collect::<String>()
        )
    }
}

fn extract_excerpt_from_timeline_body(body: &str, fallback_title: &str) -> String {
    let mut parts = Vec::new();
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("来源依据：") {
            continue;
        }
        let cleaned = if trimmed.starts_with('[')
            && let Some(pos) = trimmed.find(']')
            && pos <= 12
        {
            trimmed[pos + 1..].trim()
        } else {
            trimmed
        };
        if !cleaned.is_empty() {
            parts.push(cleaned);
        }
    }
    if parts.is_empty() {
        truncate_activity_excerpt(fallback_title, 120)
    } else {
        truncate_activity_excerpt(&parts.join(" "), 120)
    }
}

fn hydrate_activities_from_kb(kb: &KbStore) -> Vec<AudioKnowledgeActivity> {
    let Ok(entries) = kb.list_timeline_entries(false) else {
        return Vec::new();
    };
    let pending_entry_ids: BTreeSet<String> =
        crate::audio_project_filing::list_pending_attributions(kb)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|p| p.timeline_entry_id)
            .collect();
    let mut voice_entries: Vec<_> = entries
        .into_iter()
        .filter(|e| {
            !e.deleted
                && (e.entry_type == "voice"
                    || matches!(e.source_type.as_str(), "audio" | "mobile"))
        })
        .collect();
    voice_entries.sort_by(|a, b| {
        b.occurred_ms
            .max(b.updated_ms)
            .cmp(&a.occurred_ms.max(a.updated_ms))
    });
    voice_entries
        .into_iter()
        .take(MAX_RECENT_AUDIO_ACTIVITIES)
        .map(|entry| {
            let entry_id_str = entry.id.to_string();
            let source_label = entry.source_label.clone().unwrap_or_else(|| {
                if entry.source_type == "mobile" {
                    "手机麦克风".into()
                } else {
                    "麦克风".into()
                }
            });
            let (stage, project_id, project_title, detail) = if entry
                .tags
                .iter()
                .any(|t| t == "仅原音落盘")
            {
                (
                    "saved_audio_only".to_owned(),
                    None,
                    None,
                    AUDIO_PENDING_ORGANIZE_DETAIL.to_owned(),
                )
            } else if pending_entry_ids.contains(&entry_id_str) {
                (
                    "pending_attribution".to_owned(),
                    None,
                    None,
                    "已落盘并转写，项目归属待确认".to_owned(),
                )
            } else if let Some(pid) = entry.project_id.clone() {
                let ptitle = kb
                    .get_node(&pid)
                    .ok()
                    .flatten()
                    .map(|n| n.title)
                    .unwrap_or_else(|| pid.clone());
                (
                    "filed_project".to_owned(),
                    Some(pid),
                    Some(ptitle.clone()),
                    format!("已自动落盘、转写并归入项目「{ptitle}」"),
                )
            } else {
                (
                    "filed_timeline".to_owned(),
                    None,
                    None,
                    "已自动落盘、转写并沉淀至今日时间线".to_owned(),
                )
            };
            let transcript_excerpt = if stage == "saved_audio_only" {
                String::new()
            } else {
                extract_excerpt_from_timeline_body(&entry.body, &entry.title)
            };
            AudioKnowledgeActivity {
                id: format!("timeline:{entry_id_str}"),
                recorded_at_ms: entry.occurred_ms,
                duration_ms: 0,
                source_label,
                stage,
                transcript_excerpt,
                project_id,
                project_title,
                timeline_entry_id: Some(entry_id_str),
                entities_extracted: entry.person_ids.len() as u32,
                detail,
            }
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_filed_audio_activity(
    id: String,
    recorded_at_ms: i64,
    duration_ms: u64,
    source_label: &str,
    transcript: &str,
    timeline_entry_id: Option<EntityId>,
    entities_extracted: u32,
    filing: Option<&AudioFilingOutcome>,
) -> AudioKnowledgeActivity {
    let excerpt = truncate_activity_excerpt(transcript, 120);
    let (stage, project_id, project_title, detail) = match filing {
        Some(AudioFilingOutcome::AutoLinked {
            project_id,
            project_title,
            ..
        }) => (
            "filed_project".to_owned(),
            Some(project_id.clone()),
            Some(project_title.clone()),
            format!("已自动落盘、转写并归入项目「{project_title}」"),
        ),
        Some(AudioFilingOutcome::PendingConfirm { .. }) => (
            "pending_attribution".to_owned(),
            None,
            None,
            "已落盘并转写，项目归属待确认".to_owned(),
        ),
        Some(AudioFilingOutcome::StandaloneArchived { .. }) | None => (
            "filed_timeline".to_owned(),
            None,
            None,
            "已自动落盘、转写并沉淀至今日时间线".to_owned(),
        ),
    };
    AudioKnowledgeActivity {
        id,
        recorded_at_ms,
        duration_ms,
        source_label: source_label.to_owned(),
        stage,
        transcript_excerpt: excerpt,
        project_id,
        project_title,
        timeline_entry_id: timeline_entry_id.map(|e| e.to_string()),
        entities_extracted,
        detail,
    }
}

#[derive(Default)]
pub(crate) struct AudioProgress {
    pub stored: AtomicU64,
    pub recognized: AtomicU64,
    pub failures: AtomicU64,
    pub busy: AtomicBool,
    pub storage_blocked: AtomicBool,
    pub proactive_phase: AtomicU8,
}
pub(crate) struct AudioSink {
    pub profile: Arc<LocalProfile>,
    pub sources: Arc<SourceStore>,
    pub speech: Arc<ImportSpeech>,
    pub index: ImportIndexPort,
    pub works: Arc<RootWorkRegistry>,
    pub admission: Arc<CaptureAdmission>,
    pub observations: Arc<crate::desktop_observations::NativeObservations>,
    pub speaker_voice: Option<Arc<crate::speaker_voice::SpeakerVoice>>,
    pub match_enrolled_voice: bool,
    pub track_override: Option<crate::meeting_dual_track::AudioTrackContext>,
    pub meeting_status: Option<Arc<std::sync::Mutex<memoweave_desktop::MeetingDualTrackStatus>>>,
    pub echo_suppressor: Option<Arc<crate::meeting_echo_suppress::MeetingEchoSuppressor>>,
    pub meeting_recorder: Option<Arc<crate::system_ergonomics::MeetingSessionRecorder>>,
    pub perception: Option<Arc<crate::perception_policy::PerceptionStore>>,
    pub coalescer: Option<Arc<crate::perception_coalescer::PerceptionCoalescer>>,
    pub jobs: Arc<JobRuntime>,
    pub progress: Arc<AudioProgress>,
    pub activity: Arc<AudioActivityTracker>,
}
impl AudioSink {
    fn collect_hotwords(&self) -> Vec<String> {
        let raw = self
            .perception
            .as_ref()
            .map(|p| p.hotwords())
            .unwrap_or_default();
        let (mut out, _) = crate::hotword_corrector::parse_hotword_entries(&raw);
        if let Some(c) = &self.coalescer {
            for name in c.active_project_names() {
                if !out.iter().any(|w| w.eq_ignore_ascii_case(&name)) {
                    out.push(name);
                }
                if out.len() >= 64 {
                    break;
                }
            }
        }
        out.truncate(64);
        out
    }

    fn hotword_config(&self) -> crate::hotword_corrector::HotwordCorrectorConfig {
        crate::perception_coalescer::build_runtime_hotword_config(
            self.perception.as_ref(),
            self.coalescer.as_ref(),
        )
    }

    fn resolve_track_context(
        &self,
        route: &memoweave_capture_audio_windows::AudioRoute,
    ) -> crate::meeting_dual_track::AudioTrackContext {
        if let Some(ov) = &self.track_override {
            return ov.clone();
        }
        if matches!(route, memoweave_capture_audio_windows::AudioRoute::Microphone { .. })
            && let Some(slot) = &self.meeting_status
            && let Ok(st) = slot.lock()
            && st.active
        {
            return crate::meeting_dual_track::AudioTrackContext {
                track_role: Some("local".into()),
                meeting_app: st.meeting_app.clone(),
            };
        }
        crate::meeting_dual_track::AudioTrackContext::default()
    }

    pub fn process(
        &self,
        identity: &CaptureIdentity,
        block: &RawAudioBlock,
        label: &str,
        authority: WorkGate,
    ) -> Result<(SourceRef, u64), UiError> {
        if !authority() {
            return Err(failed());
        }
        let mut prepared = prepare(identity, block).map_err(|_| failed())?;
        prepared.record.display_name = format!("{label} · 音频片段");
        let block_duration_ms =
            (block.frames() * 1000) / u64::from(block.format.sample_rate.max(1));
        let stamp = self.profile.policy().cache_stamp().map_err(|_| failed())?;
        let profile = self.profile.clone();
        let current = stamp.clone();
        let allowed = authority.clone();
        let base: WorkGate = Arc::new(move || {
            allowed()
                && profile.policy().cache_is_current(&current)
                && profile.memory_allowed(Stage::Persist)
                && profile.memory_allowed(Stage::QueryDisplay)
        });
        self.works.execute(UseScope::LongTerm,base.clone(),|work|{
   let admitted=work.clone();let admission_gate:WorkGate=Arc::new(move||admitted.is_live());
   self.admission.with_record(&prepared.record,admission_gate,||{
    let capacity = self.profile.reserve_capture_storage(prepared.wav.len() as u64)?;
    if !base() || !work.is_live() { return Err(failed()); }
    let source=&prepared.record.source;let anchor=prepared.record.time.captured_at.utc.timestamp_millis();
    self.profile.retention().register_batch(vec![RetentionRegistration{key:crate::desktop_root::text_retention_key(source),owner:"ING".into(),class:RetentionClass::WorkText,anchor_ms:anchor,explicit_until_ms:None,sources:vec![source.clone()],derived_keys:vec![]},RetentionRegistration{key:crate::desktop_root::binary_retention_key(source),owner:"ING".into(),class:RetentionClass::OriginalAudio,anchor_ms:anchor,explicit_until_ms:None,sources:vec![source.clone()],derived_keys:vec![]}],stamp.epochs.clone()).map_err(|_|failed())?;
    let original=self.sources.accept(prepared.record.clone(),&prepared.wav).map_err(|_|failed())?;
    drop(capacity);
    self.progress.stored.fetch_add(1,Ordering::Relaxed);
    let activity_id = format!("aud-act-{}", RunId::new());
    let Some(speech_model) = self.speech.identity() else {
        let entry_id = self.coalescer.as_ref().and_then(|c| {
            c.record_audio_only_segment(
                label,
                Some(original.source.clone()),
                anchor,
                block_duration_ms,
            )
        });
        self.activity.record(AudioKnowledgeActivity {
            id: activity_id,
            recorded_at_ms: anchor,
            duration_ms: block_duration_ms,
            source_label: label.to_owned(),
            stage: "saved_audio_only".into(),
            transcript_excerpt: String::new(),
            project_id: None,
            project_title: None,
            timeline_entry_id: entry_id.map(|id| id.to_string()),
            entities_extracted: 0,
            detail: AUDIO_PENDING_ORGANIZE_DETAIL.into(),
        });
        self.activity.emit_topics(&["data"]);
        return Ok((original.source, 0));
    };
    let transcribing_guard = self.activity.begin_transcribing();
    self.activity.record(AudioKnowledgeActivity {
        id: activity_id.clone(),
        recorded_at_ms: anchor,
        duration_ms: block_duration_ms,
        source_label: label.to_owned(),
        stage: "persisted_transcribing".into(),
        transcript_excerpt: String::new(),
        project_id: None,
        project_title: None,
        timeline_entry_id: None,
        entities_extracted: 0,
        detail: "原音已自动落盘，正在本机转写并整理为知识…".into(),
    });
    let outcome = (|| -> Result<(SourceRef, u64), UiError> {
    let spec=JobSpec{schema_version:1,kind:"wac.audio.process".into(),source:original.source.clone(),input_revision:original.revision.clone(),epochs:stamp.epochs.clone(),model_identity:speech_model,scope_fingerprint:format!("{:x}",Sha256::digest(serde_json::json!(["native-audio",identity.stream_id,block.sequence,identity.scope,stamp.epochs]).to_string().as_bytes())),input_hash:original.content_sha256.clone(),max_retries:0,retry_mode:RetryMode::Never};
    let start=Instant::now();let utc=chrono::Utc::now().timestamp_millis();let clock:Arc<dyn Fn()->i64+Send+Sync>=Arc::new(move||utc.saturating_add(start.elapsed().as_millis().min(i64::MAX as u128) as i64));
    let id=self.jobs.enqueue(spec.clone(),Priority::Background,clock()).map_err(|_|failed())?;
    let exact=serde_json::to_value(&spec).map_err(|_|failed())?;let lease=self.jobs.claim_job(id,clock(),|s|base()&&serde_json::to_value(s).is_ok_and(|v|v==exact)).map_err(|_|failed())?.ok_or_else(failed)?;
    if lease.job_id!=id{let _=self.jobs.cancel(lease.job_id);return Err(failed())}
    struct Release<'a>(&'a JobRuntime,Lease,bool);impl Drop for Release<'_>{fn drop(&mut self){if !self.2{let _=self.0.cancel(self.1.job_id);let _=self.0.acknowledge_cancel(&self.1);}}}
    let mut release=Release(&self.jobs,lease.clone(),false);
    let jobs=self.jobs.clone();let proof=lease.clone();let now=clock.clone();let parent=base.clone();let owned=work.clone();
    let live:WorkGate=Arc::new(move||owned.is_live()&&parent()&&jobs.permits(&proof,now(),|s|s.kind=="wac.audio.process"&&s.epochs==proof.spec.epochs&&s.input_hash==proof.spec.input_hash).unwrap_or(false));
    let model=BlockResampler::new(block.format.sample_rate).map_err(|_|failed())?.process(block).map_err(|_|failed())?;
    let track_ctx = self.resolve_track_context(&identity.route);
    let mut capture_meta = serde_json::json!({"hotword_hints":self.collect_hotwords()});
    if let Some(role) = &track_ctx.track_role {
        capture_meta["track_role"] = serde_json::Value::String(role.clone());
    }
    if let Some(app) = &track_ctx.meeting_app {
        capture_meta["meeting_app"] = serde_json::Value::String(app.clone());
    }
    let view=RepresentationView{source:original.source.clone(),revision:original.revision.clone(),units:vec![],gaps:vec![ParseGap{unit:None,audio_range:None,reason:UnavailableReason::Pending}],audio_layout:Some(AudioLayout{samples_per_channel:model.mono.len() as u64,sample_rate:16000,channels:1}),image_layout:None,extensions:vec![RepresentationExtension{namespace:"WAC.capture".into(),schema_version:1,artifact:TextArtifact::Transcript,payload:serde_json::json!({"capture":prepared.metadata,"metadata":capture_meta}),dependencies:vec![]}]};
    let current=self.sources.publish_representation_checked(&original.source,&original.revision,view,true,|_|live()).map_err(|_|failed())?;
    let mut result=self.speech.recognize_at(self.sources.clone(),current,&model.mono,live.clone(),&work,stamp.epochs.clone())?;
    let hw_cfg = self.hotword_config();
    if crate::hotword_corrector::apply_to_representation_view(&mut result.view, "WAC.capture", &hw_cfg) {
        let partial = !result.view.gaps.is_empty();
        result.record = self.sources.publish_representation_checked(&result.record.source, &result.record.revision, result.view.clone(), partial, |_| live()).map_err(|_| failed())?;
        result.view.revision = result.record.revision.clone();
    }
    let kept_texts: Vec<String> = result.view.units.iter().map(|u| u.text.trim().to_owned()).filter(|t| !crate::perception_coalescer::is_asr_hallucination(t)).collect();
    let clip_duration_ms = (model.mono.len() as u64 * 1000) / 16_000;
    let joined_text = kept_texts.join(" ");
    let filtered_short_noise = kept_texts.is_empty()
        || (clip_duration_ms <= crate::perception_coalescer::SHORT_NOISE_CLIP_MAX_MS
            && crate::perception_coalescer::is_short_noise_transcript(&joined_text, clip_duration_ms));
    let units = if filtered_short_noise { 0 } else { kept_texts.len() as u64 };
    let clip_rms = crate::meeting_echo_suppress::pcm_rms(&model.mono);
    if filtered_short_noise {
        self.jobs.complete(&lease,serde_json::json!({"filtered_short_noise":true,"duration_ms":clip_duration_ms,"rms":clip_rms,"source":result.record.source,"revision":result.record.revision,"recognized_units":0,"processing_ms":result.processing_ms}),clock(),|_|base()&&work.is_live()).map_err(|_|failed())?;
        release.2=true;
        self.activity.record(AudioKnowledgeActivity {
            id: activity_id.clone(),
            recorded_at_ms: anchor,
            duration_ms: clip_duration_ms.max(block_duration_ms),
            source_label: label.to_owned(),
            stage: "filtered_noise".into(),
            transcript_excerpt: String::new(),
            project_id: None,
            project_title: None,
            timeline_entry_id: None,
            entities_extracted: 0,
            detail: "已过滤短噪音/静音片段，未写入知识库".into(),
        });
        return Ok((result.record.source, 0));
    }
    if units > 0 {
        if track_ctx.track_role.as_deref() == Some("remote") {
            if let Some(sup) = &self.echo_suppressor {
                sup.record_remote(anchor, clip_rms, &joined_text);
            }
            if let Some(rec) = &self.meeting_recorder {
                let spk = crate::meeting_dual_track::default_track_speaker_label(
                    Some("remote"),
                    track_ctx.meeting_app.as_deref(),
                    None,
                )
                .unwrap_or_else(|| "远端参会人".into());
                rec.record_segment(&spk, &joined_text);
            }
        } else if track_ctx.track_role.as_deref() == Some("local") {
            if let Some(sup) = &self.echo_suppressor
                && let Some(hit) = sup.check_and_suppress_local(anchor, clip_rms, &joined_text)
            {
                self.jobs.complete(&lease,serde_json::json!({"echo_suppressed":true,"overlap_score":hit.overlap_score,"rms_ratio":hit.rms_ratio,"source":result.record.source,"revision":result.record.revision,"recognized_units":0,"processing_ms":result.processing_ms}),clock(),|_|base()&&work.is_live()).map_err(|_|failed())?;
                release.2=true;
                self.activity.record(AudioKnowledgeActivity {
                    id: activity_id.clone(),
                    recorded_at_ms: anchor,
                    duration_ms: clip_duration_ms.max(block_duration_ms),
                    source_label: label.to_owned(),
                    stage: "filtered_noise".into(),
                    transcript_excerpt: String::new(),
                    project_id: None,
                    project_title: None,
                    timeline_entry_id: None,
                    entities_extracted: 0,
                    detail: "已过滤会议回声片段，未重复写入知识库".into(),
                });
                return Ok((result.record.source, 0));
            }
            if let Some(rec) = &self.meeting_recorder {
                rec.record_segment("我方", &joined_text);
            }
        }
    }
    let _filing_guard = self.activity.begin_filing();
    let indexed=if units>0 {self.index.authority.index(&self.index.index,&result.record,&result.view,stamp.epochs.clone(),live.clone()).map_err(|_|failed())?} else {0};
    let observed=if units>0 {self.observations.observe(&result.record,&result.view,stamp.epochs.clone(),live.clone())?} else {crate::desktop_observations::ObservationReceipt{observed_units:0,skipped_units:0,episodes:vec![],associated_recordings:None}};
    let mut filed_activity: Option<AudioKnowledgeActivity> = None;
    if units > 0 {
        if let Some(coalescer) = &self.coalescer {
            if let Some(seg) = coalescer.record_audio_segment_detailed(
                label,
                &joined_text,
                Some(result.record.source.clone()),
                anchor,
            ) {
                let filing = crate::audio_project_filing::evaluate_and_file_audio(
                    coalescer.kb(),
                    coalescer.memory(),
                    &result.record.source.idempotency_key(),
                    Some(seg.entry_id),
                    &joined_text,
                    anchor,
                )
                .ok();
                filed_activity = Some(build_filed_audio_activity(
                    activity_id.clone(),
                    anchor,
                    clip_duration_ms.max(block_duration_ms),
                    label,
                    &joined_text,
                    Some(seg.entry_id),
                    seg.entities_extracted,
                    filing.as_ref(),
                ));
            }
        } else {
            filed_activity = Some(build_filed_audio_activity(
                activity_id.clone(),
                anchor,
                clip_duration_ms.max(block_duration_ms),
                label,
                &joined_text,
                None,
                0,
                None,
            ));
        }
    }
    if let Some(speakers) = &self.speaker_voice {
        if self.match_enrolled_voice {
            let _ = speakers.match_captured_speaker(&result.record, &result.view, &model.mono, &stamp.epochs, live.clone());
        } else {
            speakers.cluster_captured_segments(&result.record, &result.view, &model.mono);
        }
    }
    self.jobs.complete(&lease,serde_json::json!({"observations":observed,"source":result.record.source,"revision":result.record.revision,"recognized_units":units,"index_documents":indexed,"processing_ms":result.processing_ms}),clock(),|_|base()&&work.is_live()).map_err(|_|failed())?;release.2=true;
    self.progress.recognized.fetch_add(units,Ordering::Relaxed);
    if let Some(act) = filed_activity {
        self.activity.record(act);
        self.activity.emit_topics(&["data", "notifications"]);
    }
    Ok((result.record.source,units))
    })();
    drop(transcribing_guard);
    if outcome.is_err() {
        self.activity.record(AudioKnowledgeActivity {
            id: activity_id,
            recorded_at_ms: anchor,
            duration_ms: block_duration_ms,
            source_label: label.to_owned(),
            stage: "failed".into(),
            transcript_excerpt: String::new(),
            project_id: None,
            project_title: None,
            timeline_entry_id: None,
            entities_extracted: 0,
            detail: AUDIO_PENDING_ORGANIZE_DETAIL.into(),
        });
    }
    outcome
   })
  }).map_err(|_|failed())?
    }
}

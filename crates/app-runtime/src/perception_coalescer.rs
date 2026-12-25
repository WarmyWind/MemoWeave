//! Proactive VAD framing, ASR hallucination suppression, safe hotword casing,
//! timeline coalescing (45s audio / 5m screen), and auto-archiving.
use crate::kb_store::{KbStore, StoredKbEdge, StoredKbNode, StoredTimelineEntry, now_ms};
use memoweave_desktop::{AutoArchiveResult, KbArchiveTarget, UiError};
use memoweave_domain::{EntityId, RunId, SourceRef};
use memoweave_memory::{EntityKind, MemoryRepository};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub const DEFAULT_PRE_ROLL_MS: u32 = 500;
pub const DEFAULT_MIN_SPEECH_MS: u32 = 900;
pub const DEFAULT_HANGOVER_MS: u32 = 1000;
pub const DEFAULT_MAX_UTTERANCE_MS: u32 = 12_000;
pub const PROACTIVE_MIN_CLIP_MS: u64 = 1_400;
pub const PROACTIVE_MIN_RMS: f32 = 0.012;
pub const SHORT_NOISE_CLIP_MAX_MS: u64 = 2_200;
pub const CLEANUP_SHORT_NOISE_MAX_MS: u64 = 1_800;
pub const ADAPTIVE_NOISE_FLOOR_WINDOW: usize = 64;
pub const ADAPTIVE_NOISE_FLOOR_CAP_RMS: f32 = 0.08;
pub const AUDIO_COALESCE_GAP_MS: i64 = 45_000;

/// Converts linear RMS amplitude (`0.0..=1.0`) to dBFS clamped to `[-96.0, 0.0]`.
pub fn rms_to_dbfs(rms: f32) -> f32 {
    if !rms.is_finite() || rms <= 1e-5 {
        return -96.0;
    }
    (20.0 * rms.log10()).clamp(-96.0, 0.0)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SensitivityThresholds {
    pub min_voiced_ms: u32,
    pub min_clip_ms: u64,
    pub abs_min_rms: f32,
    pub snr_multiplier: f32,
}

impl SensitivityThresholds {
    pub fn for_preset(preset: &str) -> Self {
        match preset.trim().to_ascii_lowercase().as_str() {
            "quiet_study" => Self {
                min_voiced_ms: 650,
                min_clip_ms: 1_100,
                abs_min_rms: 0.007,
                snr_multiplier: 2.2,
            },
            "noisy_office" => Self {
                min_voiced_ms: 1_100,
                min_clip_ms: 1_600,
                abs_min_rms: 0.020,
                snr_multiplier: 3.5,
            },
            _ => Self {
                min_voiced_ms: DEFAULT_MIN_SPEECH_MS,
                min_clip_ms: PROACTIVE_MIN_CLIP_MS,
                abs_min_rms: PROACTIVE_MIN_RMS,
                snr_multiplier: 2.8,
            },
        }
    }
}

/// Rolling ambient noise floor estimator tracking recent silent/background block RMS (`<= 64` blocks).
#[derive(Debug, Clone)]
pub struct AdaptiveNoiseFloor {
    samples: VecDeque<f32>,
    max_samples: usize,
}

impl Default for AdaptiveNoiseFloor {
    fn default() -> Self {
        Self::new(ADAPTIVE_NOISE_FLOOR_WINDOW)
    }
}

impl AdaptiveNoiseFloor {
    pub fn new(max_samples: usize) -> Self {
        let cap = max_samples.clamp(1, 256);
        Self {
            samples: VecDeque::with_capacity(cap),
            max_samples: cap,
        }
    }

    pub fn push_background_rms(&mut self, rms: f32) {
        if !rms.is_finite() || rms < 0.0 {
            return;
        }
        if self.samples.len() >= self.max_samples {
            self.samples.pop_front();
        }
        self.samples.push_back(rms.min(1.0));
    }

    #[cfg(test)]
    pub fn sample_count(&self) -> usize {
        self.samples.len()
    }

    /// Estimates the 10th-percentile ambient noise floor RMS from rolling silent/background blocks.
    pub fn floor_rms(&self) -> f32 {
        if self.samples.is_empty() {
            return 0.0;
        }
        let mut sorted: Vec<f32> = self.samples.iter().copied().collect();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let idx = ((sorted.len() - 1) as f32 * 0.10).floor() as usize;
        sorted[idx.min(sorted.len() - 1)]
    }

    pub fn noise_floor_db(&self) -> f32 {
        rms_to_dbfs(self.floor_rms())
    }

    pub fn effective_rms_threshold(&self, preset: &str) -> f32 {
        let t = SensitivityThresholds::for_preset(preset);
        let adaptive = (self.floor_rms() * t.snr_multiplier).min(ADAPTIVE_NOISE_FLOOR_CAP_RMS);
        t.abs_min_rms.max(adaptive)
    }

    pub fn should_reject_clip(&self, preset: &str, duration_ms: u64, rms: f32) -> bool {
        let t = SensitivityThresholds::for_preset(preset);
        duration_ms < t.min_clip_ms || !rms.is_finite() || rms < self.effective_rms_threshold(preset)
    }
}
pub const SCREEN_COALESCE_IDLE_MS: i64 = 300_000;
pub const AUTO_ARCHIVE_BUCKET: &str = "自动归档";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VadEvent<T> {
    Idle,
    Recording,
    Flush { blocks: Vec<T>, ended: bool },
}

/// Deterministic ring-buffered VAD framer with pre-roll, min-speech click rejection,
/// silence hangover (950-1200ms), and bounded max utterance length.
pub struct ProactiveVadFramer<T> {
    pre_roll_ms: u32,
    min_speech_ms: u32,
    hangover_ms: u32,
    max_utterance_ms: u32,
    pre_roll: VecDeque<(T, u32)>,
    pre_roll_total_ms: u32,
    active: Vec<T>,
    active_total_ms: u32,
    active_voiced_ms: u32,
    silence_after_ms: u32,
}

impl<T> ProactiveVadFramer<T> {
    pub fn new(pre_roll_ms: u32, min_speech_ms: u32, hangover_ms: u32, max_utterance_ms: u32) -> Self {
        Self {
            pre_roll_ms,
            min_speech_ms,
            hangover_ms,
            max_utterance_ms,
            pre_roll: VecDeque::new(),
            pre_roll_total_ms: 0,
            active: Vec::new(),
            active_total_ms: 0,
            active_voiced_ms: 0,
            silence_after_ms: 0,
        }
    }

    pub fn push(&mut self, block: T, duration_ms: u32, voiced_ms: u32) -> VadEvent<T> {
        let is_voiced = voiced_ms > 0;
        if self.active.is_empty() {
            if is_voiced {
                while let Some((pre, _)) = self.pre_roll.pop_front() {
                    self.active.push(pre);
                }
                self.pre_roll_total_ms = 0;
                self.active.push(block);
                self.active_total_ms = duration_ms;
                self.active_voiced_ms = voiced_ms;
                self.silence_after_ms = 0;
                VadEvent::Recording
            } else {
                self.pre_roll.push_back((block, duration_ms));
                self.pre_roll_total_ms = self.pre_roll_total_ms.saturating_add(duration_ms);
                while self.pre_roll.len() > 1
                    && self.pre_roll_total_ms.saturating_sub(self.pre_roll[0].1) >= self.pre_roll_ms
                {
                    if let Some((_, d)) = self.pre_roll.pop_front() {
                        self.pre_roll_total_ms = self.pre_roll_total_ms.saturating_sub(d);
                    }
                }
                VadEvent::Idle
            }
        } else {
            self.active.push(block);
            self.active_total_ms = self.active_total_ms.saturating_add(duration_ms);
            if is_voiced {
                self.active_voiced_ms = self.active_voiced_ms.saturating_add(voiced_ms);
                self.silence_after_ms = 0;
            } else {
                self.silence_after_ms = self.silence_after_ms.saturating_add(duration_ms);
            }
            if self.silence_after_ms >= self.hangover_ms {
                let blocks = std::mem::take(&mut self.active);
                let voiced = self.active_voiced_ms;
                self.active_total_ms = 0;
                self.active_voiced_ms = 0;
                self.silence_after_ms = 0;
                if voiced >= self.min_speech_ms {
                    VadEvent::Flush { blocks, ended: true }
                } else {
                    VadEvent::Idle
                }
            } else if self.active_total_ms >= self.max_utterance_ms {
                let blocks = std::mem::take(&mut self.active);
                let voiced = self.active_voiced_ms;
                self.active_total_ms = 0;
                self.active_voiced_ms = 0;
                if voiced >= self.min_speech_ms {
                    VadEvent::Flush { blocks, ended: false }
                } else {
                    VadEvent::Idle
                }
            } else {
                VadEvent::Recording
            }
        }
    }

    pub fn set_min_speech_ms(&mut self, min_speech_ms: u32) {
        self.min_speech_ms = min_speech_ms.max(100);
    }

    pub fn flush_if_voiced(&mut self) -> Option<Vec<T>> {
        let blocks = std::mem::take(&mut self.active);
        let voiced = self.active_voiced_ms;
        self.active_total_ms = 0;
        self.active_voiced_ms = 0;
        self.silence_after_ms = 0;
        (voiced >= self.min_speech_ms && !blocks.is_empty()).then_some(blocks)
    }
}

const HALLUCINATION_PHRASES: &[&str] = &[
    "嗯", "啊", "呃", "哦", "唉", "哎", "哼", "咳", "喂", "啧", "嘶", "嘛",
    "嗯嗯", "啊啊", "呃呃", "哦哦", "咳咳", "啧啧", "唉唉", "喂喂",
    "uh", "um", "ah", "oh", "eh", "er", "hmm", "hm", "mm", "mhm",
    "thank you", "thanks", "thanks for watching", "thank you for watching",
    "subscribe", "please subscribe", "like and subscribe",
    "谢谢观看", "感谢观看", "感谢收看", "请订阅", "字幕由", "字幕提供",
    "by amara.org", "amara.org", "subtitles by",
    "[music]", "(music)", "music", "[applause]", "[laughter]",
    "【音乐】", "【掌声】", "【笑声】", "(音乐)", "♪", "♫",
];

const SHORT_NOISE_FILLER_CHARS: &[char] = &[
    '嗯', '啊', '哦', '呃', '咳', '喂', '啧', '嘶', '唉', '嘛',
    '哎', '哼', '哈', '呵', '嘿', '噢', '喔', '哇', '呀', '唔',
    '呐', '呢', '吧', '哒', '嘟', '嗒', '啪', '砰', '噗',
];

#[cfg(test)]
pub(crate) fn should_reject_proactive_clip(duration_ms: u64, rms: f32) -> bool {
    duration_ms < PROACTIVE_MIN_CLIP_MS || !rms.is_finite() || rms < PROACTIVE_MIN_RMS
}

/// Drops empty, punctuation-only, raw tag-only, and trivial 1-2 char noise fillers on short clips (<= 2.2s).
pub(crate) fn is_short_noise_transcript(text: &str, duration_ms: u64) -> bool {
    if is_asr_hallucination(text) {
        return true;
    }
    if duration_ms > SHORT_NOISE_CLIP_MAX_MS {
        return false;
    }
    let cleaned = strip_sensevoice_tags(text);
    let meaningful: Vec<char> = cleaned
        .trim()
        .chars()
        .filter(|c| !is_punct_or_symbol(*c))
        .flat_map(|c| c.to_lowercase())
        .collect();
    if meaningful.is_empty() {
        return true;
    }
    if meaningful.len() <= 2 && meaningful.iter().all(|c| SHORT_NOISE_FILLER_CHARS.contains(c)) {
        return true;
    }
    let joined: String = meaningful.iter().collect();
    matches!(joined.as_str(), "uh" | "um" | "ah" | "oh" | "eh" | "er" | "hm" | "mm" | "ha")
}

fn is_punct_or_symbol(c: char) -> bool {
    c.is_whitespace()
        || c.is_ascii_punctuation()
        || "。，、；：？！「」『』（）【】《》—…·～“”‘’〈〉♪♫".contains(c)
}

fn strip_sensevoice_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<|") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find("|>") {
            rest = &after[end + 2..];
        } else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

/// Drops empty, punctuation-only, raw tag-only, known silence-hallucination phrases,
/// and repeated filler loops (e.g. "啊啊啊啊", "lalalalala").
pub(crate) fn is_asr_hallucination(text: &str) -> bool {
    let cleaned = strip_sensevoice_tags(text);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return true;
    }
    let meaningful: Vec<char> = trimmed
        .chars()
        .filter(|c| !is_punct_or_symbol(*c))
        .flat_map(|c| c.to_lowercase())
        .collect();
    if meaningful.is_empty() {
        return true;
    }
    let lower_trimmed = trimmed
        .trim_matches(|c: char| is_punct_or_symbol(c) && !matches!(c, '[' | ']' | '(' | ')' | '【' | '】'))
        .to_ascii_lowercase();
    if HALLUCINATION_PHRASES.iter().any(|p| lower_trimmed == *p) {
        return true;
    }
    if meaningful.len() >= 4 {
        let uniq: BTreeSet<char> = meaningful.iter().copied().collect();
        if uniq.len() == 1 {
            return true;
        }
        if uniq.len() == 2 && meaningful.len() >= 6 {
            // Repeating 2-char filler (e.g. "嗯啊嗯啊嗯啊", "lalalala").
            let pair = (meaningful[0], meaningful[1]);
            let matches_pair = meaningful
                .chunks(2)
                .filter(|ch| ch.len() == 2 && (ch[0], ch[1]) == pair)
                .count()
                * 2;
            if matches_pair * 100 / meaningful.len() >= 80 {
                return true;
            }
        }
    }
    false
}

/// Delegates to the unified hotword corrector for legacy ASCII-casing test coverage.
#[cfg(test)]
pub(crate) fn apply_safe_hotword_casing(text: &str, hotwords: &[String]) -> String {
    let cfg = crate::hotword_corrector::build_config(hotwords, Vec::new(), true, false);
    crate::hotword_corrector::correct_hotwords(text, &cfg).text
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoCaptureContext {
    pub rule_id: String,
    pub rule_label: String,
    pub process_name: String,
    pub window_title: String,
    pub capture_text: bool,
    pub capture_images: bool,
    pub auto_project_id: Option<String>,
}

#[derive(Default)]
struct CoalesceState {
    audio: Option<ActiveAudioSession>,
    mobile_audio: Option<ActiveAudioSession>,
    screen: Option<ActiveScreenSession>,
}

struct ActiveAudioSession {
    source_label: String,
    dedupe_key: String,
    entry_id: EntityId,
    last_ms: i64,
}

struct ActiveScreenSession {
    session_key: String,
    dedupe_key: String,
    entry_id: EntityId,
    last_ms: i64,
    seen_lines: BTreeSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RecordedAudioSegment {
    pub entry_id: EntityId,
    pub entities_extracted: u32,
}

const MAX_SCREEN_SEEN_LINES: usize = 2048;
const HOTWORD_CACHE_TTL: Duration = Duration::from_secs(30);

struct CachedHotwords {
    fetched_at: Instant,
    kb_gen: u64,
    terms: Vec<String>,
}

pub(crate) struct PerceptionCoalescer {
    kb: Arc<KbStore>,
    memory: Arc<MemoryRepository>,
    state: Mutex<CoalesceState>,
    hotword_cache: Mutex<Option<CachedHotwords>>,
}

fn work_context_kind_tag(
    kind: memoweave_capture_screen_windows::episode::WorkContextKind,
) -> Option<&'static str> {
    use memoweave_capture_screen_windows::episode::WorkContextKind;
    match kind {
        WorkContextKind::Ide => Some("开发"),
        WorkContextKind::OfficeDoc => Some("文档"),
        WorkContextKind::Meeting => Some("会议"),
        WorkContextKind::Chat => Some("沟通"),
        WorkContextKind::Browser => Some("浏览器"),
        WorkContextKind::Terminal => Some("终端"),
        WorkContextKind::Design => Some("设计"),
        WorkContextKind::Other => None,
    }
}

fn local_parts(timestamp_ms: i64) -> (String, String, String) {
    let dt = chrono::DateTime::from_timestamp_millis(timestamp_ms)
        .unwrap_or_else(chrono::Utc::now)
        .with_timezone(&chrono_tz::Asia::Shanghai);
    (
        dt.format("%Y-%m-%d").to_string(),
        dt.format("%H:%M").to_string(),
        dt.format("%H:%M:%S").to_string(),
    )
}

fn truncate_chars(s: &str, max: usize) -> String {
    let trimmed = s.trim();
    let count = trimmed.chars().count();
    if count <= max {
        trimmed.to_owned()
    } else {
        format!("{}…", trimmed.chars().take(max.saturating_sub(1)).collect::<String>())
    }
}

fn truncate_tail_body(body: &str, max: usize) -> String {
    let count = body.chars().count();
    if count <= max {
        body.to_owned()
    } else {
        body.chars().take(max).collect()
    }
}

pub(crate) fn strip_legacy_visual_summary(body: &str) -> String {
    if let Some(pos) = body.find("\n\n[画面摘要]\n") {
        body[..pos].trim_end().to_owned()
    } else if let Some(pos) = body.find("\n[画面摘要]\n") {
        body[..pos].trim_end().to_owned()
    } else {
        body.to_owned()
    }
}

fn short_pcp_hash(input: &str) -> String {
    let hex = format!("{:x}", Sha256::digest(input.as_bytes()));
    hex.chars().take(16).collect()
}

const CONVERSATIONAL_TOPIC_PREFIXES: &[&str] = &[
    "请帮我记录一下",
    "请帮我记一下",
    "帮我记录一下",
    "请帮我记录",
    "请帮我记",
    "帮我记录",
    "记录一下",
    "新建一个",
    "创建一个",
    "请记录",
    "请帮我",
    "帮我记",
    "记一下",
    "提醒我",
    "帮我",
    "关于",
    "请问",
    "请查",
    "查看",
    "汇总",
    "记录",
    "新建",
    "创建",
    "提醒",
    "请",
];

const CONVERSATIONAL_TOPIC_STOP_SUFFIXES: &[&str] = &[
    "请记录",
    "请帮我",
    "帮我记",
    "记录一下",
    "记一下",
    "帮我",
    "提醒我",
    "新建一个",
    "创建一个",
    "关于",
    "请问",
    "请查",
    "查看",
    "汇总",
    "记录",
    "新建",
    "创建",
    "提醒",
    "一下",
];

fn clean_project_topic_prefix(raw: &str) -> Option<String> {
    let mut cleaned = raw.trim();
    loop {
        let before = cleaned;
        for &prefix in CONVERSATIONAL_TOPIC_PREFIXES {
            if let Some(rest) = cleaned.strip_prefix(prefix) {
                cleaned = rest.trim_start_matches(['·', '-', '_', '的']);
                break;
            }
        }
        if cleaned == before {
            break;
        }
    }
    let cleaned = cleaned.trim_matches(['·', '-', '_']);
    let pc = cleaned.chars().count();
    if !(2..=12).contains(&pc) {
        return None;
    }
    if CONVERSATIONAL_TOPIC_STOP_SUFFIXES
        .iter()
        .any(|suf| cleaned.ends_with(suf))
    {
        return None;
    }
    if matches!(
        cleaned,
        "这个"
            | "那个"
            | "该"
            | "本"
            | "当前"
            | "相关"
            | "负责"
            | "推进"
            | "验收"
            | "工作"
            | "行动"
            | "发布"
            | "下一"
            | "一个"
            | "今天"
            | "明天"
            | "昨天"
            | "本周"
            | "下周"
            | "上周"
            | "所有"
            | "全部"
            | "其他"
            | "大家"
            | "我们"
            | "你们"
            | "他们"
    ) {
        return None;
    }
    Some(cleaned.to_owned())
}

pub(crate) fn extract_budget_and_project_terms(text: &str) -> (Vec<String>, Vec<String>) {
    let mut facts = Vec::new();
    let mut topics = Vec::new();
    let mut seen_f = BTreeSet::new();
    let mut seen_t = BTreeSet::new();
    for line in text.lines().take(128) {
        for seg in line.split(['；', ';', '｜', '|', '丨']) {
            let s = seg.trim();
            if s.is_empty() || s.chars().count() > 80 {
                continue;
            }
            for prefix in ["预算：", "预算:", "总预算：", "总预算:", "金额：", "金额:", "营收：", "营收:", "目标：", "目标:"] {
                if let Some(rest) = s.strip_prefix(prefix) {
                    let val = rest.trim().trim_end_matches(['。', '，', ',']);
                    let count = val.chars().count();
                    if (2..=32).contains(&count) && val.chars().any(|c| c.is_ascii_digit()) {
                        let label = format!("{}{}", prefix.trim_end_matches(':'), if prefix.ends_with(':') { "：" } else { "" });
                        let fact = format!("{label}{val}");
                        if seen_f.insert(fact.to_lowercase()) && facts.len() < 4 {
                            facts.push(fact);
                        }
                    }
                }
            }
            for suffix in ["计划", "项目"] {
                if let Some(idx) = s.find(suffix) {
                    let before = &s[..idx];
                    let prefix_chars: String = before
                        .chars()
                        .rev()
                        .take_while(|c| c.is_alphanumeric() || matches!(c, '·' | '-' | '_'))
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect();
                    if let Some(clean_prefix) = clean_project_topic_prefix(&prefix_chars) {
                        let term = format!("{clean_prefix}{suffix}");
                        if seen_t.insert(term.to_lowercase()) && topics.len() < 4 {
                            topics.push(term);
                        }
                    }
                }
            }
        }
    }
    (facts, topics)
}

impl PerceptionCoalescer {
    pub fn new(kb: Arc<KbStore>, memory: Arc<MemoryRepository>) -> Arc<Self> {
        Arc::new(Self {
            kb,
            memory,
            state: Mutex::new(CoalesceState::default()),
            hotword_cache: Mutex::new(None),
        })
    }

    pub(crate) fn kb(&self) -> &Arc<KbStore> {
        &self.kb
    }

    pub(crate) fn memory(&self) -> &Arc<MemoryRepository> {
        &self.memory
    }

    #[cfg(test)]
    pub(crate) fn hotword_cache_snapshot(&self) -> Option<(u64, usize)> {
        self.hotword_cache
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|c| (c.kb_gen, c.terms.len())))
    }

    pub fn flush_screen(&self) {
        if let Ok(mut st) = self.state.lock() {
            st.screen = None;
        }
    }

    pub fn flush_audio(&self) {
        if let Ok(mut st) = self.state.lock() {
            st.audio = None;
            st.mobile_audio = None;
        }
    }

    pub fn active_audio_entry_id(&self) -> Option<EntityId> {
        let st = self.state.lock().ok()?;
        let active = st.audio.as_ref()?;
        let age_ms = now_ms().saturating_sub(active.last_ms);
        (age_ms <= AUDIO_COALESCE_GAP_MS * 4).then_some(active.entry_id)
    }

    fn link_project_and_entities(
        &self,
        entry_id: EntityId,
        text: &str,
        auto_project_id: Option<&str>,
        source_ref: Option<&SourceRef>,
        ts: i64,
    ) -> (Vec<String>, u32) {
        let ev_str = entry_id.to_string();
        let src_node_id = source_ref.map(|sr| format!("source:{}", sr.idempotency_key()));

        let mut person_ids = Vec::new();
        let mut seen_people = BTreeSet::new();
        let mut extracted_people = Vec::new();
        for m in memoweave_identity::person_mentions::extract_mentions(text)
            .into_iter()
            .take(12)
        {
            let pid_node = crate::desktop_root::people::stable_unconfirmed_person_id(&m.name, None);
            if !seen_people.insert(pid_node.clone()) {
                continue;
            }
            person_ids.push(pid_node.clone());
            extracted_people.push((pid_node, m));
        }

        let (facts, topics) = extract_budget_and_project_terms(text);
        let items: Vec<(String, &'static str, String)> = facts
            .into_iter()
            .map(|f| (format!("kb-fact:pcp:{}", short_pcp_hash(&f.to_lowercase())), "fact", f))
            .chain(topics.into_iter().map(|t| {
                (
                    format!("kb-topic:pcp:{}", short_pcp_hash(&t.to_lowercase())),
                    "topic",
                    t,
                )
            }))
            .collect();
        let extracted_count = (person_ids.len() + items.len()) as u32;

        // Preload all candidate existing nodes in ONE indexed read instead of N per-item queries.
        let mut candidate_ids: Vec<String> =
            Vec::with_capacity(1 + extracted_people.len() + items.len());
        if let Some(pid) = auto_project_id {
            candidate_ids.push(pid.to_owned());
        }
        for (pid_node, _) in &extracted_people {
            candidate_ids.push(pid_node.clone());
        }
        for (nid, _, _) in &items {
            candidate_ids.push(nid.clone());
        }
        let existing_nodes: BTreeMap<String, StoredKbNode> = if candidate_ids.is_empty() {
            BTreeMap::new()
        } else {
            self.kb
                .get_nodes_by_ids(&candidate_ids)
                .unwrap_or_default()
                .into_iter()
                .map(|n| (n.id.clone(), n))
                .collect()
        };

        // Stage all nodes & edges in memory and persist in ONE batched background transaction.
        let mut staged_nodes: BTreeMap<String, StoredKbNode> = BTreeMap::new();
        let mut staged_edges: BTreeMap<String, StoredKbEdge> = BTreeMap::new();

        if let Some(pid) = auto_project_id {
            if let Some(ref snid) = src_node_id {
                let eid = format!("kb-edge:pcp-project:{}:{pid}", short_pcp_hash(snid));
                staged_edges.insert(
                    eid.clone(),
                    StoredKbEdge {
                        id: eid,
                        from_id: snid.clone(),
                        to_id: pid.to_owned(),
                        relation: "project".into(),
                        relation_label: "属于项目".into(),
                        note: None,
                        origin: "curated".into(),
                        evidence_ids: vec![ev_str.clone()],
                        created_ms: ts,
                        updated_ms: ts,
                        deleted: false,
                    },
                );
            }
            if let Some(proj) = existing_nodes.get(pid)
                && !proj.deleted
                && !proj.evidence_ids.iter().any(|e| e == &ev_str)
            {
                let mut updated = proj.clone();
                updated.evidence_ids.push(ev_str.clone());
                updated.updated_ms = ts;
                staged_nodes.insert(updated.id.clone(), updated);
            }
        }

        for (pid_node, m) in extracted_people {
            if !existing_nodes.contains_key(&pid_node) {
                staged_nodes
                    .entry(pid_node.clone())
                    .or_insert_with(|| StoredKbNode {
                        id: pid_node.clone(),
                        kind: "person".into(),
                        title: m.name.clone(),
                        summary: String::new(),
                        tags: vec!["自动提取".into()],
                        aliases: m.address.into_iter().collect(),
                        project_id: auto_project_id.map(str::to_owned),
                        role: m.project_role.clone(),
                        identity: m.identity.clone(),
                        verified: false,
                        origin: "curated".into(),
                        evidence_ids: vec![ev_str.clone()],
                        created_ms: ts,
                        updated_ms: ts,
                        deleted: false,
                    });
            }
            if let Some(proj_id) = auto_project_id {
                let eid = format!(
                    "kb-edge:pcp-person:{}:{}",
                    short_pcp_hash(&pid_node),
                    short_pcp_hash(proj_id)
                );
                staged_edges.insert(
                    eid.clone(),
                    StoredKbEdge {
                        id: eid,
                        from_id: pid_node.clone(),
                        to_id: proj_id.to_owned(),
                        relation: "participant".into(),
                        relation_label: m.project_role.unwrap_or_else(|| "参与项目".into()),
                        note: None,
                        origin: "curated".into(),
                        evidence_ids: vec![ev_str.clone()],
                        created_ms: ts,
                        updated_ms: ts,
                        deleted: false,
                    },
                );
            }
            if let Some(ref snid) = src_node_id {
                let eid = format!(
                    "kb-edge:pcp-mention:{}:{}",
                    short_pcp_hash(&pid_node),
                    short_pcp_hash(snid)
                );
                staged_edges.insert(
                    eid.clone(),
                    StoredKbEdge {
                        id: eid,
                        from_id: pid_node,
                        to_id: snid.clone(),
                        relation: "mentions".into(),
                        relation_label: "提及".into(),
                        note: None,
                        origin: "curated".into(),
                        evidence_ids: vec![ev_str.clone()],
                        created_ms: ts,
                        updated_ms: ts,
                        deleted: false,
                    },
                );
            }
        }

        for (nid, kind, title) in items {
            if !existing_nodes.contains_key(&nid) {
                staged_nodes
                    .entry(nid.clone())
                    .or_insert_with(|| StoredKbNode {
                        id: nid.clone(),
                        kind: kind.into(),
                        title,
                        summary: String::new(),
                        tags: vec!["自动提取".into()],
                        aliases: Vec::new(),
                        project_id: auto_project_id.map(str::to_owned),
                        role: None,
                        identity: None,
                        verified: false,
                        origin: "curated".into(),
                        evidence_ids: vec![ev_str.clone()],
                        created_ms: ts,
                        updated_ms: ts,
                        deleted: false,
                    });
            }
            if let Some(proj_id) = auto_project_id {
                let eid = format!(
                    "kb-edge:pcp-rel:{}:{}",
                    short_pcp_hash(&nid),
                    short_pcp_hash(proj_id)
                );
                staged_edges.insert(
                    eid.clone(),
                    StoredKbEdge {
                        id: eid,
                        from_id: nid.clone(),
                        to_id: proj_id.to_owned(),
                        relation: "related".into(),
                        relation_label: "关联项目".into(),
                        note: None,
                        origin: "curated".into(),
                        evidence_ids: vec![ev_str.clone()],
                        created_ms: ts,
                        updated_ms: ts,
                        deleted: false,
                    },
                );
            }
            if let Some(ref snid) = src_node_id {
                let eid = format!(
                    "kb-edge:pcp-src:{}:{}",
                    short_pcp_hash(&nid),
                    short_pcp_hash(snid)
                );
                staged_edges.insert(
                    eid.clone(),
                    StoredKbEdge {
                        id: eid,
                        from_id: nid,
                        to_id: snid.clone(),
                        relation: "evidence".into(),
                        relation_label: "来源于".into(),
                        note: None,
                        origin: "curated".into(),
                        evidence_ids: vec![ev_str.clone()],
                        created_ms: ts,
                        updated_ms: ts,
                        deleted: false,
                    },
                );
            }
        }

        if !staged_nodes.is_empty() || !staged_edges.is_empty() {
            let final_nodes: Vec<StoredKbNode> = staged_nodes.into_values().collect();
            let final_edges: Vec<StoredKbEdge> = staged_edges.into_values().collect();
            let _ = self.kb.upsert_nodes_and_edges_batch(
                &final_nodes,
                &final_edges,
                "pcp_link_entities",
                true,
            );
        }
        (person_ids, extracted_count)
    }

    pub fn active_project_names(&self) -> Vec<String> {
        self.kb
            .list_active_nodes_by_kind(&["project"], 64)
            .unwrap_or_default()
            .into_iter()
            .filter(|n| !n.title.trim().is_empty())
            .map(|n| n.title)
            .collect()
    }

    /// Collects validated hotword terms from confirmed KB persons and active projects
    /// (both `kbg_nodes` via `kbg_nodes_kind_active_idx` and canonical `mem_entities`),
    /// capped at 500 deduplicated entries and cached using lock-free `storage_memory_seq()`
    /// so even empty KBs avoid repeated scans while invalidating instantaneously on any
    /// `KBG` or `MEM` commit.
    pub fn kb_hotword_terms(&self) -> Vec<String> {
        const MAX_TERMS: usize = 500;
        if !self.kb.is_readable() {
            return Vec::new();
        }
        let storage_seq = self.kb.storage_memory_seq();
        if let Ok(guard) = self.hotword_cache.lock()
            && let Some(cached) = guard.as_ref()
            && cached.kb_gen == storage_seq
            && cached.fetched_at.elapsed() < HOTWORD_CACHE_TTL
        {
            return cached.terms.clone();
        }
        let archives = self.kb.list_archives().unwrap_or_default();
        let merges = self.kb.list_merges().unwrap_or_default();
        let overrides = self.kb.list_overrides().unwrap_or_default();
        let is_archived = |id: &str| {
            archives
                .get(&("node".into(), id.to_owned()))
                .is_some_and(|a| a.archived)
        };
        let is_merged_away = |id: &str| {
            merges
                .get(id)
                .is_some_and(|t| KbStore::resolve_merge_target(&merges, t) != id)
        };
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        let mut push = |raw: &str| {
            if out.len() >= MAX_TERMS {
                return;
            }
            let s = raw.trim();
            if crate::hotword_corrector::is_valid_kb_hotword(s) && seen.insert(s.to_lowercase()) {
                out.push(s.to_owned());
            }
        };
        let mut nodes = self
            .kb
            .list_active_nodes_by_kind(&["project", "person"], 1000)
            .unwrap_or_default();
        let mut seen_node_ids: BTreeSet<String> = nodes.iter().map(|n| n.id.clone()).collect();
        // Include any non-project/person base node promoted via override to `project`/`person`.
        let promoted_ids: Vec<String> = overrides
            .iter()
            .filter(|(id, ov)| {
                !ov.deleted
                    && !seen_node_ids.contains(*id)
                    && matches!(ov.kind.as_deref(), Some("project" | "person"))
            })
            .map(|(id, _)| id.clone())
            .collect();
        if !promoted_ids.is_empty() {
            for extra in self.kb.get_nodes_by_ids(&promoted_ids).unwrap_or_default() {
                if !extra.deleted && seen_node_ids.insert(extra.id.clone()) {
                    nodes.push(extra);
                }
            }
        }
        for node in nodes {
            if is_archived(&node.id) || is_merged_away(&node.id) {
                continue;
            }
            let ov = overrides.get(&node.id);
            if ov.is_some_and(|o| o.deleted) {
                continue;
            }
            let kind = ov.and_then(|o| o.kind.as_deref()).unwrap_or(&node.kind);
            let verified = ov.and_then(|o| o.verified).unwrap_or(node.verified);
            if kind == "project" || (kind == "person" && verified) {
                let title = ov.and_then(|o| o.title.as_deref()).unwrap_or(&node.title);
                push(title);
            }
        }
        for entry in self.memory.list_entities(1000).unwrap_or_default() {
            if !matches!(entry.entity.kind, EntityKind::Person | EntityKind::Project)
                || entry.entity.redirected_to.is_some()
            {
                continue;
            }
            let nid = format!("entity:{}", entry.entity.id);
            if is_archived(&nid) || is_merged_away(&nid) {
                continue;
            }
            let ov = overrides.get(&nid);
            if ov.is_some_and(|o| o.deleted) {
                continue;
            }
            let title = ov.and_then(|o| o.title.as_deref()).unwrap_or(&entry.entity.name);
            push(title);
        }
        if let Ok(mut guard) = self.hotword_cache.lock() {
            *guard = Some(CachedHotwords {
                fetched_at: Instant::now(),
                kb_gen: storage_seq,
                terms: out.clone(),
            });
        }
        out
    }

    #[cfg(test)]
    pub fn record_audio_segment(
        &self,
        source_label: &str,
        raw_text: &str,
        source_ref: Option<SourceRef>,
        timestamp_ms: i64,
    ) -> Option<EntityId> {
        self.record_audio_segment_detailed(source_label, raw_text, source_ref, timestamp_ms)
            .map(|r| r.entry_id)
    }

    pub fn record_audio_segment_detailed(
        &self,
        source_label: &str,
        raw_text: &str,
        source_ref: Option<SourceRef>,
        timestamp_ms: i64,
    ) -> Option<RecordedAudioSegment> {
        self.record_audio_inner(source_label, raw_text, source_ref, timestamp_ms, false)
    }

    #[cfg(test)]
    pub fn record_mobile_audio_segment(
        &self,
        source_label: &str,
        raw_text: &str,
        source_ref: Option<SourceRef>,
        timestamp_ms: i64,
    ) -> Option<EntityId> {
        self.record_mobile_audio_segment_detailed(source_label, raw_text, source_ref, timestamp_ms)
            .map(|r| r.entry_id)
    }

    pub fn record_mobile_audio_segment_detailed(
        &self,
        source_label: &str,
        raw_text: &str,
        source_ref: Option<SourceRef>,
        timestamp_ms: i64,
    ) -> Option<RecordedAudioSegment> {
        self.record_audio_inner(source_label, raw_text, source_ref, timestamp_ms, true)
    }

    /// Fallback timeline entry recorded when raw audio is persisted to disk before the local
    /// speech recognition component is ready, so the user still gets transparent confirmation.
    pub fn record_audio_only_segment(
        &self,
        source_label: &str,
        source_ref: Option<SourceRef>,
        timestamp_ms: i64,
        duration_ms: u64,
    ) -> Option<EntityId> {
        let (date, hm, _hms) = local_parts(timestamp_ms);
        let entry_id = EntityId::new();
        let ts = now_ms();
        let secs = (duration_ms as f64 / 1000.0).max(0.1);
        let entry = StoredTimelineEntry {
            id: entry_id,
            entry_type: "voice".into(),
            source_type: "audio".into(),
            title: format!("语音待整理 · {}", truncate_chars(source_label, 36)),
            body: format!(
                "来源依据：{source_label} · {date} {hm}\n\n原音已安全落盘（时长 {secs:.1} 秒），当前为待整理状态：本机工作记忆与语音转写组件就绪后将在空闲时自动完成转写与知识归档，也可在「图谱 → 智能梳理」立即整理。"
            ),
            occurred_date: date,
            occurred_time: hm,
            occurred_ms: timestamp_ms,
            tags: vec![
                "自动感知".into(),
                "语音".into(),
                "仅原音落盘".into(),
                "待整理".into(),
            ],
            project_id: None,
            person_ids: Vec::new(),
            todo_status: None,
            source_ref,
            extra_source_refs: Vec::new(),
            source_label: Some(source_label.to_owned()),
            dedupe_key: Some(format!("pcp:audio-only:{}", RunId::new())),
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        };
        self.kb.upsert_timeline_entry_background(&entry).ok()?;
        Some(entry_id)
    }

    fn record_audio_inner(
        &self,
        source_label: &str,
        raw_text: &str,
        source_ref: Option<SourceRef>,
        timestamp_ms: i64,
        is_mobile: bool,
    ) -> Option<RecordedAudioSegment> {
        let text = strip_sensevoice_tags(raw_text).trim().to_owned();
        if is_asr_hallucination(&text) {
            return None;
        }
        let (date, hm, hms) = local_parts(timestamp_ms);
        let line = format!("[{hms}] {text}");
        let mut st = self.state.lock().ok()?;
        let slot = if is_mobile { &mut st.mobile_audio } else { &mut st.audio };
        let can_merge = slot.as_ref().is_some_and(|s| {
            s.source_label == source_label
                && timestamp_ms.saturating_sub(s.last_ms) <= AUDIO_COALESCE_GAP_MS
                && timestamp_ms >= s.last_ms.saturating_sub(5_000)
        });
        let dk_prefix = if is_mobile { "pcp:mobile-audio:" } else { "pcp:audio:" };
        let (entry_id, dedupe_key, is_new) = if can_merge {
            let s = slot.as_mut().unwrap();
            s.last_ms = timestamp_ms.max(s.last_ms);
            (s.entry_id, s.dedupe_key.clone(), false)
        } else {
            let id = EntityId::new();
            let dk = format!("{dk_prefix}{}", RunId::new());
            *slot = Some(ActiveAudioSession {
                source_label: source_label.to_owned(),
                dedupe_key: dk.clone(),
                entry_id: id,
                last_ms: timestamp_ms,
            });
            (id, dk, true)
        };
        drop(st);

        let ts = now_ms();
        let (linked_people, entities_extracted) =
            self.link_project_and_entities(entry_id, &text, None, source_ref.as_ref(), ts);
        let entry = if !is_new
            && let Ok(Some(mut existing)) = self.kb.get_timeline_entry(entry_id)
        {
            if !existing.deleted {
                existing.body = truncate_tail_body(&format!("{}\n{line}", existing.body), 8000);
                if let Some(sr) = source_ref {
                    existing.push_source_ref(sr);
                }
                for pid in linked_people {
                    if !existing.person_ids.contains(&pid) {
                        existing.person_ids.push(pid);
                    }
                }
                existing.updated_ms = ts;
                existing
            } else {
                return None;
            }
        } else {
            let tags = if is_mobile {
                vec!["手机同步".into(), "语音".into(), "自动感知".into()]
            } else {
                vec!["自动感知".into(), "语音".into()]
            };
            StoredTimelineEntry {
                id: entry_id,
                entry_type: "voice".into(),
                source_type: if is_mobile { "mobile" } else { "audio" }.into(),
                title: format!("语音记录 · {}", truncate_chars(&text, 44)),
                body: format!("来源依据：{source_label} · {date} {hm}\n\n{line}"),
                occurred_date: date,
                occurred_time: hm,
                occurred_ms: timestamp_ms,
                tags,
                project_id: None,
                person_ids: linked_people,
                todo_status: None,
                source_ref,
                extra_source_refs: Vec::new(),
                source_label: Some(source_label.to_owned()),
                dedupe_key: Some(dedupe_key),
                created_ms: ts,
                updated_ms: ts,
                deleted: false,
            }
        };
        self.kb.upsert_timeline_entry_background(&entry).ok()?;
        Some(RecordedAudioSegment {
            entry_id,
            entities_extracted,
        })
    }

    #[allow(dead_code)]
    pub fn record_screen_frame(
        &self,
        session_key: &str,
        display_label: &str,
        window_title: &str,
        text: &str,
        auto_project_id: Option<&str>,
        source_ref: Option<SourceRef>,
        timestamp_ms: i64,
        allow_empty_for_keyframe: bool,
    ) -> Option<EntityId> {
        self.record_screen_frame_with_context(
            session_key,
            display_label,
            window_title,
            text,
            auto_project_id,
            source_ref,
            timestamp_ms,
            allow_empty_for_keyframe,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_screen_frame_with_context(
        &self,
        session_key: &str,
        display_label: &str,
        window_title: &str,
        text: &str,
        auto_project_id: Option<&str>,
        source_ref: Option<SourceRef>,
        timestamp_ms: i64,
        allow_empty_for_keyframe: bool,
        work_context: Option<&memoweave_capture_screen_windows::episode::WorkContextKey>,
    ) -> Option<EntityId> {
        let lines: Vec<String> = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect();
        if lines.is_empty() && !allow_empty_for_keyframe {
            return None;
        }
        let effective_key = work_context
            .map(|c| c.canonical_key.as_str())
            .filter(|k| !k.is_empty())
            .unwrap_or(session_key);
        let (date, hm, hms) = local_parts(timestamp_ms);
        let mut st = self.state.lock().ok()?;
        let can_merge = st.screen.as_ref().is_some_and(|s| {
            s.session_key == effective_key
                && timestamp_ms.saturating_sub(s.last_ms) <= SCREEN_COALESCE_IDLE_MS
                && timestamp_ms >= s.last_ms.saturating_sub(5_000)
        });
        let (entry_id, dedupe_key, is_new, new_lines) = if can_merge {
            let s = st.screen.as_mut().unwrap();
            s.last_ms = timestamp_ms.max(s.last_ms);
            let added: Vec<String> = lines
                .into_iter()
                .filter(|l| {
                    let norm = l.to_lowercase();
                    if s.seen_lines.contains(&norm) {
                        false
                    } else {
                        if s.seen_lines.len() >= MAX_SCREEN_SEEN_LINES {
                            s.seen_lines.clear();
                        }
                        s.seen_lines.insert(norm)
                    }
                })
                .collect();
            (s.entry_id, s.dedupe_key.clone(), false, added)
        } else {
            let id = EntityId::new();
            let dk = format!("pcp:screen:{}", RunId::new());
            let mut seen = BTreeSet::new();
            let added: Vec<String> = lines
                .into_iter()
                .filter(|l| seen.len() < MAX_SCREEN_SEEN_LINES && seen.insert(l.to_lowercase()))
                .collect();
            st.screen = Some(ActiveScreenSession {
                session_key: effective_key.to_owned(),
                dedupe_key: dk.clone(),
                entry_id: id,
                last_ms: timestamp_ms,
                seen_lines: seen,
            });
            (id, dk, true, added)
        };
        drop(st);

        let ts = now_ms();
        let clean_project = auto_project_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let extract_text = if new_lines.is_empty() {
            String::new()
        } else {
            new_lines.join("\n")
        };
        let context_tag = work_context.and_then(|c| work_context_kind_tag(c.kind));
        let entry = if !is_new
            && let Ok(Some(mut existing)) = self.kb.get_timeline_entry(entry_id)
        {
            if existing.deleted {
                return None;
            }
            if !extract_text.is_empty() {
                existing.body = truncate_tail_body(
                    &format!("{}\n[{hms}]\n{extract_text}", existing.body),
                    8000,
                );
            }
            if existing.project_id.is_none() && clean_project.is_some() {
                existing.project_id = clean_project.clone();
            }
            if let Some(tag) = context_tag
                && !existing.tags.iter().any(|t| t == tag)
            {
                existing.tags.push(tag.to_owned());
            }
            if let Some(sr) = source_ref.clone() {
                existing.push_source_ref(sr);
            }
            let (linked_people, _) = self.link_project_and_entities(
                entry_id,
                &extract_text,
                existing.project_id.as_deref(),
                source_ref.as_ref(),
                ts,
            );
            for pid in linked_people {
                if !existing.person_ids.contains(&pid) {
                    existing.person_ids.push(pid);
                }
            }
            existing.updated_ms = ts;
            existing
        } else {
            let clean_topic = work_context
                .map(|c| c.topic_stem.trim())
                .filter(|t| !t.is_empty());
            let header = if let Some(topic) = clean_topic {
                format!("窗口记录 · {}", truncate_chars(topic, 48))
            } else if window_title.trim().is_empty() {
                format!("窗口记录 · {}", truncate_chars(display_label, 48))
            } else {
                format!("窗口记录 · {}", truncate_chars(window_title, 48))
            };
            let dl = display_label.trim();
            let wt = window_title.trim();
            let origin_prefix = if wt.is_empty() || dl.to_lowercase().starts_with(&wt.to_lowercase()) {
                dl.to_owned()
            } else if dl.is_empty() || wt.to_lowercase().starts_with(&dl.to_lowercase()) {
                wt.to_owned()
            } else {
                format!("{dl} · {wt}")
            };
            let body = if extract_text.is_empty() {
                format!("来源依据：{origin_prefix} · {date} {hm}\n\n（已捕获画面关键帧）")
            } else {
                format!("来源依据：{origin_prefix} · {date} {hm}\n\n{extract_text}")
            };
            let (linked_people, _) = self.link_project_and_entities(
                entry_id,
                &extract_text,
                clean_project.as_deref(),
                source_ref.as_ref(),
                ts,
            );
            let mut tags = vec!["自动感知".into(), "窗口".into()];
            if let Some(tag) = context_tag {
                tags.push(tag.to_owned());
            }
            StoredTimelineEntry {
                id: entry_id,
                entry_type: "work_event".into(),
                source_type: "screen".into(),
                title: header,
                body: truncate_tail_body(&body, 8000),
                occurred_date: date,
                occurred_time: hm,
                occurred_ms: timestamp_ms,
                tags,
                project_id: clean_project,
                person_ids: linked_people,
                todo_status: None,
                source_ref,
                extra_source_refs: Vec::new(),
                source_label: Some(display_label.to_owned()),
                dedupe_key: Some(dedupe_key),
                created_ms: ts,
                updated_ms: ts,
                deleted: false,
            }
        };
        self.kb.upsert_timeline_entry_background(&entry).ok()?;
        Some(entry_id)
    }

    pub fn append_visual_summary(&self, event_id: EntityId, summary: &str) {
        if summary.trim().is_empty() {
            return;
        }
        // `visual_summary` is stored in its dedicated `pcp_event_visuals` column and
        // indexed independently by timeline/quick search; never duplicate it into OCR body.
        if let Ok(Some(mut entry)) = self.kb.get_timeline_entry(event_id)
            && !entry.deleted
        {
            let stripped = strip_legacy_visual_summary(&entry.body);
            if stripped != entry.body {
                entry.body = stripped;
                entry.updated_ms = now_ms();
                let _ = self.kb.upsert_timeline_entry(&entry);
            }
        }
    }
}

pub(crate) fn build_runtime_hotword_config(
    perception: Option<&Arc<crate::perception_policy::PerceptionStore>>,
    coalescer: Option<&Arc<PerceptionCoalescer>>,
) -> crate::hotword_corrector::HotwordCorrectorConfig {
    let Some(store) = perception else {
        return crate::hotword_corrector::HotwordCorrectorConfig::default();
    };
    let policy = store.policy();
    if !policy.hotword_correction_enabled {
        return crate::hotword_corrector::HotwordCorrectorConfig::default();
    }
    let kb_terms = if policy.hotword_use_kb_names {
        coalescer.map(|c| c.kb_hotword_terms()).unwrap_or_default()
    } else {
        Vec::new()
    };
    crate::hotword_corrector::build_config(
        &policy.hotwords,
        kb_terms,
        true,
        policy.hotword_fuzzy_pinyin,
    )
}

fn is_pinned(entry: &StoredTimelineEntry) -> bool {
    entry.tags.iter().any(|t| {
        matches!(
            t.trim().to_ascii_lowercase().as_str(),
            "pinned" | "pin" | "置顶" | "重要"
        ) || matches!(t.trim(), "置顶")
    })
}

/// Archives eligible old unpinned timeline entries older than `after_days`
/// into the existing `kbg_archives` table (`"自动归档"` bucket, fully restorable).
pub(crate) fn run_auto_archive_at(
    kb: &KbStore,
    after_days: u32,
    current_ms: i64,
) -> Result<AutoArchiveResult, UiError> {
    let days = after_days.clamp(1, 3650);
    let cutoff_ms = current_ms.saturating_sub(i64::from(days) * 86_400_000);
    let entries = kb.list_timeline_entries_before(cutoff_ms)?;
    let archives = kb.list_archives()?;
    let mut targets = Vec::new();
    for entry in entries {
        if entry.deleted || entry.entry_type == "tombstone" || is_pinned(&entry) {
            continue;
        }
        let id_str = entry.id.to_string();
        if archives
            .get(&("timeline".into(), id_str.clone()))
            .is_some_and(|a| a.archived)
        {
            continue;
        }
        let age_ms = entry.occurred_ms.min(entry.updated_ms);
        if age_ms <= cutoff_ms {
            targets.push(KbArchiveTarget {
                target_kind: "timeline".into(),
                target_id: id_str,
            });
        }
    }
    let reason = format!("超过 {days} 天，由自动归档规则收纳（可随时恢复）");
    let archived_count = if targets.is_empty() {
        0
    } else {
        kb.set_archive(&targets, true, Some(AUTO_ARCHIVE_BUCKET), Some(&reason))?
    };
    Ok(AutoArchiveResult {
        archived_count,
        archive_bucket: AUTO_ARCHIVE_BUCKET.into(),
        cutoff_days: days,
    })
}

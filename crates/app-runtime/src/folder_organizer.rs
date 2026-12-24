//! Track 2a (P0): SOTA File Knowledge Organizer & Conversational Folder Import Engine.
//!
//! Combines:
//! - L0/L1 zero-heavy-parse recursive triage (< 3s on 5,000+ files / 9+ GB)
//! - Smart noise, build artifact, code-workflow & raw data-dump quarantine
//! - Directory-topology clustering + cross-folder duplicate/related merging
//! - PARA classification (`project` / `knowledge` / `unrelated` / `ambiguous`) + importance tiers
//! - Mandatory >= 2-option interactive clarification questions (HITL)
//! - Idempotent Hierarchical Knowledge Graph builder (Graph Union) + priority-ordered batch ingestion.
use crate::{
    desktop_imports::DesktopImports,
    kb_store::{KbStore, StoredKbEdge, StoredKbNode, StoredTimelineEntry, now_ms},
    native_batch::{
        BatchStaging, FrozenBatch, clean_display_path, strip_verbatim_prefix,
        validate_local_directory_verbatim, verbatim_fs_path,
    },
    profile::LocalProfile,
};
use chrono::{Datelike, NaiveDate, NaiveTime, TimeZone};
use memoweave_desktop::{
    FolderClusterGroup, FolderGroupOverride, FolderHierarchyNodePreview, FolderImportExecutionResult,
    FolderImportOption, FolderImportPlan, FolderLargeFileItem, ImportClarificationQuestion,
    ImportUse, UiError, error,
};
use memoweave_domain::{EntityId, RunId};
use memoweave_policy::Stage;
use memoweave_storage::rusqlite;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};

pub const DEFAULT_LARGE_FILE_THRESHOLD_MB: u64 = 100;
/// 2000-01-01T00:00:00Z — floor for real-world file/work timestamps.
pub(crate) const MIN_VALID_WORK_MS: i64 = 946_684_800_000;
pub(crate) const HISTORICAL_AGE_DAYS: i64 = 45;
pub(crate) const HISTORICAL_AGE_MS: i64 = HISTORICAL_AGE_DAYS * 86_400_000;
const RECENT_COPY_WINDOW_MS: i64 = 14 * 86_400_000;
const EXPLICIT_DATE_GAP_MS: i64 = 30 * 86_400_000;
const MAX_SCAN_DEPTH: usize = 20;
const MAX_SCAN_FILES: usize = 50_000;
const MAX_SKIPPED_NOISE_DIR_SAMPLES: usize = 64;
const MAX_PLAN_CACHE: usize = 8;
const MAX_REPRESENTATIVE_CHILDREN_PER_GROUP: usize = 8;
const PRIORITY_BATCH_MAX_FILES: usize = 200;
const PRIORITY_BATCH_MAX_BYTES: u64 = 96 * 1024 * 1024;
const ALL_DOCS_BATCH_MAX_FILES: usize = 400;
const ALL_DOCS_BATCH_MAX_BYTES: u64 = 112 * 1024 * 1024;

const NOISE_DIR_NAMES: &[&str] = &[
    ".venv",
    "venv",
    "env",
    "__pycache__",
    "node_modules",
    ".git",
    ".hg",
    ".svn",
    "target",
    "dist",
    "build",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".idea",
    ".vscode",
    "site-packages",
    ".cache",
    ".next",
];

const NOISE_FILE_EXTS: &[&str] = &[
    "pyc", "pyo", "h", "hpp", "c", "cc", "cpp", "pxd", "pxi", "obj", "o", "dll", "exe", "so",
    "pyd", "lib", "pdb", "duckdb", "wal", "parquet", "zip", "rar", "7z", "tar", "gz", "tgz",
    "bz2", "xz", "tmp", "bak", "log", "bat", "ps1", "sh", "cmd", "msi", "lnk", "db", "db-wal",
    "db-shm", "sqlite", "bin", "dat", "wasm", "map", "lock", "whl", "egg", "ico", "ttf", "woff",
    "woff2", "eot", "svg", "css", "js", "ts", "tsx", "jsx", "py", "pyi", "rs", "go", "java",
    "class", "jar",
];

const DATA_DUMP_EXTS: &[&str] = &[
    "duckdb", "wal", "parquet", "zip", "rar", "7z", "tar", "gz", "tgz", "db", "sqlite", "bin",
    "dat",
];

const CODE_OR_DUMP_EXTS: &[&str] = &[
    "py", "pyc", "pyo", "pyi", "h", "hpp", "c", "cpp", "pxd", "pxi", "js", "ts", "tsx", "jsx",
    "css", "ps1", "bat", "sh", "dll", "pyd", "exe", "so", "lib", "obj", "json", "parquet",
    "duckdb", "wal", "zip", "rar", "7z", "lock", "whl", "ttf", "woff", "woff2",
];

const PARSEABLE_DOC_EXTS: &[&str] = &[
    "md", "markdown", "txt", "csv", "docx", "doc", "xlsx", "xls", "pptx", "ppt", "pdf", "png",
    "jpg", "jpeg", "wav", "mp3", "flac", "ogg", "m4a",
];

/// Formats directly importable by `SelectedImport` / `ImportWorkerClient`.
const NATIVE_BATCH_EXTS: &[&str] = &[
    "md", "markdown", "txt", "csv", "docx", "xlsx", "pptx", "pdf", "png", "jpg", "jpeg", "wav",
    "mp3", "flac", "ogg",
];

const CONTAINER_DIR_NAMES: &[&str] = &[
    "会议",
    "分享",
    "分享会",
    "例会",
    "专题",
    "项目",
    "归档",
    "archive",
    "meetings",
    "projects",
];

const KNOWLEDGE_KEYWORDS: &[&str] = &[
    "公务通知",
    "知识库",
    "通知",
    "管理办法",
    "操作手册",
    "手册",
    "培训",
    "模版",
    "模板",
    "分享",
    "分享会",
    "指南",
    "规范",
    "制度",
    "faq",
    "方法论",
    "参考",
];

const UNRELATED_KEYWORDS: &[&str] = &[
    "团建",
    "figures",
    "通讯录",
    "例子",
    "示例",
    "临时",
    "temp",
    "backup",
    "cache",
    "杂项",
    "截图",
    "背景",
];

const PROJECT_KEYWORDS: &[&str] = &[
    "专项",
    "分析",
    "方案",
    "需求单",
    "需求工单",
    "工单",
    "压降",
    "梳理",
    "穿测",
    "稽核",
    "检查",
    "满意度",
    "模型",
    "调费",
    "调账",
    "退费",
    "开票",
    "投诉",
    "运营",
    "审计",
    "营销",
    "比对",
    "办公会",
    "漫游",
    "回现",
    "例会",
    "项目",
    "计划",
];

const HIGH_IMPORTANCE_KEYWORDS: &[&str] = &[
    "年度",
    "总结",
    "方案",
    "方法论",
    "分析报告",
    "管理办法",
    "需求单",
    "穿测",
    "压降",
    "总览",
    "汇报",
    "架构",
    "规划",
    "经营分析",
    "审计",
    "最终",
    "终版",
    "完整版",
    "会议纪要",
    "操作手册",
];

const LOW_IMPORTANCE_KEYWORDS: &[&str] = &[
    "脱敏",
    "明细",
    "原始",
    "截图",
    "例子",
    "示例",
    "备份",
    "副本",
    "通讯录",
    "团建",
    "figures",
    "背景",
];

const TOPIC_SUFFIXES: &[&str] = &[
    "专项会议",
    "讨论会",
    "分享会",
    "沟通会",
    "稽核报告",
    "分析报告",
    "需求工单",
    "需求单",
    "活动方案",
    "技术方案",
    "工作流",
    "会议",
    "专项",
    "分析",
    "稽核",
    "清单",
    "报告",
    "材料",
    "数据",
    "方案",
    "工单",
    "分享",
    "汇总",
    "录入",
    "处理",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ScannedFileRecord {
    pub abs_path: String,
    pub rel_path: String,
    pub file_name: String,
    pub ext: String,
    pub size_bytes: u64,
    #[serde(default)]
    pub modified_ms: Option<i64>,
    pub raw_topic_path: String,
    pub raw_topic_label: String,
    pub group_id: String,
    pub importance: String,
    pub is_noise: bool,
    pub is_parseable: bool,
    pub is_large: bool,
    pub is_data_dump: bool,
    pub is_meeting: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct StoredFolderPlan {
    pub plan: FolderImportPlan,
    pub files: Vec<ScannedFileRecord>,
    #[serde(default)]
    pub scan_truncated: bool,
    #[serde(default)]
    pub skipped_noise_dirs: u32,
    #[serde(default)]
    pub skipped_unreadable: u32,
}

#[derive(Default)]
pub(crate) struct FolderOrganizerState {
    plans: Mutex<BTreeMap<String, StoredFolderPlan>>,
}

impl FolderOrganizerState {
    pub(crate) fn insert(&self, stored: StoredFolderPlan) {
        if let Ok(mut guard) = self.plans.lock() {
            if guard.len() >= MAX_PLAN_CACHE
                && let Some(oldest_key) = guard.keys().next().cloned()
            {
                guard.remove(&oldest_key);
            }
            guard.insert(stored.plan.plan_id.clone(), stored);
        }
    }

    pub(crate) fn get(&self, plan_id: &str) -> Option<StoredFolderPlan> {
        self.plans
            .lock()
            .ok()
            .and_then(|guard| guard.get(plan_id).cloned())
    }
}

pub(crate) fn short_hash(input: &str) -> String {
    let hex = format!("{:x}", Sha256::digest(input.as_bytes()));
    hex.chars().take(16).collect()
}

pub(crate) fn format_size_mb(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.2} GB", mb / 1024.0)
    } else if mb >= 1.0 {
        format!("{:.1} MB", mb)
    } else {
        format!("{:.0} KB", (bytes as f64 / 1024.0).max(1.0))
    }
}

fn is_noise_dir_name(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    NOISE_DIR_NAMES.iter().any(|&n| low == n)
}

fn is_noise_file_name(file_name: &str, ext: &str) -> bool {
    let low = file_name.to_ascii_lowercase();
    if low.starts_with("~$")
        || low.starts_with(".~")
        || matches!(low.as_str(), "thumbs.db" | ".ds_store" | "desktop.ini")
    {
        return true;
    }
    NOISE_FILE_EXTS.contains(&ext)
}

fn is_parseable_ext(ext: &str) -> bool {
    PARSEABLE_DOC_EXTS.contains(&ext)
}

pub(crate) fn is_native_batch_ext(ext: &str) -> bool {
    NATIVE_BATCH_EXTS.contains(&ext)
}

fn is_container_dir(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    CONTAINER_DIR_NAMES.iter().any(|&c| low == c)
}

fn contains_any(hay_lc: &str, keywords: &[&str]) -> bool {
    keywords.iter().any(|kw| hay_lc.contains(kw))
}

fn strip_leading_dates_and_prefixes(raw: &str) -> String {
    let mut s = raw.trim().to_owned();
    loop {
        let before = s.clone();
        s = s.trim_start_matches([' ', '-', '_', '.', '·', '、', '—']).to_owned();
        // Strip leading bracketed tags like [2025] / 【专项】
        for (open, close) in [('【', '】'), ('[', ']'), ('（', '）'), ('(', ')')] {
            if s.starts_with(open)
                && let Some(end) = s.find(close)
            {
                let rest = s[end + close.len_utf8()..].trim();
                if rest.chars().count() >= 2 {
                    s = rest.to_owned();
                }
            }
        }
        // Strip leading 6-8 digit date stamps (20251120, 261203)
        let digit_prefix: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
        if (digit_prefix.len() == 8 || digit_prefix.len() == 6)
            && s[digit_prefix.len()..].trim().chars().count() >= 2
        {
            s = s[digit_prefix.len()..].trim().to_owned();
        }
        // Strip leading year + half/quarter phrases (2026年上半年, 2026年, 2025-11-)
        if digit_prefix.len() == 4 && (digit_prefix.starts_with("20") || digit_prefix.starts_with("19")) {
            let mut rest = &s[4..];
            for marker in ["年上半年", "年下半年", "年第一季度", "年第二季度", "年第三季度", "年第四季度", "年度", "年", "-", "_", "."] {
                if let Some(after) = rest.strip_prefix(marker) {
                    rest = after;
                    break;
                }
            }
            let trimmed_rest = rest.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '月' | '日' | '-' | '_' | ' '));
            if trimmed_rest.chars().count() >= 2 {
                s = trimmed_rest.to_owned();
            }
        }
        // Strip leading priority tokens like P0, P1, P2
        let upper_chars: Vec<char> = s.chars().take(2).collect();
        if upper_chars.len() == 2
            && matches!(upper_chars[0], 'P' | 'p')
            && upper_chars[1].is_ascii_digit()
        {
            let rest = s[2..].trim_start_matches(['-', '_', ' ', '.']);
            if rest.chars().count() >= 2 {
                s = rest.to_owned();
            }
        }
        if s == before {
            break;
        }
    }
    s
}

/// Normalizes a folder/topic name into a canonical merge key so scattered folders
/// like `调账专项`, `会议\调账专项`, `会议\20251120P1调账专项会议` or
/// `特殊复机分析`, `特殊复机稽核`, `业务运营数据经营分析\特殊复机分析` merge cleanly.
pub(crate) fn normalize_topic_key(raw: &str) -> String {
    let mut s = strip_leading_dates_and_prefixes(raw).to_lowercase();
    s = s
        .chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '-' | '_' | '·' | '（' | '）' | '(' | ')' | '【' | '】'))
        .collect();
    loop {
        let mut stripped = false;
        for &suf in TOPIC_SUFFIXES {
            if let Some(stem) = s.strip_suffix(suf)
                && stem.chars().count() >= 2
            {
                s = stem.to_owned();
                stripped = true;
                break;
            }
        }
        if !stripped {
            break;
        }
    }
    s
}

fn classify_file_importance(file_name: &str, rel_path: &str, ext: &str, is_large: bool, is_noise: bool) -> &'static str {
    if is_noise {
        return "low";
    }
    let hay = format!("{} {}", file_name, rel_path).to_lowercase();
    if contains_any(&hay, LOW_IMPORTANCE_KEYWORDS) {
        return "low";
    }
    if is_large && matches!(ext, "xlsx" | "xls" | "csv") {
        return "low";
    }
    if contains_any(&hay, HIGH_IMPORTANCE_KEYWORDS) {
        return "high";
    }
    if matches!(ext, "png" | "jpg" | "jpeg") {
        return "low";
    }
    "medium"
}

fn importance_rank(imp: &str) -> u8 {
    match imp {
        "high" => 0,
        "medium" => 1,
        _ => 2,
    }
}

pub(crate) fn importance_label_zh(imp: &str) -> &'static str {
    match imp {
        "high" => "高",
        "medium" => "中",
        _ => "低",
    }
}

pub(crate) fn sanitize_file_mtime_ms(raw_ms: i64, now: i64) -> Option<i64> {
    if raw_ms < MIN_VALID_WORK_MS || raw_ms > now.saturating_add(7 * 86_400_000) {
        return None;
    }
    Some(raw_ms.min(now))
}

fn shanghai_date_to_ms(year: i32, month: u32, day: u32, hour: u32) -> Option<i64> {
    if !(2000..=2099).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let d = NaiveDate::from_ymd_opt(year, month, day)?;
    let t = NaiveTime::from_hms_opt(hour, 0, 0)?;
    let dt = chrono_tz::Asia::Shanghai
        .from_local_datetime(&d.and_time(t))
        .earliest()?;
    Some(dt.to_utc().timestamp_millis())
}

pub(crate) fn shanghai_ymd_hm(ts_ms: i64) -> Option<(i32, u32, u32, String, String)> {
    if ts_ms < MIN_VALID_WORK_MS {
        return None;
    }
    let dt = chrono::DateTime::from_timestamp_millis(ts_ms)?
        .with_timezone(&chrono_tz::Asia::Shanghai);
    Some((
        dt.year(),
        dt.month(),
        dt.day(),
        dt.format("%Y-%m-%d").to_string(),
        dt.format("%H:%M").to_string(),
    ))
}

fn preceded_by_id_prefix(chars: &[char], digit_start: usize) -> bool {
    let mut end = digit_start;
    while end > 0 && matches!(chars[end - 1], ' ' | '-' | '_' | '.' | ':' | '：' | '/') {
        end -= 1;
    }
    if end == 0 {
        return false;
    }
    if chars[end - 1] == '#' {
        return true;
    }
    let tail_start = end.saturating_sub(2);
    let tail: String = chars[tail_start..end].iter().collect();
    if ["单号", "工单", "订单", "发票", "编号", "单", "号"]
        .iter()
        .any(|kw| tail.ends_with(kw))
    {
        return true;
    }
    if end >= 2 {
        let ascii_pair: String = chars[end - 2..end]
            .iter()
            .map(|c| c.to_ascii_lowercase())
            .collect();
        let left_boundary_ok = end == 2 || !chars[end - 3].is_ascii_alphabetic();
        if left_boundary_ok && matches!(ascii_pair.as_str(), "id" | "no" | "sn") {
            return true;
        }
    }
    false
}

/// Extracts an explicit calendar period/date hint from a filename or path
/// (e.g. `2026年3月`, `26年3月`, `2026-03-18`, `2026-03`, `202603`, `20251120`).
/// Returns the latest valid timestamp `<= now` found in `text`.
pub(crate) fn extract_explicit_period_ms(text: &str, now: i64) -> Option<i64> {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut best: Option<i64> = None;

    let mut consider = |year: i32, month: u32, day: u32| {
        if let Some(ms) = shanghai_date_to_ms(year, month, day, 12)
            && ms >= MIN_VALID_WORK_MS
            && ms <= now
        {
            best = Some(best.map_or(ms, |old| old.max(ms)));
        }
    };

    let parse_digits = |start: usize, max_len: usize| -> (u32, usize) {
        let mut val = 0u32;
        let mut cnt = 0usize;
        while start + cnt < len && cnt < max_len && chars[start + cnt].is_ascii_digit() {
            val = val * 10 + (chars[start + cnt] as u32 - '0' as u32);
            cnt += 1;
        }
        (val, cnt)
    };

    let mut i = 0usize;
    while i < len {
        if !chars[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        // Only start at the beginning of a digit run so mid-number substrings are ignored.
        if i > 0 && chars[i - 1].is_ascii_digit() {
            i += 1;
            continue;
        }
        let mut run_end = i;
        while run_end < len && chars[run_end].is_ascii_digit() {
            run_end += 1;
        }
        let run_len = run_end - i;

        if run_len == 8 {
            // YYYYMMDD
            let (y, _) = parse_digits(i, 4);
            let (m, _) = parse_digits(i + 4, 2);
            let (d, _) = parse_digits(i + 6, 2);
            if (2000..=2099).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d) {
                consider(y as i32, m, d);
            }
            i = run_end;
            continue;
        }
        if run_len == 6 {
            // YYYYMM (e.g. 202603), ignoring document/ticket/invoice IDs like 工单202401 / SN-202503.
            if !preceded_by_id_prefix(&chars, i) {
                let (y, _) = parse_digits(i, 4);
                let (m, _) = parse_digits(i + 4, 2);
                if (2000..=2099).contains(&y) && (1..=12).contains(&m) {
                    consider(y as i32, m, 15);
                }
            }
            i = run_end;
            continue;
        }
        if run_len == 4 {
            let (y, _) = parse_digits(i, 4);
            if (2000..=2099).contains(&y) && run_end < len {
                let sep = chars[run_end];
                if sep == '年' {
                    let (m, m_len) = parse_digits(run_end + 1, 2);
                    if m_len > 0
                        && (1..=12).contains(&m)
                        && run_end + 1 + m_len < len
                        && chars[run_end + 1 + m_len] == '月'
                    {
                        let after_m = run_end + 1 + m_len + 1;
                        let (d, d_len) = parse_digits(after_m, 2);
                        if d_len > 0
                            && (1..=31).contains(&d)
                            && after_m + d_len < len
                            && matches!(chars[after_m + d_len], '日' | '号')
                        {
                            consider(y as i32, m, d);
                        } else {
                            consider(y as i32, m, 15);
                        }
                    }
                } else if matches!(sep, '-' | '/' | '.' | '_') {
                    let m_start = run_end + 1;
                    let mut m_end = m_start;
                    while m_end < len && chars[m_end].is_ascii_digit() {
                        m_end += 1;
                    }
                    let m_len = m_end - m_start;
                    // Require a 2-digit month after `_` / `.` so version/sequence suffixes
                    // such as `v2024_1.docx` or `img_2025_2.png` are not misread as periods.
                    let min_m_len = if matches!(sep, '_' | '.') { 2 } else { 1 };
                    if (min_m_len..=2).contains(&m_len) {
                        let (m, _) = parse_digits(m_start, m_len);
                        if (1..=12).contains(&m) {
                            if m_end < len
                                && chars[m_end] == sep
                                && m_end + 1 < len
                                && chars[m_end + 1].is_ascii_digit()
                            {
                                let d_start = m_end + 1;
                                let mut d_end = d_start;
                                while d_end < len && chars[d_end].is_ascii_digit() {
                                    d_end += 1;
                                }
                                let d_len = d_end - d_start;
                                if (1..=2).contains(&d_len) {
                                    let (d, _) = parse_digits(d_start, d_len);
                                    if (1..=31).contains(&d) {
                                        consider(y as i32, m, d);
                                    }
                                }
                                i = d_end;
                                continue;
                            }
                            consider(y as i32, m, 15);
                        }
                    }
                }
            }
            i = run_end;
            continue;
        }
        if run_len == 2 && run_end < len && chars[run_end] == '年' {
            // 26年3月 -> 2026年3月 (only 20..=39 to avoid ambiguous numbers)
            let (yy, _) = parse_digits(i, 2);
            if (20..=39).contains(&yy) {
                let (m, m_len) = parse_digits(run_end + 1, 2);
                if m_len > 0
                    && (1..=12).contains(&m)
                    && run_end + 1 + m_len < len
                    && chars[run_end + 1 + m_len] == '月'
                {
                    let after_m = run_end + 1 + m_len + 1;
                    let (d, d_len) = parse_digits(after_m, 2);
                    if d_len > 0
                        && (1..=31).contains(&d)
                        && after_m + d_len < len
                        && matches!(chars[after_m + d_len], '日' | '号')
                    {
                        consider(2000 + yy as i32, m, d);
                    } else {
                        consider(2000 + yy as i32, m, 15);
                    }
                }
            }
        }
        i = run_end;
    }

    best
}

/// Deterministic rule to infer a file's real work timestamp:
/// 1. Prefer valid filesystem `modified_ms` (`2000-01-01..=now`).
/// 2. If a filename/path carries an explicit business period (e.g. `2026年3月` or `2026-03`)
///    that is strictly > 30 days older than a freshly-copied `modified_ms` (within 14 days of `now`),
///    prefer the explicit business date so copied/downloaded historical archives retain their real period.
/// 3. If `modified_ms` is absent, fall back to the explicit filename/path date hint.
pub(crate) fn effective_file_work_ms(
    modified_ms: Option<i64>,
    rel_path: &str,
    file_name: &str,
    now: i64,
) -> Option<i64> {
    let mtime = modified_ms.and_then(|m| sanitize_file_mtime_ms(m, now));
    // Fast path: when filesystem mtime is strictly older than the 14-day copy window,
    // real mtime always wins — skip filename/path char scanning completely!
    if let Some(m) = mtime
        && now.saturating_sub(m) > RECENT_COPY_WINDOW_MS
    {
        return Some(m);
    }
    let hint = extract_explicit_period_ms(file_name, now)
        .or_else(|| extract_explicit_period_ms(rel_path, now));
    match (mtime, hint) {
        (Some(m), Some(h)) => {
            if m.saturating_sub(h) > EXPLICIT_DATE_GAP_MS {
                Some(h)
            } else {
                Some(m)
            }
        }
        (Some(m), None) => Some(m),
        (None, Some(h)) => Some(h),
        (None, None) => None,
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct GroupTemporalStats {
    pub earliest_modified_ms: Option<i64>,
    pub latest_modified_ms: Option<i64>,
    pub anchor_work_ms: Option<i64>,
    pub dominant_period: Option<String>,
    pub dominant_ym_tag: Option<String>,
    pub dominant_zh_tag: Option<String>,
    pub is_historical: bool,
}

pub(crate) fn compute_group_temporal_stats(timestamps: &[i64], now: i64) -> GroupTemporalStats {
    let mut sorted: Vec<i64> = timestamps
        .iter()
        .copied()
        .filter_map(|t| sanitize_file_mtime_ms(t, now))
        .collect();
    if sorted.is_empty() {
        return GroupTemporalStats::default();
    }
    sorted.sort_unstable();
    let n = sorted.len();
    let earliest = sorted[0];
    let latest = sorted[n - 1];
    let median = sorted[n / 2];
    let p90 = sorted[((n - 1) * 90) / 100];

    let is_historical = now.saturating_sub(latest) > HISTORICAL_AGE_MS
        || (now.saturating_sub(median) > HISTORICAL_AGE_MS
            && now.saturating_sub(p90) > HISTORICAL_AGE_MS);
    let anchor = if is_historical && now.saturating_sub(latest) <= HISTORICAL_AGE_MS {
        p90
    } else {
        latest
    };

    let mut buckets: BTreeMap<(i32, u32), usize> = BTreeMap::new();
    for &t in &sorted {
        if let Some((y, m, _, _, _)) = shanghai_ymd_hm(t) {
            *buckets.entry((y, m)).or_default() += 1;
        }
    }
    let top_bucket = buckets
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then_with(|| a.0.cmp(b.0)))
        .map(|(&ym, &cnt)| (ym, cnt));

    let (dominant_period, dominant_ym_tag, dominant_zh_tag) =
        if let Some(((top_y, top_m), top_cnt)) = top_bucket
            && top_cnt * 100 >= n * 60
        {
            (
                Some(format!("{top_y}年{top_m}月")),
                Some(format!("{top_y:04}-{top_m:02}")),
                Some(format!("{top_y}年{top_m}月")),
            )
        } else if let (Some((ey, em, _, _, _)), Some((ly, lm, _, _, _))) =
            (shanghai_ymd_hm(earliest), shanghai_ymd_hm(anchor))
        {
            let span_months = (ly - ey) * 12 + (lm as i32 - em as i32);
            let period = if ey == ly && em == lm {
                format!("{ey}年{em}月")
            } else if span_months <= 6 {
                format!("{ey}年{em}月–{ly}年{lm}月")
            } else if ey == ly {
                format!("{ey}年")
            } else {
                format!("{ey}年–{ly}年")
            };
            (
                Some(period),
                Some(format!("{ly:04}-{lm:02}")),
                Some(format!("{ly}年{lm}月")),
            )
        } else {
            (None, None, None)
        };

    GroupTemporalStats {
        earliest_modified_ms: Some(earliest),
        latest_modified_ms: Some(latest),
        anchor_work_ms: Some(anchor),
        dominant_period,
        dominant_ym_tag,
        dominant_zh_tag,
        is_historical,
    }
}

struct WalkItem {
    abs_path: PathBuf,
    rel_components: Vec<String>,
    file_name: String,
    ext: String,
    size_bytes: u64,
    modified_ms: Option<i64>,
    in_noise_dir: bool,
}

struct WalkState {
    total_dirs: u32,
    skipped_noise_dirs: u32,
    skipped_noise_dir_paths: Vec<String>,
    skipped_unreadable: u32,
    truncated: bool,
    max_files: usize,
    items: Vec<WalkItem>,
}

fn walk_readonly(
    root: &Path,
    dir: &Path,
    rel_prefix: &[String],
    depth: usize,
    scan_now_ms: i64,
    state: &mut WalkState,
) {
    if depth > MAX_SCAN_DEPTH {
        return;
    }
    if state.items.len() >= state.max_files {
        state.truncated = true;
        return;
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => {
            state.skipped_unreadable = state.skipped_unreadable.saturating_add(1);
            return;
        }
    };
    let mut children: Vec<PathBuf> = Vec::new();
    for entry in entries {
        match entry {
            Ok(x) => children.push(x.path()),
            Err(_) => {
                state.skipped_unreadable = state.skipped_unreadable.saturating_add(1);
            }
        }
    }
    children.sort();
    for child in children {
        if state.items.len() >= state.max_files {
            state.truncated = true;
            break;
        }
        let meta = match std::fs::symlink_metadata(&child) {
            Ok(meta) => meta,
            Err(_) => {
                state.skipped_unreadable = state.skipped_unreadable.saturating_add(1);
                continue;
            }
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = child
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        if meta.is_dir() {
            state.total_dirs = state.total_dirs.saturating_add(1);
            let mut next_rel = rel_prefix.to_vec();
            next_rel.push(name.clone());
            // Never recurse into known engineering dependency / cache / VCS noise directories
            // (.venv, node_modules, .git, target, site-packages, __pycache__, .cache, etc.).
            if is_noise_dir_name(&name) {
                state.skipped_noise_dirs = state.skipped_noise_dirs.saturating_add(1);
                if state.skipped_noise_dir_paths.len() < MAX_SKIPPED_NOISE_DIR_SAMPLES {
                    state.skipped_noise_dir_paths.push(next_rel.join("\\"));
                }
                continue;
            }
            walk_readonly(root, &child, &next_rel, depth + 1, scan_now_ms, state);
        } else if meta.is_file() {
            let ext = child
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            let modified_ms = meta
                .modified()
                .ok()
                .map(|t| chrono::DateTime::<chrono::Utc>::from(t).timestamp_millis())
                .and_then(|ms| sanitize_file_mtime_ms(ms, scan_now_ms));
            let mut rel = rel_prefix.to_vec();
            rel.push(name.clone());
            state.items.push(WalkItem {
                abs_path: child,
                rel_components: rel,
                file_name: name,
                ext,
                size_bytes: meta.len(),
                modified_ms,
                in_noise_dir: false,
            });
        }
    }
}

/// Pure READ-ONLY recursive triage engine (`< 3s` on 5,000+ files / 9+ GB).
/// Never reads file bytes and never writes/modifies anything inside `folder_path`.
pub(crate) fn analyze_folder_readonly(
    folder_path: &Path,
    large_file_threshold_mb: Option<u64>,
) -> Result<StoredFolderPlan, UiError> {
    analyze_folder_readonly_with_cap(folder_path, large_file_threshold_mb, MAX_SCAN_FILES)
}

fn analyze_folder_readonly_with_cap(
    folder_path: &Path,
    large_file_threshold_mb: Option<u64>,
    max_files: usize,
) -> Result<StoredFolderPlan, UiError> {
    let started = Instant::now();
    let scan_now_ms = now_ms();
    // Preserve `\\?\` verbatim path during Win32 traversal so nested >260-char paths work cleanly,
    // while stripping `\\?\` when formatting user-facing display strings and stored metadata.
    let verbatim_root = validate_local_directory_verbatim(folder_path)?;
    let display_root = strip_verbatim_prefix(&verbatim_root);
    let root_path_display = clean_display_path(&verbatim_root);
    let root_name = display_root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| root_path_display.clone());
    let threshold_mb = large_file_threshold_mb
        .unwrap_or(DEFAULT_LARGE_FILE_THRESHOLD_MB)
        .clamp(1, 102_400);
    let threshold_bytes = threshold_mb * 1024 * 1024;

    let mut walk = WalkState {
        total_dirs: 0,
        skipped_noise_dirs: 0,
        skipped_noise_dir_paths: Vec::new(),
        skipped_unreadable: 0,
        truncated: false,
        max_files: max_files.max(1),
        items: Vec::new(),
    };
    walk_readonly(
        &verbatim_root,
        &verbatim_root,
        &[],
        0,
        scan_now_ms,
        &mut walk,
    );
    let total_dirs = walk.total_dirs;
    let skipped_noise_dirs = walk.skipped_noise_dirs;
    let skipped_noise_dir_paths = walk.skipped_noise_dir_paths;
    let skipped_unreadable = walk.skipped_unreadable;
    let scan_truncated = walk.truncated;
    let raw_items = walk.items;
    if skipped_unreadable > 0 || scan_truncated {
        eprintln!(
            "folder_organizer: scan '{}' finished (files={}, skipped_noise_dirs={}, skipped_unreadable={}, truncated={})",
            root_path_display,
            raw_items.len(),
            skipped_noise_dirs,
            skipped_unreadable,
            scan_truncated
        );
    }

    // Phase 1: Bottom-up detection of code/workflow-script subtrees.
    // First detect depth-2 subtrees (e.g. `业务运营数据经营分析\月度经营PPT工作流`),
    // then evaluate depth-1 directories EXCLUDING already-quarantined depth-2 subtrees
    // so a Python workflow subfolder never poisons its parent business project!
    let mut d2_counts: BTreeMap<String, (u32, u32, u32)> = BTreeMap::new(); // (total, code_like, pure_docs)
    for item in &raw_items {
        let dir_depth = item.rel_components.len().saturating_sub(1);
        if dir_depth < 2 {
            continue;
        }
        let is_code_like = item.in_noise_dir
            || CODE_OR_DUMP_EXTS.contains(&item.ext.as_str())
            || is_noise_file_name(&item.file_name, &item.ext);
        let is_doc = !item.in_noise_dir
            && !is_noise_file_name(&item.file_name, &item.ext)
            && matches!(
                item.ext.as_str(),
                "md" | "markdown" | "txt" | "docx" | "doc" | "pptx" | "ppt" | "pdf" | "xlsx" | "xls"
            );
        let prefix = item.rel_components[..2].join("\\");
        let entry = d2_counts.entry(prefix).or_insert((0, 0, 0));
        entry.0 += 1;
        if is_code_like {
            entry.1 += 1;
        }
        if is_doc {
            entry.2 += 1;
        }
    }
    let mut noise_subtrees: BTreeSet<String> = d2_counts
        .into_iter()
        .filter(|(_, (total, code, docs))| {
            *total >= 10
                && ((*code as u64 * 100) > (*total as u64 * 80)
                    || ((*code as u64 * 100) > (*total as u64 * 60) && *docs < 10))
        })
        .map(|(prefix, _)| prefix)
        .collect();

    let mut d1_counts: BTreeMap<String, (u32, u32, u32)> = BTreeMap::new();
    for item in &raw_items {
        let dir_depth = item.rel_components.len().saturating_sub(1);
        if dir_depth < 1 {
            continue;
        }
        if dir_depth >= 2 && noise_subtrees.contains(&item.rel_components[..2].join("\\")) {
            continue;
        }
        let is_code_like = item.in_noise_dir
            || CODE_OR_DUMP_EXTS.contains(&item.ext.as_str())
            || is_noise_file_name(&item.file_name, &item.ext);
        let is_doc = !item.in_noise_dir
            && !is_noise_file_name(&item.file_name, &item.ext)
            && matches!(
                item.ext.as_str(),
                "md" | "markdown" | "txt" | "docx" | "doc" | "pptx" | "ppt" | "pdf" | "xlsx" | "xls"
            );
        let prefix = item.rel_components[0].clone();
        let entry = d1_counts.entry(prefix).or_insert((0, 0, 0));
        entry.0 += 1;
        if is_code_like {
            entry.1 += 1;
        }
        if is_doc {
            entry.2 += 1;
        }
    }
    for (prefix, (total, code, docs)) in d1_counts {
        if total >= 10
            && ((code as u64 * 100) > (total as u64 * 80)
                || ((code as u64 * 100) > (total as u64 * 60) && docs < 10))
        {
            noise_subtrees.insert(prefix);
        }
    }

    // Collect depth-1 non-container normalized keys so nested duplicate subdirs
    // (like `业务运营数据经营分析\公客新装小于1折分析`) peel out and merge cleanly!
    let mut depth1_keys: BTreeSet<String> = BTreeSet::new();
    for item in &raw_items {
        if item.rel_components.len() >= 2 {
            let d1 = &item.rel_components[0];
            if !is_noise_dir_name(d1) && !is_container_dir(d1) && !noise_subtrees.contains(d1) {
                let k = normalize_topic_key(d1);
                if k.chars().count() >= 2 {
                    depth1_keys.insert(k);
                }
            }
        }
    }

    // Phase 2: Classify each file and assign its raw topic path + canonical cluster key.
    struct GroupAccum {
        canonical_key: String,
        raw_paths: BTreeSet<String>,
        raw_labels: Vec<(String, bool)>, // (label, from_container)
        sub_topics: BTreeSet<String>,
        file_indices: Vec<usize>,
        parseable_count: u32,
        total_bytes: u64,
        large_file_count: u32,
        high_files: u32,
        low_files: u32,
        is_noise_group: bool,
        forced_category: Option<&'static str>,
    }

    let mut total_bytes = 0u64;
    let mut noise_files = 0u32;
    let mut noise_bytes = 0u64;
    let mut parseable_files = 0u32;
    let mut large_files: Vec<FolderLargeFileItem> = Vec::new();
    let mut scanned_files: Vec<ScannedFileRecord> = Vec::with_capacity(raw_items.len());
    let mut groups_map: BTreeMap<String, GroupAccum> = BTreeMap::new();

    for item in raw_items {
        total_bytes = total_bytes.saturating_add(item.size_bytes);
        let rel_path = item.rel_components.join("\\");
        let dir_depth = item.rel_components.len().saturating_sub(1);
        let d1_prefix = (dir_depth >= 1).then(|| item.rel_components[0].clone());
        let d2_prefix = (dir_depth >= 2).then(|| item.rel_components[..2].join("\\"));

        let in_code_subtree = d1_prefix
            .as_ref()
            .is_some_and(|p| noise_subtrees.contains(p))
            || d2_prefix
                .as_ref()
                .is_some_and(|p| noise_subtrees.contains(p));
        let is_data_dump = DATA_DUMP_EXTS.contains(&item.ext.as_str());
        let is_noise = item.in_noise_dir
            || in_code_subtree
            || is_noise_file_name(&item.file_name, &item.ext);
        let is_large = item.size_bytes >= threshold_bytes;
        let is_parseable = !is_noise
            && (is_parseable_ext(&item.ext)
                || (item.ext == "json" && item.size_bytes <= 10 * 1024 * 1024));

        if is_noise {
            noise_files += 1;
            noise_bytes = noise_bytes.saturating_add(item.size_bytes);
        }
        if is_parseable {
            parseable_files += 1;
        }

        // Determine raw topic path, display label, and canonical merge key.
        let (raw_topic_path, raw_topic_label, canonical_key, from_container, forced_category) =
            if is_noise {
                let path = d2_prefix
                    .filter(|p| noise_subtrees.contains(p))
                    .or_else(|| d1_prefix.clone())
                    .unwrap_or_else(|| "根目录缓存".into());
                let key = format!("__noise__:{path}");
                (path.clone(), path, key, false, Some("noise"))
            } else if dir_depth == 0 {
                // Loose root-level file!
                let low = item.file_name.to_lowercase();
                if contains_any(&low, UNRELATED_KEYWORDS) {
                    (
                        "根目录杂项".into(),
                        "根目录 · 辅助与杂项".into(),
                        "__root_unrelated__".into(),
                        false,
                        Some("unrelated"),
                    )
                } else if contains_any(&low, KNOWLEDGE_KEYWORDS) {
                    (
                        "根目录知识资料".into(),
                        "根目录 · 知识参考与模板".into(),
                        "__root_knowledge__".into(),
                        false,
                        Some("knowledge"),
                    )
                } else {
                    (
                        "根目录综合文档".into(),
                        "根目录 · 综合文档".into(),
                        "__root_ambiguous__".into(),
                        false,
                        Some("ambiguous"),
                    )
                }
            } else {
                let d1 = &item.rel_components[0];
                if dir_depth >= 2 && is_container_dir(d1) {
                    let d2 = &item.rel_components[1];
                    let raw_p = format!("{d1}\\{d2}");
                    let key = normalize_topic_key(d2);
                    let key = if key.is_empty() { d2.to_lowercase() } else { key };
                    (raw_p, d2.clone(), key, true, None)
                } else if dir_depth >= 2 {
                    let d2 = &item.rel_components[1];
                    let d1_lc = d1.to_lowercase();
                    let d1_is_knowledge = contains_any(&d1_lc, KNOWLEDGE_KEYWORDS);
                    let d1_key = normalize_topic_key(d1);
                    let d2_key = normalize_topic_key(d2);
                    if !d1_is_knowledge
                        && d2_key.chars().count() >= 2
                        && d2_key != d1_key
                        && depth1_keys.contains(&d2_key)
                    {
                        let raw_p = format!("{d1}\\{d2}");
                        (raw_p, d2.clone(), d2_key, true, None)
                    } else {
                        let key = if d1_key.is_empty() {
                            d1.to_lowercase()
                        } else {
                            d1_key
                        };
                        (d1.clone(), d1.clone(), key, false, None)
                    }
                } else {
                    let key = normalize_topic_key(d1);
                    let key = if key.is_empty() { d1.to_lowercase() } else { key };
                    (d1.clone(), d1.clone(), key, false, None)
                }
            };

        let group_id = format!("grp-{}", short_hash(&canonical_key));
        let importance = classify_file_importance(
            &item.file_name,
            &rel_path,
            &item.ext,
            is_large,
            is_noise,
        );
        let rel_lc = rel_path.to_lowercase();
        let is_meeting = rel_lc.contains("会议")
            || rel_lc.contains("例会")
            || rel_lc.contains("纪要")
            || rel_lc.contains("讨论会")
            || rel_lc.contains("通气会");

        if is_large {
            large_files.push(FolderLargeFileItem {
                rel_path: rel_path.clone(),
                file_name: item.file_name.clone(),
                size_bytes: item.size_bytes,
                ext: item.ext.clone(),
                parent_group: raw_topic_label.clone(),
                is_data_dump,
            });
        }

        let file_idx = scanned_files.len();
        scanned_files.push(ScannedFileRecord {
            abs_path: clean_display_path(&item.abs_path),
            rel_path,
            file_name: item.file_name,
            ext: item.ext,
            size_bytes: item.size_bytes,
            modified_ms: item.modified_ms,
            raw_topic_path: raw_topic_path.clone(),
            raw_topic_label: raw_topic_label.clone(),
            group_id: group_id.clone(),
            importance: importance.into(),
            is_noise,
            is_parseable,
            is_large,
            is_data_dump,
            is_meeting,
        });

        let acc = groups_map
            .entry(canonical_key.clone())
            .or_insert_with(|| GroupAccum {
                canonical_key: canonical_key.clone(),
                raw_paths: BTreeSet::new(),
                raw_labels: Vec::new(),
                sub_topics: BTreeSet::new(),
                file_indices: Vec::new(),
                parseable_count: 0,
                total_bytes: 0,
                large_file_count: 0,
                high_files: 0,
                low_files: 0,
                is_noise_group: is_noise,
                forced_category,
            });
        acc.raw_paths.insert(raw_topic_path);
        if !acc.raw_labels.iter().any(|(l, _)| l == &raw_topic_label) {
            acc.raw_labels.push((raw_topic_label, from_container));
        }
        if dir_depth >= 2 && !is_noise {
            let sub = &item.rel_components[1];
            if !is_noise_dir_name(sub) && acc.sub_topics.len() < 12 {
                acc.sub_topics.insert(sub.clone());
            }
        }
        acc.file_indices.push(file_idx);
        if is_parseable {
            acc.parseable_count += 1;
        }
        acc.total_bytes = acc.total_bytes.saturating_add(item.size_bytes);
        if is_large {
            acc.large_file_count += 1;
        }
        match importance {
            "high" => acc.high_files += 1,
            "low" => acc.low_files += 1,
            _ => {}
        }
    }

    large_files.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes));

    // Phase 3: Materialize FolderClusterGroup records with PARA classification & importance.
    let mut groups: Vec<FolderClusterGroup> = Vec::with_capacity(groups_map.len());
    let mut merged_group_count = 0u32;
    let mut all_non_noise_ts: Vec<i64> = Vec::new();

    for acc in groups_map.into_values() {
        let group_id = format!("grp-{}", short_hash(&acc.canonical_key));
        let canonical_name = pick_canonical_group_name(&acc.raw_labels);
        let merged_from: Vec<String> = if acc.raw_paths.len() > 1 {
            acc.raw_paths.into_iter().collect()
        } else {
            Vec::new()
        };
        if !merged_from.is_empty() && !acc.is_noise_group {
            merged_group_count += 1;
        }

        let name_lc = canonical_name.to_lowercase();
        let file_count = acc.file_indices.len() as u32;
        let (category, rationale) = if let Some(forced) = acc.forced_category {
            let reason = match forced {
                "noise" => "识别为工程代码/脚本/缓存或原始数据转储目录，自动隔离避免污染知识图谱".into(),
                "unrelated" => "识别为通讯录/示例/团建等非核心杂项资料".into(),
                "knowledge" => "根目录通用规范、手册或模板资料，归类为知识资料".into(),
                "ambiguous" => "根目录独立综合文档，建议确认归入知识库或挂入综合项目".into(),
                _ => "目录归类".into(),
            };
            (forced, reason)
        } else if contains_any(&name_lc, UNRELATED_KEYWORDS) {
            (
                "unrelated",
                "目录名称属于团建/素材/通讯录/临时杂项，默认排除出推进项目".into(),
            )
        } else if contains_any(&name_lc, KNOWLEDGE_KEYWORDS) {
            (
                "knowledge",
                "识别为通知、手册、知识库、培训或经验分享类参考资料".into(),
            )
        } else if file_count <= 3
            && merged_from.is_empty()
            && !contains_any(&name_lc, PROJECT_KEYWORDS)
        {
            (
                "ambiguous",
                "文件较少且目录命名未体现明确专项属性，交由用户确认归属".into(),
            )
        } else {
            let reason = if !merged_from.is_empty() {
                format!(
                    "识别为推进中专项/项目，并自动合并 {} 处跨目录同名或关联子目录",
                    merged_from.len()
                )
            } else {
                "识别为独立工作专项或业务推进主题".into()
            };
            ("project", reason)
        };

        let importance = if category == "noise" || category == "unrelated" {
            "low"
        } else if acc.high_files >= 2
            || contains_any(&name_lc, HIGH_IMPORTANCE_KEYWORDS)
            || (category == "project" && (acc.parseable_count >= 15 || !merged_from.is_empty()))
        {
            "high"
        } else if acc.parseable_count == 0
            || (acc.low_files * 100 >= file_count.max(1) * 75 && acc.high_files == 0)
        {
            "low"
        } else {
            "medium"
        };

        // Compute temporal footprint of this cluster from parseable files (fallback to all files).
        let mut group_work_ts: Vec<i64> = if acc.is_noise_group {
            Vec::new()
        } else {
            acc.file_indices
                .iter()
                .map(|&i| &scanned_files[i])
                .filter(|f| f.is_parseable)
                .filter_map(|f| {
                    effective_file_work_ms(f.modified_ms, &f.rel_path, &f.file_name, scan_now_ms)
                })
                .collect()
        };
        if !acc.is_noise_group {
            all_non_noise_ts.extend_from_slice(&group_work_ts);
            if group_work_ts.is_empty() {
                group_work_ts = acc
                    .file_indices
                    .iter()
                    .map(|&i| &scanned_files[i])
                    .filter_map(|f| {
                        effective_file_work_ms(
                            f.modified_ms,
                            &f.rel_path,
                            &f.file_name,
                            scan_now_ms,
                        )
                    })
                    .collect();
            }
        }
        let temporal = compute_group_temporal_stats(&group_work_ts, scan_now_ms);
        let rationale = if temporal.is_historical
            && let Some(ref period) = temporal.dominant_period
        {
            format!("{rationale}（主要工作时段：{period}，历史阶段资料）")
        } else {
            rationale
        };

        // Pick top sample files (prioritizing high -> medium -> low, readable names).
        let mut sorted_idx = acc.file_indices.clone();
        sorted_idx.sort_by(|&a, &b| {
            let fa = &scanned_files[a];
            let fb = &scanned_files[b];
            importance_rank(&fa.importance)
                .cmp(&importance_rank(&fb.importance))
                .then_with(|| fb.is_parseable.cmp(&fa.is_parseable))
                .then_with(|| fa.is_large.cmp(&fb.is_large))
                .then_with(|| fa.rel_path.cmp(&fb.rel_path))
        });
        let sample_files: Vec<String> = sorted_idx
            .iter()
            .take(5)
            .map(|&i| scanned_files[i].file_name.clone())
            .collect();

        let default_include = matches!(category, "project" | "knowledge" | "ambiguous");
        groups.push(FolderClusterGroup {
            id: group_id,
            canonical_name,
            category: category.into(),
            importance: importance.into(),
            file_count,
            parseable_count: acc.parseable_count,
            total_bytes: acc.total_bytes,
            large_file_count: acc.large_file_count,
            merged_from,
            sub_topics: acc.sub_topics.into_iter().take(10).collect(),
            sample_files,
            rationale,
            default_include,
            earliest_modified_ms: temporal.earliest_modified_ms,
            latest_modified_ms: temporal.latest_modified_ms,
            dominant_period: temporal.dominant_period,
            is_historical: temporal.is_historical,
        });
    }

    if skipped_noise_dirs > 0 {
        groups.push(FolderClusterGroup {
            id: format!("grp-{}", short_hash("__skipped_noise_dirs__")),
            canonical_name: format!("已跳过依赖与缓存目录（{} 处）", skipped_noise_dirs),
            category: "noise".into(),
            importance: "low".into(),
            file_count: skipped_noise_dirs,
            parseable_count: 0,
            total_bytes: 0,
            large_file_count: 0,
            merged_from: Vec::new(),
            sub_topics: Vec::new(),
            sample_files: skipped_noise_dir_paths.iter().take(5).cloned().collect(),
            rationale: "识别为 .venv / node_modules / .git / __pycache__ / target 等工程依赖与缓存目录，已直接跳过未递归扫描".into(),
            default_include: false,
            earliest_modified_ms: None,
            latest_modified_ms: None,
            dominant_period: None,
            is_historical: false,
        });
    }

    // Sort groups cleanly: project (high -> medium -> low) -> knowledge -> ambiguous -> unrelated -> noise.
    let cat_rank = |c: &str| match c {
        "project" => 0u8,
        "knowledge" => 1,
        "ambiguous" => 2,
        "unrelated" => 3,
        _ => 4,
    };
    groups.sort_by(|a, b| {
        cat_rank(&a.category)
            .cmp(&cat_rank(&b.category))
            .then_with(|| importance_rank(&a.importance).cmp(&importance_rank(&b.importance)))
            .then_with(|| b.parseable_count.cmp(&a.parseable_count))
            .then_with(|| a.canonical_name.cmp(&b.canonical_name))
    });

    // Phase 4: Build mandatory >= 2-option interactive clarification questions!
    let questions = build_clarification_questions(
        &groups,
        &large_files,
        threshold_mb,
        noise_files,
        noise_bytes,
        skipped_noise_dirs,
        &skipped_noise_dir_paths,
        parseable_files,
        merged_group_count,
    );

    let project_cnt = groups.iter().filter(|g| g.category == "project").count();
    let knowledge_cnt = groups.iter().filter(|g| g.category == "knowledge").count();
    let historical_group_cnt = groups
        .iter()
        .filter(|g| g.category != "noise" && g.is_historical)
        .count();
    let overall_temporal = compute_group_temporal_stats(&all_non_noise_ts, scan_now_ms);
    let period_suffix = match (&overall_temporal.dominant_period, historical_group_cnt) {
        (Some(period), h) if h > 0 => {
            format!("主要工作时段：{period}（含 {h} 个历史阶段分组，已自动建立时间关联）。")
        }
        (Some(period), _) => format!("主要工作时段：{period}。"),
        (None, h) if h > 0 => {
            format!("识别到 {h} 个历史阶段分组，将按文件实际修改时间建立时间关联。")
        }
        _ => String::new(),
    };
    let elapsed_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
    let noise_dir_note = if skipped_noise_dirs > 0 {
        format!("、直接跳过 {} 个工程依赖/缓存目录", skipped_noise_dirs)
    } else {
        String::new()
    };
    let mut extra_notes = String::new();
    if skipped_unreadable > 0 {
        extra_notes.push_str(&format!("另有 {} 处不可读条目已跳过。", skipped_unreadable));
    }
    if scan_truncated {
        extra_notes.push_str(&format!(
            "文件总数已达到单次扫描上限（{} 份），其余条目已自动截断以保障响应速度。",
            max_files
        ));
    }
    let reported_noise_files = noise_files.saturating_add(skipped_noise_dirs);

    let summary = format!(
        "目录「{}」体检完成（耗时 {} ms）：共扫描 {} 个目录、{} 个文件（{}），识别出 {} 个推进项目、{} 个知识资料集（跨目录归并 {} 组），自动隔离 {} 个程序/缓存/数据文件{}，发现 {} 个超 {} MB 大文件。{}{}",
        root_name,
        elapsed_ms,
        total_dirs,
        scanned_files.len(),
        format_size_mb(total_bytes),
        project_cnt,
        knowledge_cnt,
        merged_group_count,
        noise_files,
        noise_dir_note,
        large_files.len(),
        threshold_mb,
        period_suffix,
        extra_notes,
    );

    let plan = FolderImportPlan {
        plan_id: format!("fplan-{}", RunId::new()),
        root_path: root_path_display,
        root_name,
        large_file_threshold_mb: threshold_mb,
        scan_elapsed_ms: elapsed_ms,
        total_dirs,
        total_files: scanned_files.len() as u32,
        total_bytes,
        parseable_files,
        noise_files: reported_noise_files,
        noise_bytes,
        large_files,
        groups,
        merged_group_count,
        questions,
        summary,
    };

    Ok(StoredFolderPlan {
        plan,
        files: scanned_files,
        scan_truncated,
        skipped_noise_dirs,
        skipped_unreadable,
    })
}

fn pick_canonical_group_name(raw_labels: &[(String, bool)]) -> String {
    if raw_labels.is_empty() {
        return "未命名主题".into();
    }
    // Prefer non-container labels without leading date digits, then cleanest readable name.
    let mut ranked: Vec<(&str, u8, usize)> = raw_labels
        .iter()
        .map(|(label, from_container)| {
            let starts_digit = label.chars().next().is_some_and(|c| c.is_ascii_digit());
            let score = u8::from(*from_container) * 2 + u8::from(starts_digit);
            (label.as_str(), score, label.chars().count())
        })
        .collect();
    ranked.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| b.2.cmp(&a.2)));
    let best = ranked[0].0;
    let stripped = strip_leading_dates_and_prefixes(best);
    if stripped.chars().count() >= 2 && best.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        stripped
    } else {
        best.to_owned()
    }
}

#[allow(clippy::too_many_arguments)]
fn build_clarification_questions(
    groups: &[FolderClusterGroup],
    large_files: &[FolderLargeFileItem],
    threshold_mb: u64,
    noise_files: u32,
    noise_bytes: u64,
    skipped_noise_dirs: u32,
    skipped_noise_dir_paths: &[String],
    parseable_files: u32,
    merged_group_count: u32,
) -> Vec<ImportClarificationQuestion> {
    let mut questions = Vec::new();

    if !large_files.is_empty() {
        let examples: Vec<String> = large_files
            .iter()
            .take(5)
            .map(|f| format!("{}（{}）", f.rel_path, format_size_mb(f.size_bytes)))
            .collect();
        questions.push(ImportClarificationQuestion {
            id: "q_large_files".into(),
            kind: "large_files".into(),
            title: format!("发现 {} 个超过 {} MB 的超大文件，如何处理？", large_files.len(), threshold_mb),
            detail: "超大明细表、数据库或录音文件全文解析耗时且易占用空间，建议跳过或仅建立元数据索引卡片。".into(),
            examples,
            options: vec![
                FolderImportOption {
                    id: "skip_large".into(),
                    label: "跳过全部超大文件".into(),
                    description: "不导入也不建索引，保持主库轻量极速".into(),
                    recommended: true,
                },
                FolderImportOption {
                    id: "index_only_large".into(),
                    label: "仅建元数据索引卡，不全文解析".into(),
                    description: "在所属项目图谱下保留文件索引卡与路径，随时可查".into(),
                    recommended: false,
                },
                FolderImportOption {
                    id: "force_parse_large".into(),
                    label: "强制尝试导入解析".into(),
                    description: "将支持格式的大文件纳入后台解析队列（耗时较长）".into(),
                    recommended: false,
                },
            ],
        });
    }

    let unrelated_groups: Vec<&FolderClusterGroup> =
        groups.iter().filter(|g| g.category == "unrelated").collect();
    if noise_files > 0 || skipped_noise_dirs > 0 || !unrelated_groups.is_empty() {
        let mut examples: Vec<String> = unrelated_groups
            .iter()
            .take(3)
            .map(|g| format!("杂项目录：{}（{} 个文件）", g.canonical_name, g.file_count))
            .collect();
        if skipped_noise_dirs > 0 {
            let sample = skipped_noise_dir_paths
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join("、");
            examples.insert(
                0,
                format!("已直接跳过依赖/缓存目录：{} 处（{}）", skipped_noise_dirs, sample),
            );
        }
        if noise_files > 0 {
            examples.insert(
                0,
                format!(
                    "程序脚本/缓存/数据转储：{} 个文件（{}）",
                    noise_files,
                    format_size_mb(noise_bytes)
                ),
            );
        }
        questions.push(ImportClarificationQuestion {
            id: "q_noise_unrelated".into(),
            kind: "noise_unrelated".into(),
            title: "检测到程序缓存与非项目杂项资料，如何筛选？".into(),
            detail: "自动隔离 .py/.pyc/.duckdb/.parquet/.zip 等工程文件以及团建、通讯录、示例等杂项，防止污染工作知识图谱。".into(),
            examples,
            options: vec![
                FolderImportOption {
                    id: "exclude_all_noise".into(),
                    label: "自动排除程序缓存与无关杂项".into(),
                    description: "仅保留有价值的业务项目与知识资料（推荐）".into(),
                    recommended: true,
                },
                FolderImportOption {
                    id: "keep_unrelated_as_archive".into(),
                    label: "仅排除程序缓存，将团建/杂项单独存档".into(),
                    description: "工程缓存仍排除，杂项挂入独立存档分组不干扰主项目".into(),
                    recommended: false,
                },
                FolderImportOption {
                    id: "import_all".into(),
                    label: "全部保留导入".into(),
                    description: "将杂项与可解析文件全部纳入图谱与队列".into(),
                    recommended: false,
                },
            ],
        });
    }

    if merged_group_count > 0 {
        let examples: Vec<String> = groups
            .iter()
            .filter(|g| !g.merged_from.is_empty() && g.category != "noise")
            .take(5)
            .map(|g| format!("「{}」← 合并 {}", g.canonical_name, g.merged_from.join(" + ")))
            .collect();
        questions.push(ImportClarificationQuestion {
            id: "q_merge_duplicates".into(),
            kind: "merge_duplicates".into(),
            title: format!("发现 {} 组跨目录重复或关联专项，是否合并建模？", merged_group_count),
            detail: "将散落在根目录、会议/、分享/ 或嵌套子目录下的同一专项合并为统一项目主节点，子会议作为子节点挂载。".into(),
            examples,
            options: vec![
                FolderImportOption {
                    id: "merge_related".into(),
                    label: "自动合并重复/关联目录并挂载子会议".into(),
                    description: "消除重复项目节点，形成清晰的父子层级图谱（推荐）".into(),
                    recommended: true,
                },
                FolderImportOption {
                    id: "keep_separate".into(),
                    label: "按原目录各自独立建项".into(),
                    description: "严格保留原有目录结构，不做跨目录归并".into(),
                    recommended: false,
                },
            ],
        });
    }

    let ambiguous_groups: Vec<&FolderClusterGroup> =
        groups.iter().filter(|g| g.category == "ambiguous").collect();
    if !ambiguous_groups.is_empty() {
        let examples: Vec<String> = ambiguous_groups
            .iter()
            .take(5)
            .map(|g| {
                let sample = g.sample_files.iter().take(2).cloned().collect::<Vec<_>>().join("、");
                format!("{}（{} 个文件：{}）", g.canonical_name, g.file_count, sample)
            })
            .collect();
        questions.push(ImportClarificationQuestion {
            id: "q_ambiguous_items".into(),
            kind: "ambiguous_items".into(),
            title: format!("有 {} 处根目录综合文档或归属模糊项，如何归类？", ambiguous_groups.len()),
            detail: "这些文档或小型目录暂未明确归属某一业务专项，请选择统一归类方式。".into(),
            examples,
            options: vec![
                FolderImportOption {
                    id: "route_to_knowledge".into(),
                    label: "归入公共知识资料库".into(),
                    description: "作为团队参考资料挂在知识资料库节点下（推荐）".into(),
                    recommended: true,
                },
                FolderImportOption {
                    id: "create_umbrella_project".into(),
                    label: "新建「综合管理/根文档」项目统一挂载".into(),
                    description: "创建一个综合项目主节点集中管理这些综合材料".into(),
                    recommended: false,
                },
                FolderImportOption {
                    id: "skip_ambiguous".into(),
                    label: "暂不导入模糊项".into(),
                    description: "本次先跳过，后续可随时按需单独导入".into(),
                    recommended: false,
                },
            ],
        });
    }

    if parseable_files > 80 || questions.is_empty() {
        questions.push(ImportClarificationQuestion {
            id: "q_parse_scope".into(),
            kind: "parse_scope".into(),
            title: format!("共识别出 {} 份可解析业务文档，选择本次导入深度：", parseable_files),
            detail: "先按重要度优先解析核心方案、报告与纪要，可第一时间启用高质量问答与分层知识图谱。".into(),
            examples: vec![
                "高重要度：年度总结、分析报告、核心方案、管理办法、穿测/压降主文档".into(),
                "中重要度：会议纪要、汇报 PPT、工单与检查材料".into(),
            ],
            options: vec![
                FolderImportOption {
                    id: "priority_high_medium".into(),
                    label: "优先全文解析高/中重要度核心文档，其余建索引卡".into(),
                    description: "速度与完整度最佳平衡，高价值文档优先入库（推荐）".into(),
                    recommended: true,
                },
                FolderImportOption {
                    id: "parse_all_docs".into(),
                    label: "后台全量解析全部支持文档".into(),
                    description: "按高→中→低顺序排队解析全部入选文档".into(),
                    recommended: false,
                },
                FolderImportOption {
                    id: "structure_index_only".into(),
                    label: "先仅建立分层项目图谱与文件索引，按需再解析".into(),
                    description: "秒级完成项目分层图谱搭建，零后台解析开销".into(),
                    recommended: false,
                },
            ],
        });
    }

    questions
}

pub(crate) fn persist_folder_plan(kb: &KbStore, stored: &StoredFolderPlan) {
    if !kb.is_readable() {
        return;
    }
    let ts = now_ms();
    let plan_json = match serde_json::to_string(&stored.plan) {
        Ok(s) => s,
        Err(_) => return,
    };
    let files_json = match serde_json::to_string(&stored.files) {
        Ok(s) => s,
        Err(_) => return,
    };
    let _ = kb.commit_kbg("folder_plan_save", &stored.plan.plan_id, |tx| {
        tx.execute(
            "INSERT INTO kbg_folder_import_plans(plan_id,root_path,root_name,plan_json,files_json,status,created_at_ms,updated_at_ms)
             VALUES(?1,?2,?3,?4,?5,'analyzed',?6,?6)
             ON CONFLICT(plan_id) DO UPDATE SET plan_json=excluded.plan_json,files_json=excluded.files_json,updated_at_ms=excluded.updated_at_ms",
            rusqlite::params![
                stored.plan.plan_id,
                stored.plan.root_path,
                stored.plan.root_name,
                plan_json,
                files_json,
                ts,
            ],
        )?;
        Ok(serde_json::json!({"plan_id": stored.plan.plan_id}))
    });
}

pub(crate) fn load_folder_plan(
    state: &FolderOrganizerState,
    kb: &KbStore,
    plan_id: &str,
) -> Result<StoredFolderPlan, UiError> {
    if let Some(cached) = state.get(plan_id) {
        return Ok(cached);
    }
    let row = kb
        .storage_reader()
        .query(|db| {
            db.query_map(
                "SELECT plan_json, files_json FROM kbg_folder_import_plans WHERE plan_id=?1",
                [plan_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
        })
        .map_err(|_| error("folder_plan_unavailable", "暂时无法读取目录整理方案。"))?
        .into_iter()
        .next()
        .ok_or_else(|| {
            error(
                "folder_plan_not_found",
                "未找到对应的目录分析方案，请重新选择目录进行分析。",
            )
        })?;
    let plan: FolderImportPlan = serde_json::from_str(&row.0)
        .map_err(|_| error("folder_plan_invalid", "目录分析方案数据损坏，请重新分析。"))?;
    let files: Vec<ScannedFileRecord> = serde_json::from_str(&row.1)
        .map_err(|_| error("folder_plan_invalid", "目录文件列表数据损坏，请重新分析。"))?;
    let stored = StoredFolderPlan {
        plan,
        files,
        scan_truncated: false,
        skipped_noise_dirs: 0,
        skipped_unreadable: 0,
    };
    state.insert(stored.clone());
    Ok(stored)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_folder_plan(
    state: &FolderOrganizerState,
    profile: &Arc<LocalProfile>,
    kb: &Arc<KbStore>,
    batch_staging: &BatchStaging,
    imports: &Arc<DesktopImports>,
    plan_id: &str,
    answers: &BTreeMap<String, String>,
    group_overrides: Option<&[FolderGroupOverride]>,
    _session_id: Option<&str>,
) -> Result<FolderImportExecutionResult, UiError> {
    if !profile.memory_allowed(Stage::Persist) {
        return Err(error(
            "memory_disabled",
            "请先开启本机工作记忆，再执行目录整理与入库。",
        ));
    }
    let stored = load_folder_plan(state, kb, plan_id)?;
    let plan = &stored.plan;
    let ts = now_ms();

    let ans_large = answers
        .get("q_large_files")
        .map(String::as_str)
        .unwrap_or("skip_large");
    let ans_noise = answers
        .get("q_noise_unrelated")
        .map(String::as_str)
        .unwrap_or("exclude_all_noise");
    let ans_merge = answers
        .get("q_merge_duplicates")
        .map(String::as_str)
        .unwrap_or("merge_related");
    let ans_ambig = answers
        .get("q_ambiguous_items")
        .map(String::as_str)
        .unwrap_or("route_to_knowledge");
    let ans_scope = answers
        .get("q_parse_scope")
        .map(String::as_str)
        .unwrap_or("priority_high_medium");

    let overrides_map: BTreeMap<&str, &FolderGroupOverride> = group_overrides
        .unwrap_or(&[])
        .iter()
        .map(|o| (o.group_id.as_str(), o))
        .collect();

    // Effective group specifications (supports un-merging when `keep_separate` is chosen).
    struct EffectiveGroup {
        key: String,
        title: String,
        category: String,
        importance: String,
        merged_from: Vec<String>,
        sub_topics: Vec<String>,
        files: Vec<ScannedFileRecord>,
    }

    let mut files_by_group: BTreeMap<String, Vec<ScannedFileRecord>> = BTreeMap::new();
    for f in &stored.files {
        files_by_group
            .entry(f.group_id.clone())
            .or_default()
            .push(f.clone());
    }

    let mut effective_groups: Vec<EffectiveGroup> = Vec::new();
    let mut skipped_files = 0u32;

    for g in &plan.groups {
        let g_files = files_by_group.remove(&g.id).unwrap_or_default();
        let ov = overrides_map.get(g.id.as_str()).copied();
        let mut category = ov
            .and_then(|o| o.category.clone())
            .unwrap_or_else(|| g.category.clone());

        // Apply question answers to default inclusion & category routing.
        let mut include = match category.as_str() {
            "noise" => ans_noise == "import_all",
            "unrelated" => matches!(ans_noise, "keep_unrelated_as_archive" | "import_all"),
            "ambiguous" => match ans_ambig {
                "skip_ambiguous" => false,
                "route_to_knowledge" => {
                    category = "knowledge".into();
                    true
                }
                "create_umbrella_project" => {
                    category = "umbrella_project".into();
                    true
                }
                _ => true,
            },
            _ => true,
        };
        if let Some(explicit_inc) = ov.and_then(|o| o.include) {
            include = explicit_inc;
        }
        if !include {
            skipped_files = skipped_files.saturating_add(g_files.len() as u32);
            continue;
        }

        if ans_merge == "keep_separate" && g.merged_from.len() > 1 {
            let mut by_raw: BTreeMap<String, Vec<ScannedFileRecord>> = BTreeMap::new();
            for f in g_files {
                by_raw.entry(f.raw_topic_path.clone()).or_default().push(f);
            }
            for (raw_path, sub_files) in by_raw {
                effective_groups.push(EffectiveGroup {
                    key: format!("sep:{}::{}", plan.root_path, raw_path),
                    title: raw_path.replace('\\', " / "),
                    category: category.clone(),
                    importance: g.importance.clone(),
                    merged_from: Vec::new(),
                    sub_topics: Vec::new(),
                    files: sub_files,
                });
            }
        } else {
            effective_groups.push(EffectiveGroup {
                key: format!("{}::{}", plan.root_path, g.canonical_name),
                title: g.canonical_name.clone(),
                category,
                importance: g.importance.clone(),
                merged_from: g.merged_from.clone(),
                sub_topics: g.sub_topics.clone(),
                files: g_files,
            });
        }
    }

    // Consolidate any `umbrella_project` groups into one unified umbrella project node.
    let mut umbrella_files = Vec::new();
    let mut umbrella_sources = Vec::new();
    effective_groups.retain(|g| {
        if g.category == "umbrella_project" {
            umbrella_sources.push(g.title.clone());
            umbrella_files.extend(g.files.clone());
            false
        } else {
            true
        }
    });
    if !umbrella_files.is_empty() {
        effective_groups.push(EffectiveGroup {
            key: format!("{}::__umbrella_project__", plan.root_path),
            title: "综合管理/根文档".into(),
            category: "project".into(),
            importance: "medium".into(),
            merged_from: umbrella_sources,
            sub_topics: Vec::new(),
            files: umbrella_files,
        });
    }

    // Build idempotent Hierarchical Knowledge Graph directly in KbStore!
    let root_node_id = format!("kb-folder-root:{}", short_hash(&plan.root_path));
    let mut projects_created = 0u32;
    let mut knowledge_created = 0u32;
    let mut documents_linked = 0u32;
    let mut edges_created = 0u32;
    let mut indexed_large_files = 0u32;
    let mut hierarchy_preview: Vec<FolderHierarchyNodePreview> = Vec::new();
    let mut parse_candidates: Vec<ScannedFileRecord> = Vec::new();

    let proj_total = effective_groups
        .iter()
        .filter(|g| g.category == "project")
        .count();
    let know_total = effective_groups
        .iter()
        .filter(|g| g.category == "knowledge")
        .count();
    let all_included_ts: Vec<i64> = effective_groups
        .iter()
        .flat_map(|g| g.files.iter())
        .filter(|f| (!f.is_noise || ans_noise == "import_all") && (!f.is_large || ans_large != "skip_large"))
        .filter_map(|f| effective_file_work_ms(f.modified_ms, &f.rel_path, &f.file_name, ts))
        .collect();
    let root_temporal = compute_group_temporal_stats(&all_included_ts, ts);
    let root_work_ms = root_temporal.anchor_work_ms.unwrap_or(ts).min(ts);
    let root_created_ms = root_temporal
        .earliest_modified_ms
        .unwrap_or(root_work_ms)
        .min(root_work_ms);
    let mut root_tags = vec!["工作区".to_owned(), "目录导入".to_owned()];
    if root_temporal.is_historical {
        root_tags.push("历史阶段资料".to_owned());
    }
    if let Some(ref ym) = root_temporal.dominant_ym_tag {
        root_tags.push(ym.clone());
    }
    if let Some(ref zh) = root_temporal.dominant_zh_tag
        && !root_tags.contains(zh)
    {
        root_tags.push(zh.clone());
    }
    let root_period_note = match &root_temporal.dominant_period {
        Some(p) if root_temporal.is_historical => format!("主要工作时段：{p}（历史阶段）。"),
        Some(p) => format!("主要工作时段：{p}。"),
        None => String::new(),
    };
    upsert_idempotent_node(
        kb,
        StoredKbNode {
            id: root_node_id.clone(),
            kind: "topic".into(),
            title: plan.root_name.clone(),
            summary: format!(
                "工作区目录导入（{}）：涵盖 {} 个项目、{} 个知识资料集，总计 {} 份文件。{}",
                plan.root_path, proj_total, know_total, plan.total_files, root_period_note
            ),
            tags: root_tags,
            aliases: vec![plan.root_path.clone()],
            project_id: None,
            role: None,
            identity: None,
            verified: true,
            origin: "curated".into(),
            evidence_ids: Vec::new(),
            created_ms: root_created_ms,
            updated_ms: root_work_ms,
            deleted: false,
        },
    )?;

    let mut archive_hub_id: Option<String> = None;

    for eg in effective_groups {
        let is_archive = eg.category == "unrelated" || eg.category == "noise";
        let group_node_id_prefix = match eg.category.as_str() {
            "project" => "kb-folder-proj:",
            "knowledge" => "kb-folder-know:",
            _ => "kb-folder-misc:",
        };
        let default_group_node_id = format!("{group_node_id_prefix}{}", short_hash(&eg.key));
        let mut active_files = Vec::new();
        for f in eg.files {
            if f.is_noise && ans_noise != "import_all" {
                skipped_files += 1;
                continue;
            }
            if f.is_large && ans_large == "skip_large" {
                skipped_files += 1;
                continue;
            }
            active_files.push(f);
        }
        if active_files.is_empty() {
            continue;
        }

        // Compute real temporal footprint for this group from its active files.
        let mut group_ts: Vec<i64> = active_files
            .iter()
            .filter(|f| f.is_parseable)
            .filter_map(|f| effective_file_work_ms(f.modified_ms, &f.rel_path, &f.file_name, ts))
            .collect();
        if group_ts.is_empty() {
            group_ts = active_files
                .iter()
                .filter_map(|f| effective_file_work_ms(f.modified_ms, &f.rel_path, &f.file_name, ts))
                .collect();
        }
        let group_temporal = compute_group_temporal_stats(&group_ts, ts);
        let group_work_ms = group_temporal.anchor_work_ms.unwrap_or(ts).min(ts);
        let group_created_ms = group_temporal
            .earliest_modified_ms
            .unwrap_or(group_work_ms)
            .min(group_work_ms);

        let (node_kind, mut base_tags, parent_id, edge_rel, edge_label) = match eg.category.as_str() {
            "project" => {
                let mut tags = if group_temporal.is_historical {
                    vec![
                        "历史阶段项目".to_owned(),
                        "项目".to_owned(),
                        "历史阶段资料".to_owned(),
                    ]
                } else {
                    vec!["推进项目".to_owned(), "项目".to_owned()]
                };
                tags.push(format!("重要度:{}", importance_label_zh(&eg.importance)));
                tags.push("目录导入".to_owned());
                (
                    "project",
                    tags,
                    root_node_id.clone(),
                    "part_of",
                    "隶属于",
                )
            }
            "knowledge" => {
                let mut tags = vec![
                    "知识资料".to_owned(),
                    "参考规范".to_owned(),
                    format!("重要度:{}", importance_label_zh(&eg.importance)),
                    "目录导入".to_owned(),
                ];
                if group_temporal.is_historical {
                    tags.push("历史阶段资料".to_owned());
                }
                (
                    "topic",
                    tags,
                    root_node_id.clone(),
                    "part_of",
                    "隶属于",
                )
            }
            _ => {
                let hub = match &archive_hub_id {
                    Some(id) => id.clone(),
                    None => {
                        let hid = format!("kb-folder-arch:{}", short_hash(&plan.root_path));
                        upsert_idempotent_node(
                            kb,
                            StoredKbNode {
                                id: hid.clone(),
                                kind: "topic".into(),
                                title: format!("{} · 独立存档", plan.root_name),
                                summary: "用户选择保留存档的非核心杂项资料集合".into(),
                                tags: vec!["独立存档".into(), "目录导入".into()],
                                aliases: Vec::new(),
                                project_id: None,
                                role: None,
                                identity: None,
                                verified: true,
                                origin: "curated".into(),
                                evidence_ids: Vec::new(),
                                created_ms: root_created_ms,
                                updated_ms: root_work_ms,
                                deleted: false,
                            },
                        )?;
                        upsert_idempotent_edge(
                            kb,
                            &hid,
                            &root_node_id,
                            "archived_under",
                            "归档于",
                            root_work_ms,
                        )?;
                        edges_created += 1;
                        archive_hub_id = Some(hid.clone());
                        hid
                    }
                };
                let mut tags = vec!["独立存档".to_owned(), "目录导入".to_owned()];
                if group_temporal.is_historical {
                    tags.push("历史阶段资料".to_owned());
                }
                ("topic", tags, hub, "archived_under", "归档于")
            }
        };

        let group_node_id = if matches!(node_kind, "project" | "topic") {
            find_existing_active_kb_node_id(kb, node_kind, &eg.title)
                .filter(|id| id != &root_node_id && id != &parent_id)
                .unwrap_or(default_group_node_id)
        } else {
            default_group_node_id
        };

        if let Some(ref ym) = group_temporal.dominant_ym_tag
            && !base_tags.contains(ym)
        {
            base_tags.push(ym.clone());
        }
        if let Some(ref zh) = group_temporal.dominant_zh_tag
            && !base_tags.contains(zh)
        {
            base_tags.push(zh.clone());
        }
        if let Some(ref p) = group_temporal.dominant_period
            && !base_tags.contains(p)
        {
            base_tags.push(p.clone());
        }

        let parseable_in_group = active_files.iter().filter(|f| f.is_parseable).count();
        let mut summary_parts = vec![format!(
            "包含 {} 份文件（其中可解析业务文档 {} 份）",
            active_files.len(),
            parseable_in_group
        )];
        if let Some((_, _, _, ref anchor_date, _)) = shanghai_ymd_hm(group_work_ms)
            && group_temporal.anchor_work_ms.is_some()
        {
            let period_display = group_temporal
                .dominant_period
                .as_deref()
                .unwrap_or(anchor_date.as_str());
            if group_temporal.is_historical {
                summary_parts.push(format!(
                    "主要工作时间：{period_display}（最近修改 {anchor_date}，历史阶段）"
                ));
            } else {
                summary_parts.push(format!(
                    "主要工作时间：{period_display}（最近修改 {anchor_date}，近期活跃）"
                ));
            }
        }
        if !eg.merged_from.is_empty() {
            summary_parts.push(format!("跨目录合并来源：{}", eg.merged_from.join("、")));
        }
        if !eg.sub_topics.is_empty() {
            summary_parts.push(format!(
                "核心子目录：{}",
                eg.sub_topics.iter().take(6).cloned().collect::<Vec<_>>().join("、")
            ));
        }

        let group_summary = summary_parts.join("；");
        upsert_idempotent_node(
            kb,
            StoredKbNode {
                id: group_node_id.clone(),
                kind: node_kind.into(),
                title: eg.title.clone(),
                summary: group_summary.clone(),
                tags: base_tags.clone(),
                aliases: eg.merged_from.clone(),
                project_id: if node_kind == "project" {
                    Some(group_node_id.clone())
                } else {
                    None
                },
                role: None,
                identity: None,
                verified: true,
                origin: "curated".into(),
                evidence_ids: Vec::new(),
                created_ms: group_created_ms,
                updated_ms: group_work_ms,
                deleted: false,
            },
        )?;
        if node_kind == "project" {
            projects_created += 1;
        } else if !is_archive {
            knowledge_created += 1;
        }

        upsert_idempotent_edge(kb, &group_node_id, &parent_id, edge_rel, edge_label, group_work_ms)?;
        edges_created += 1;

        // Sort files inside this group: high -> medium -> low, parseable first, non-large first.
        active_files.sort_by(|a, b| {
            importance_rank(&a.importance)
                .cmp(&importance_rank(&b.importance))
                .then_with(|| b.is_parseable.cmp(&a.is_parseable))
                .then_with(|| a.is_large.cmp(&b.is_large))
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        });

        // Create representative child nodes (core docs/meetings + index-only large files).
        let mut child_titles = Vec::new();
        let mut normal_children = 0usize;
        for f in &active_files {
            let is_index_only_large = f.is_large && ans_large == "index_only_large";
            let create_child = is_index_only_large
                || (normal_children < MAX_REPRESENTATIVE_CHILDREN_PER_GROUP && f.is_parseable);
            if create_child {
                let doc_node_id = format!(
                    "kb-folder-doc:{}",
                    short_hash(&format!("{}::{}", plan.root_path, f.rel_path))
                );
                let doc_work_ms = effective_file_work_ms(f.modified_ms, &f.rel_path, &f.file_name, ts)
                    .unwrap_or(group_work_ms)
                    .min(ts);
                let doc_is_historical =
                    group_temporal.is_historical || ts.saturating_sub(doc_work_ms) > HISTORICAL_AGE_MS;
                let (child_kind, child_rel, child_rel_label) = if f.is_meeting {
                    ("event", "meeting_of", "项目会议")
                } else if eg.category == "knowledge" {
                    ("document", "reference_for", "参考资料")
                } else {
                    ("document", "belongs_to", "归属项目")
                };
                let mut tags = vec![
                    format!("重要度:{}", importance_label_zh(&f.importance)),
                    "目录导入".to_owned(),
                ];
                if doc_is_historical {
                    tags.push("历史阶段资料".into());
                }
                let doc_date_note = if let Some((dy, dm, _, ref ddate, _)) = shanghai_ymd_hm(doc_work_ms) {
                    let ym = format!("{dy:04}-{dm:02}");
                    let zh = format!("{dy}年{dm}月");
                    if !tags.contains(&ym) {
                        tags.push(ym);
                    }
                    if !tags.contains(&zh) {
                        tags.push(zh);
                    }
                    if doc_is_historical {
                        format!("；修改于 {ddate}，历史阶段")
                    } else {
                        format!("；修改于 {ddate}")
                    }
                } else {
                    String::new()
                };
                if is_index_only_large {
                    tags.push("仅索引".into());
                    tags.push("超大文件".into());
                    indexed_large_files += 1;
                } else {
                    normal_children += 1;
                }
                let doc_summary = if is_index_only_large {
                    format!(
                        "超大文件元数据索引卡（{}，{}）：{}{}",
                        format_size_mb(f.size_bytes),
                        f.ext,
                        f.rel_path,
                        doc_date_note
                    )
                } else {
                    format!(
                        "路径：{}（{}）{}",
                        f.rel_path,
                        format_size_mb(f.size_bytes),
                        doc_date_note
                    )
                };
                upsert_idempotent_node(
                    kb,
                    StoredKbNode {
                        id: doc_node_id.clone(),
                        kind: child_kind.into(),
                        title: f.file_name.clone(),
                        summary: doc_summary,
                        tags,
                        aliases: vec![f.rel_path.clone()],
                        project_id: if node_kind == "project" {
                            Some(group_node_id.clone())
                        } else {
                            None
                        },
                        role: None,
                        identity: None,
                        verified: true,
                        origin: "curated".into(),
                        evidence_ids: Vec::new(),
                        created_ms: doc_work_ms,
                        updated_ms: doc_work_ms,
                        deleted: false,
                    },
                )?;
                upsert_idempotent_edge(
                    kb,
                    &doc_node_id,
                    &group_node_id,
                    child_rel,
                    child_rel_label,
                    doc_work_ms,
                )?;
                documents_linked += 1;
                edges_created += 1;
                if child_titles.len() < 6 {
                    child_titles.push(f.file_name.clone());
                }
            }

            // Collect parse queue candidates according to `q_parse_scope` and `q_large_files`.
            let eligible_for_parse = ans_scope != "structure_index_only"
                && f.is_parseable
                && is_native_batch_ext(&f.ext)
                && (!f.is_large || ans_large == "force_parse_large")
                && (ans_scope == "parse_all_docs"
                    || matches!(f.importance.as_str(), "high" | "medium"));
            if eligible_for_parse {
                parse_candidates.push(f.clone());
            }
        }

        // Create an idempotent Timeline entry anchored to the group's REAL work date
        // so March 2026 imported folders sit accurately on March 2026 and never pollute Today.
        if !is_archive
            && let Some((_, _, _, occurred_date, occurred_time)) = shanghai_ymd_hm(group_work_ms)
        {
            let dedupe_key = format!("folder-import:{group_node_id}");
            let existing = kb.find_timeline_by_dedupe(&dedupe_key).ok().flatten();
            let entry_id = existing.as_ref().map(|e| e.id).unwrap_or_else(EntityId::new);
            let tl_title = if let Some(ref period) = group_temporal.dominant_period {
                format!("{}（{}）", eg.title, period)
            } else {
                eg.title.clone()
            };
            let mut tl_body = group_summary.clone();
            if !child_titles.is_empty() {
                tl_body.push_str(&format!("\n代表文档：{}", child_titles.join("、")));
            }
            let tl_entry = StoredTimelineEntry {
                id: entry_id,
                entry_type: if node_kind == "project" {
                    "work_event".into()
                } else {
                    "import_doc".into()
                },
                source_type: "import".into(),
                title: tl_title,
                body: tl_body,
                occurred_date,
                occurred_time,
                occurred_ms: group_work_ms,
                tags: base_tags,
                project_id: if node_kind == "project" {
                    Some(group_node_id.clone())
                } else {
                    None
                },
                person_ids: Vec::new(),
                todo_status: None,
                source_ref: None,
                extra_source_refs: Vec::new(),
                source_label: Some(format!("目录导入 · {}", plan.root_name)),
                dedupe_key: Some(dedupe_key),
                created_ms: existing
                    .as_ref()
                    .map(|e| e.created_ms.min(group_created_ms))
                    .unwrap_or(group_created_ms),
                updated_ms: group_work_ms,
                deleted: false,
            };
            let _ = kb.upsert_timeline_entry(&tl_entry);
        }

        hierarchy_preview.push(FolderHierarchyNodePreview {
            id: group_node_id,
            title: eg.title,
            kind: node_kind.into(),
            importance: eg.importance,
            file_count: active_files.len() as u32,
            merged_from: eg.merged_from,
            children: child_titles,
        });
    }

    // Order parse queue strictly: high -> medium -> low, then smaller docs first for fast initial recall!
    parse_candidates.sort_by(|a, b| {
        importance_rank(&a.importance)
            .cmp(&importance_rank(&b.importance))
            .then_with(|| a.size_bytes.cmp(&b.size_bytes))
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });

    let (max_files, max_bytes) = if ans_scope == "parse_all_docs" {
        (ALL_DOCS_BATCH_MAX_FILES, ALL_DOCS_BATCH_MAX_BYTES)
    } else {
        (PRIORITY_BATCH_MAX_FILES, PRIORITY_BATCH_MAX_BYTES)
    };
    let mut selected_paths: Vec<PathBuf> = Vec::new();
    let mut queued_bytes = 0u64;
    let mut queue_capped = false;
    for cand in &parse_candidates {
        // Respect individual native import size safety limits (~32 MiB per file unless forced).
        let per_file_cap = if ans_large == "force_parse_large" {
            max_bytes
        } else {
            32 * 1024 * 1024
        };
        if cand.size_bytes == 0 || cand.size_bytes > per_file_cap {
            continue;
        }
        if selected_paths.len() >= max_files || queued_bytes.saturating_add(cand.size_bytes) > max_bytes {
            queue_capped = true;
            break;
        }
        let pb = PathBuf::from(&cand.abs_path);
        if verbatim_fs_path(&pb).is_file() {
            queued_bytes = queued_bytes.saturating_add(cand.size_bytes);
            selected_paths.push(pb);
        }
    }

    let mut batch_id = None;
    let mut queued_for_parse = 0u32;
    if !selected_paths.is_empty() && imports.ready() {
        match FrozenBatch::from_files(&selected_paths) {
            Ok(frozen) if !frozen.preview.files.is_empty() => match batch_staging.stage(frozen) {
                Ok(staged) => {
                    let policy_epoch = profile
                        .policy()
                        .cache_stamp()
                        .map(|s| s.epochs.policy)
                        .unwrap_or(1);
                    match imports.adopt_batch(
                        batch_staging,
                        staged.id,
                        ImportUse::Background,
                        policy_epoch,
                    ) {
                        Ok(batch) => {
                            queued_for_parse = batch.items.len() as u32;
                            batch_id = Some(batch.id);
                        }
                        Err(err) => {
                            eprintln!(
                                "folder_organizer: adopt_batch failed (plan={}, staged={}): [{}] {}",
                                plan.plan_id, staged.id, err.code, err.message
                            );
                            let _ = batch_staging.discard(staged.id);
                        }
                    }
                }
                Err(err) => {
                    eprintln!(
                        "folder_organizer: batch_staging.stage failed (plan={}, files={}): [{}] {}",
                        plan.plan_id,
                        selected_paths.len(),
                        err.code,
                        err.message
                    );
                }
            },
            Ok(_) => {}
            Err(err) => {
                eprintln!(
                    "folder_organizer: FrozenBatch::from_files failed (plan={}, files={}): [{}] {}",
                    plan.plan_id,
                    selected_paths.len(),
                    err.code,
                    err.message
                );
            }
        }
    }

    // Mark plan executed in SQLite.
    let _ = kb.commit_kbg("folder_plan_executed", &plan.plan_id, |tx| {
        tx.execute(
            "UPDATE kbg_folder_import_plans SET status='executed', updated_at_ms=?2 WHERE plan_id=?1",
            rusqlite::params![plan.plan_id, ts],
        )?;
        Ok(serde_json::json!({"plan_id": plan.plan_id, "status": "executed"}))
    });

    let summary = format!(
        "目录「{}」整理完成：已构建 {} 个推进项目、{} 个知识资料集、关联 {} 个核心文档/索引卡与 {} 条层级边，跳过 {} 份无关或超大文件{}。",
        plan.root_name,
        projects_created,
        knowledge_created,
        documents_linked,
        edges_created,
        skipped_files,
        if queued_for_parse > 0 {
            format!("，已提交 {} 份高优先级文档进入后台解析队列", queued_for_parse)
        } else {
            String::new()
        }
    );

    Ok(FolderImportExecutionResult {
        plan_id: plan.plan_id.clone(),
        root_node_id,
        batch_id,
        projects_created,
        knowledge_created,
        documents_linked,
        edges_created,
        indexed_large_files,
        skipped_files,
        queued_for_parse,
        queue_capped,
        hierarchy_preview,
        summary,
    })
}

/// Finds an existing active, non-deleted, non-merged-away KB node matching
/// `(kind, normalize_canonical_title(title))`.
pub(crate) fn find_existing_active_kb_node_id(
    kb: &KbStore,
    kind: &str,
    title: &str,
) -> Option<String> {
    let target_norm = crate::desktop_root::kb_curation::normalize_canonical_title(title);
    if target_norm.is_empty() {
        return None;
    }
    let merges = kb.list_merges().unwrap_or_default();
    let overrides = kb.list_overrides().unwrap_or_default();
    let nodes = kb.list_nodes(false).ok()?;
    let mut best: Option<(u8, String)> = None;
    for node in nodes {
        if node.deleted {
            continue;
        }
        if KbStore::resolve_merge_target(&merges, &node.id) != node.id {
            continue;
        }
        let ov = overrides.get(&node.id);
        if ov.is_some_and(|o| o.deleted) {
            continue;
        }
        let effective_kind = ov.and_then(|o| o.kind.as_deref()).unwrap_or(&node.kind);
        if effective_kind != kind {
            continue;
        }
        let effective_title = ov
            .and_then(|o| o.title.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&node.title);
        if crate::desktop_root::kb_curation::normalize_canonical_title(effective_title)
            != target_norm
        {
            continue;
        }
        let rank: u8 = if node.origin == "manual" {
            0
        } else if node.id.starts_with("kb-folder-") {
            1
        } else if node.id.starts_with("kb-project:") || node.id.starts_with("kb-topic:") {
            2
        } else {
            3
        };
        if best
            .as_ref()
            .is_none_or(|(best_rank, best_id)| (rank, &node.id) < (*best_rank, best_id))
        {
            best = Some((rank, node.id));
        }
    }
    best.map(|(_, id)| id)
}

pub(crate) fn upsert_idempotent_node(kb: &KbStore, mut node: StoredKbNode) -> Result<(), UiError> {
    if let Ok(Some(existing)) = kb.get_node(&node.id)
        && !existing.deleted
    {
        if existing.created_ms >= MIN_VALID_WORK_MS && node.created_ms >= MIN_VALID_WORK_MS {
            node.created_ms = existing.created_ms.min(node.created_ms);
        } else {
            node.created_ms = existing.created_ms;
        }
        if existing.origin == "manual" {
            node.origin = existing.origin;
            if !existing.summary.trim().is_empty() {
                if node.summary.trim().is_empty()
                    || existing.summary.contains(node.summary.trim())
                {
                    node.summary = existing.summary;
                } else {
                    node.summary = format!("{}\n{}", existing.summary.trim(), node.summary.trim());
                }
            }
        } else if node.summary.trim().is_empty() && !existing.summary.trim().is_empty() {
            node.summary = existing.summary;
        }
        for t in existing.tags {
            if !node.tags.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
                node.tags.push(t);
            }
        }
        // Preserve any extra user aliases / evidence already attached.
        for a in existing.aliases {
            if !node.aliases.iter().any(|x| x.eq_ignore_ascii_case(&a)) {
                node.aliases.push(a);
            }
        }
        for ev in existing.evidence_ids {
            if !node.evidence_ids.contains(&ev) {
                node.evidence_ids.push(ev);
            }
        }
        if node.role.is_none() {
            node.role = existing.role;
        }
        if node.identity.is_none() {
            node.identity = existing.identity;
        }
        node.verified |= existing.verified;
    }
    kb.upsert_node(&node)
}

pub(crate) fn upsert_idempotent_edge(
    kb: &KbStore,
    from_id: &str,
    to_id: &str,
    relation: &str,
    relation_label: &str,
    ts: i64,
) -> Result<(), UiError> {
    let edge_id = format!(
        "kb-edge:folder:{}:{}:{}",
        short_hash(from_id),
        short_hash(to_id),
        relation
    );
    kb.upsert_edge(&StoredKbEdge {
        id: edge_id,
        from_id: from_id.to_owned(),
        to_id: to_id.to_owned(),
        relation: relation.to_owned(),
        relation_label: relation_label.to_owned(),
        note: Some("目录结构层级关系".into()),
        origin: "curated".into(),
        evidence_ids: Vec::new(),
        created_ms: ts,
        updated_ms: ts,
        deleted: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_root::DesktopRoot;
    use memoweave_desktop::{DesktopAction, DesktopCore, DesktopView, IpcRequest};

    fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        })
    }

    #[test]
    fn synthetic_folder_organizer_end_to_end_builds_idempotent_hierarchical_kg_and_filters_noise() {
        let workspace_dir = tempfile::tempdir().unwrap();
        let root_folder = workspace_dir.path().join("部门资料测试");
        std::fs::create_dir_all(root_folder.join("调账专项")).unwrap();
        std::fs::create_dir_all(root_folder.join("会议\\20251120P1调账专项会议")).unwrap();
        std::fs::create_dir_all(root_folder.join("业务运营数据经营分析\\公客新装小于1折分析")).unwrap();
        std::fs::create_dir_all(root_folder.join("业务运营数据经营分析\\月度经营PPT工作流\\__pycache__")).unwrap();
        std::fs::create_dir_all(root_folder.join("公客新装小于1折分析")).unwrap();
        std::fs::create_dir_all(root_folder.join("公务通知")).unwrap();
        std::fs::create_dir_all(root_folder.join("团建活动方案")).unwrap();
        std::fs::create_dir_all(root_folder.join("打标")).unwrap();

        // Real docs
        std::fs::write(root_folder.join("想法汇总.md"), "部门年度规划思路").unwrap();
        std::fs::write(root_folder.join("账务服务专区操作手册.md"), "标准操作流程指南").unwrap();
        std::fs::write(root_folder.join("调账专项\\调账优化方案.md"), "核心调账优化方案").unwrap();
        std::fs::write(root_folder.join("会议\\20251120P1调账专项会议\\会议纪要.md"), "P1调账专项会议纪要").unwrap();
        std::fs::write(root_folder.join("公客新装小于1折分析\\分析报告.md"), "公客新装小于1折分析报告").unwrap();
        std::fs::write(root_folder.join("业务运营数据经营分析\\公客新装小于1折分析\\复盘.md"), "嵌套重复目录复盘").unwrap();
        std::fs::write(root_folder.join("业务运营数据经营分析\\分析报告.md"), "月度经营分析总览").unwrap();
        std::fs::write(root_folder.join("公务通知\\管理办法通知.md"), "公司通信费管理办法").unwrap();
        std::fs::write(root_folder.join("团建活动方案\\团建路线.md"), "周末郊游团建安排").unwrap();
        std::fs::write(root_folder.join("打标\\说明.txt"), "临时打标说明").unwrap();

        // Noise / code workflow subtree (> 10 files, > 60% .py/.pyc)
        for i in 0..12 {
            std::fs::write(
                root_folder.join(format!("业务运营数据经营分析\\月度经营PPT工作流\\mod_{i}.py")),
                "print('hello')",
            )
            .unwrap();
            std::fs::write(
                root_folder.join(format!(
                    "业务运营数据经营分析\\月度经营PPT工作流\\__pycache__\\mod_{i}.cpython-312.pyc"
                )),
                b"\x00\x01\x02\x03",
            )
            .unwrap();
        }
        // Oversized file (> 1 MiB threshold in test)
        std::fs::write(
            root_folder.join("调账专项\\全量明细表.xlsx"),
            vec![b'X'; 1_200_000],
        )
        .unwrap();

        let profile_dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } =
            ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
        else {
            panic!()
        };
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        )
        .unwrap();

        // 1. Analyze folder
        let DesktopView::FolderImportPlan { plan } = ask(
            &root,
            DesktopAction::AnalyzeFolderForImport {
                path: root_folder.to_string_lossy().into_owned(),
                large_file_threshold_mb: Some(1),
            },
        )
        .unwrap()
        else {
            panic!("expected FolderImportPlan")
        };

        assert_eq!(plan.large_files.len(), 1);
        // 12 `.py` noise files + 1 skipped `__pycache__` noise directory (not recursed into!)
        assert!(plan.noise_files >= 13);
        assert!(
            plan.groups
                .iter()
                .any(|g| g.category == "noise" && g.canonical_name.contains("已跳过依赖与缓存目录")),
            "expected concise skipped-noise-dir summary group"
        );
        assert!(plan.merged_group_count >= 2);
        assert!(!plan.questions.is_empty());
        for q in &plan.questions {
            assert!(
                q.options.len() >= 2,
                "every clarification question MUST have >= 2 clickable options: {}",
                q.id
            );
        }
        assert!(plan.groups.iter().any(|g| g.category == "project" && g.merged_from.len() >= 2));
        assert!(plan.groups.iter().any(|g| g.category == "knowledge" && g.canonical_name.contains("公务通知")));
        assert!(plan.groups.iter().any(|g| g.category == "unrelated" && g.canonical_name.contains("团建")));
        assert!(plan.groups.iter().any(|g| g.category == "ambiguous"));

        // 2. Execute plan with user choices (index-only large file, exclude noise/unrelated, merge related, route ambiguous to knowledge)
        let mut answers = BTreeMap::new();
        answers.insert("q_large_files".into(), "index_only_large".into());
        answers.insert("q_noise_unrelated".into(), "exclude_all_noise".into());
        answers.insert("q_merge_duplicates".into(), "merge_related".into());
        answers.insert("q_ambiguous_items".into(), "route_to_knowledge".into());
        answers.insert("q_parse_scope".into(), "structure_index_only".into());

        let DesktopView::FolderImportExecuted { result: exec1 } = ask(
            &root,
            DesktopAction::ExecuteFolderImportPlan {
                plan_id: plan.plan_id.clone(),
                answers: answers.clone(),
                group_overrides: None,
                session_id: None,
            },
        )
        .unwrap()
        else {
            panic!("expected FolderImportExecuted")
        };

        assert!(exec1.projects_created >= 3);
        assert!(exec1.knowledge_created >= 2);
        assert!(exec1.documents_linked >= 5);
        assert!(exec1.edges_created >= 8);
        assert_eq!(exec1.indexed_large_files, 1);
        assert!(exec1.skipped_files >= 12);

        let kb = root.kb_store_for_test();
        let nodes1 = kb.list_nodes(false).unwrap();
        let edges1 = kb.list_edges(false).unwrap();
        assert!(nodes1.iter().any(|n| n.kind == "project" && n.title.contains("调账")));
        assert!(nodes1.iter().any(|n| n.kind == "document" && n.tags.iter().any(|t| t == "仅索引")));
        assert!(
            !nodes1.iter().any(|n| n.title.ends_with(".pyc")),
            "zero .pyc files may enter KG"
        );
        assert!(edges1.iter().any(|e| e.relation == "part_of"));
        assert!(edges1.iter().any(|e| e.relation == "belongs_to"));
        assert!(edges1.iter().any(|e| e.relation == "meeting_of"));

        // 3. Idempotency check: re-executing the exact same plan must NOT duplicate nodes or edges!
        let DesktopView::FolderImportExecuted { .. } = ask(
            &root,
            DesktopAction::ExecuteFolderImportPlan {
                plan_id: plan.plan_id.clone(),
                answers,
                group_overrides: None,
                session_id: None,
            },
        )
        .unwrap()
        else {
            panic!("expected FolderImportExecuted on re-run")
        };
        let nodes2 = kb.list_nodes(false).unwrap();
        let edges2 = kb.list_edges(false).unwrap();
        assert_eq!(nodes1.len(), nodes2.len(), "re-import must be idempotent for nodes");
        assert_eq!(edges1.len(), edges2.len(), "re-import must be idempotent for edges");
    }

    #[test]
    fn external_work_folder_readonly_triage_benchmark() {
        let Some(raw) = std::env::var_os("MEMOWEAVE_BENCH_FOLDER") else {
            return;
        };
        let real_path = Path::new(&raw);
        if !real_path.is_dir() {
            return;
        }
        let stored = analyze_folder_readonly(real_path, Some(100)).unwrap();
        let plan = &stored.plan;

        println!(
            "FOLDER_BENCH_REAL elapsed_ms={} dirs={} files={} total_gb={:.2} parseable={} noise={} large_100mb={} groups={} merged={} questions={}",
            plan.scan_elapsed_ms,
            plan.total_dirs,
            plan.total_files,
            plan.total_bytes as f64 / (1024.0 * 1024.0 * 1024.0),
            plan.parseable_files,
            plan.noise_files,
            plan.large_files.len(),
            plan.groups.len(),
            plan.merged_group_count,
            plan.questions.len(),
        );
        for g in &plan.groups {
            if !g.merged_from.is_empty() {
                println!(
                    "  MERGED [{}|{}] {} <- {:?}",
                    g.category, g.importance, g.canonical_name, g.merged_from
                );
            }
        }

        assert!(
            plan.scan_elapsed_ms < 5_000,
            "triage must finish in < 5s, took {} ms",
            plan.scan_elapsed_ms
        );
        assert!(
            plan.large_files.len() >= 6,
            "expected >= 6 >100MB files, got {}",
            plan.large_files.len()
        );
        assert!(
            plan.noise_files >= 1_500,
            "expected >= 1,500 noise/code/data-dump files filtered, got {}",
            plan.noise_files
        );

        let has_merge = |needle: &str| {
            plan.groups.iter().any(|g| {
                !g.merged_from.is_empty()
                    && (g.canonical_name.contains(needle)
                        || g.merged_from.iter().any(|p| p.contains(needle)))
            })
        };
        assert!(has_merge("公客新装小于1折"), "expected merge for 公客新装小于1折分析");
        assert!(has_merge("特殊复机"), "expected merge for 特殊复机");
        assert!(has_merge("调账专项"), "expected merge for 调账专项");
        assert!(has_merge("AI工具分享"), "expected merge for AI工具分享");

        assert!(
            plan.groups
                .iter()
                .any(|g| g.category == "knowledge" && g.canonical_name.contains("公务通知")),
            "expected 公务通知 classified as knowledge"
        );
        assert!(
            plan.groups
                .iter()
                .any(|g| g.category == "knowledge" && g.canonical_name.contains("知识库录入")),
            "expected 知识库录入 classified as knowledge"
        );
        assert!(
            plan.groups
                .iter()
                .any(|g| g.category == "unrelated" && g.canonical_name.contains("团建")),
            "expected 团建活动方案 classified as unrelated"
        );
        assert!(
            plan.groups
                .iter()
                .any(|g| g.category == "unrelated" && g.canonical_name.eq_ignore_ascii_case("figures")),
            "expected figures classified as unrelated"
        );
        assert!(
            plan.groups.iter().any(|g| g.category == "project"),
            "expected project groups"
        );
        assert!(plan.questions.len() >= 4);
        for q in &plan.questions {
            assert!(
                q.options.len() >= 2,
                "question {} must have >= 2 clickable options",
                q.id
            );
        }
    }

    fn set_file_mtime(path: &Path, year: i32, month: u32, day: u32, hour: u32) {
        let ms = shanghai_date_to_ms(year, month, day, hour).expect("valid shanghai date");
        let st = std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms as u64);
        let f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        f.set_modified(st).unwrap();
    }

    #[test]
    fn r53_folder_temporal_mtime_march_2026_anchors_kg_timeline_and_recency_retrieval() {
        let workspace_dir = tempfile::tempdir().unwrap();
        let root_folder = workspace_dir.path().join("运营工作归档");
        let mar_dir = root_folder.join("历史专项_调账清理");
        let p90_dir = root_folder.join("历史专项_退费稽核");
        let dec_dir = root_folder.join("活跃专项_织记V2发布");
        std::fs::create_dir_all(&mar_dir).unwrap();
        std::fs::create_dir_all(&p90_dir).unwrap();
        std::fs::create_dir_all(&dec_dir).unwrap();

        // 1. March 2026 project (5 files all modified in March 2026)
        let mar_dates = [(2026, 3, 8), (2026, 3, 14), (2026, 3, 19), (2026, 3, 25), (2026, 3, 28)];
        for (idx, (y, m, d)) in mar_dates.iter().enumerate() {
            let p = mar_dir.join(format!("调账清理方案_{idx}.md"));
            std::fs::write(&p, format!("2026年3月调账清理工作记录 {idx}")).unwrap();
            set_file_mtime(&p, *y, *m, *d, 14);
        }

        // 2. March 2026 project with 1 accidental touch today (4 files in March + 1 today -> still historical via p90!)
        for (idx, d) in [5u32, 11, 18, 24].iter().enumerate() {
            let p = p90_dir.join(format!("退费稽核报告_{idx}.md"));
            std::fs::write(&p, format!("3月退费稽核记录 {idx}")).unwrap();
            set_file_mtime(&p, 2026, 3, *d, 10);
        }
        let touched = p90_dir.join("退费稽核备注.md");
        std::fs::write(&touched, "偶发打开保存的备注").unwrap();

        // 3. Active recent project (3 files modified within last 5 days of current clock)
        let now_local = chrono::Utc::now().with_timezone(&chrono_tz::Asia::Shanghai);
        let recent_dt = now_local - chrono::Duration::days(3);
        for idx in 0..3 {
            let p = dec_dir.join(format!("织记V2发布清单_{idx}.md"));
            std::fs::write(&p, format!("近期织记V2发布冲刺方案 {idx}")).unwrap();
            set_file_mtime(&p, recent_dt.year(), recent_dt.month(), recent_dt.day(), 15);
        }

        // Verify filename explicit-date fallback when copied today
        let now_ts = now_ms();
        let copied_eff = effective_file_work_ms(
            Some(now_ts - 60_000),
            "归档\\2026年3月经营复盘.md",
            "2026年3月经营复盘.md",
            now_ts,
        )
        .expect("explicit filename period must resolve");
        let (cy, cm, _, _, _) = shanghai_ymd_hm(copied_eff).unwrap();
        assert_eq!((cy, cm), (2026, 3));

        // Analyze folder readonly
        let stored = analyze_folder_readonly(&root_folder, Some(100)).unwrap();
        let mar_grp = stored
            .plan
            .groups
            .iter()
            .find(|g| g.canonical_name == "历史专项_调账清理")
            .expect("march group present");
        assert_eq!(mar_grp.dominant_period.as_deref(), Some("2026年3月"));
        assert!(mar_grp.is_historical, "March 2026 folder must be historical");
        let mar_earliest = mar_grp.earliest_modified_ms.expect("earliest_modified_ms");
        let mar_latest = mar_grp.latest_modified_ms.expect("latest_modified_ms");
        assert_eq!(shanghai_ymd_hm(mar_earliest).unwrap().3, "2026-03-08");
        assert_eq!(shanghai_ymd_hm(mar_latest).unwrap().3, "2026-03-28");

        let p90_grp = stored
            .plan
            .groups
            .iter()
            .find(|g| g.canonical_name == "历史专项_退费稽核")
            .expect("p90 march group present");
        assert_eq!(p90_grp.dominant_period.as_deref(), Some("2026年3月"));
        assert!(
            p90_grp.is_historical,
            "1 accidental touch among 5 files must NOT make a March 2026 archive active"
        );

        let dec_grp = stored
            .plan
            .groups
            .iter()
            .find(|g| g.canonical_name == "活跃专项_织记V2发布")
            .expect("recent active group present");
        assert!(!dec_grp.is_historical, "recent folder must be active");
        assert!(
            stored.plan.summary.contains("主要工作时段")
                || stored.plan.summary.contains("历史阶段"),
            "plan summary must describe detected temporal period: {}",
            stored.plan.summary
        );

        // Execute folder import plan via DesktopRoot
        let profile_dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } =
            ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
        else {
            panic!()
        };
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        )
        .unwrap();

        let DesktopView::FolderImportPlan { plan } = ask(
            &root,
            DesktopAction::AnalyzeFolderForImport {
                path: root_folder.to_string_lossy().into_owned(),
                large_file_threshold_mb: Some(100),
            },
        )
        .unwrap()
        else {
            panic!()
        };

        let mut answers = BTreeMap::new();
        answers.insert("q_parse_scope".into(), "structure_index_only".into());
        let DesktopView::FolderImportExecuted { .. } = ask(
            &root,
            DesktopAction::ExecuteFolderImportPlan {
                plan_id: plan.plan_id.clone(),
                answers: answers.clone(),
                group_overrides: None,
                session_id: None,
            },
        )
        .unwrap()
        else {
            panic!()
        };

        let kb = root.kb_store_for_test();
        let nodes = kb.list_nodes(false).unwrap();
        let mar_node = nodes
            .iter()
            .find(|n| n.title == "历史专项_调账清理")
            .expect("march project node created");
        assert_eq!(
            shanghai_ymd_hm(mar_node.updated_ms).unwrap().3,
            "2026-03-28",
            "march project updated_ms must anchor to March 2026"
        );
        assert!(mar_node.tags.iter().any(|t| t == "2026-03"));
        assert!(mar_node.tags.iter().any(|t| t == "历史阶段资料"));
        assert!(mar_node.tags.iter().any(|t| t == "历史阶段项目"));
        assert!(!mar_node.tags.iter().any(|t| t == "推进项目"));
        assert!(mar_node.summary.contains("2026年3月") && mar_node.summary.contains("历史阶段"));

        let dec_node = nodes
            .iter()
            .find(|n| n.title == "活跃专项_织记V2发布")
            .expect("recent active project node created");
        assert!(dec_node.tags.iter().any(|t| t == "推进项目"));
        assert!(!dec_node.tags.iter().any(|t| t == "历史阶段资料"));

        // Verify Timeline entries anchored to March 2026 (NOT today!) and idempotent on re-run
        let tl1 = kb.list_timeline_entries(false).unwrap();
        let mar_tl = tl1
            .iter()
            .find(|e| e.title.contains("历史专项_调账清理"))
            .expect("march folder timeline entry must exist");
        assert!(
            mar_tl.occurred_date.starts_with("2026-03-"),
            "march timeline entry must sit on March 2026, got {}",
            mar_tl.occurred_date
        );
        let today_str = crate::kb_context::current_shanghai_date();
        assert_ne!(mar_tl.occurred_date, today_str, "March folder must never pollute Today");

        // Re-execute plan to verify timeline entry idempotency
        let DesktopView::FolderImportExecuted { .. } = ask(
            &root,
            DesktopAction::ExecuteFolderImportPlan {
                plan_id: plan.plan_id.clone(),
                answers,
                group_overrides: None,
                session_id: None,
            },
        )
        .unwrap()
        else {
            panic!()
        };
        let tl2 = kb.list_timeline_entries(false).unwrap();
        assert_eq!(tl1.len(), tl2.len(), "timeline entries must be idempotent on re-import");

        // Recency query: "近期正在推进哪些工作" MUST return recent active project AND EXCLUDE March 2026 projects!
        let rec_sub = crate::kb_context::query_kb_context(kb, "近期正在推进哪些工作", 2, 10, 24)
            .expect("recency query should return active recent project");
        assert!(
            rec_sub.nodes.iter().any(|n| n.title == "活跃专项_织记V2发布" && n.recency_status.as_deref() == Some("近期活跃")),
            "recent active project missing: {:?}",
            rec_sub.nodes.iter().map(|n| (&n.title, &n.work_date, &n.recency_status)).collect::<Vec<_>>()
        );
        assert!(
            !rec_sub.nodes.iter().any(|n| n.title == "历史专项_调账清理" || n.title == "历史专项_退费稽核"),
            "March 2026 historical projects MUST be excluded from recency query: {:?}",
            rec_sub.nodes.iter().map(|n| (&n.title, &n.work_date, &n.recency_status)).collect::<Vec<_>>()
        );

        // Explicit historical queries MUST still find March 2026 projects!
        for hist_q in ["2026年3月做了什么工作", "3月项目"] {
            let hist_sub = crate::kb_context::query_kb_context(kb, hist_q, 2, 10, 24)
                .unwrap_or_else(|| panic!("historical query '{hist_q}' should return March 2026 projects"));
            assert!(
                hist_sub.nodes.iter().any(|n| {
                    n.title == "历史专项_调账清理"
                        && n.work_date.as_deref().is_some_and(|d| d.starts_with("2026-03-"))
                        && n.recency_status.as_deref() == Some("历史阶段（2026年3月）")
                }),
                "historical query '{hist_q}' missed March 2026 project: {:?}",
                hist_sub.nodes.iter().map(|n| (&n.title, &n.work_date, &n.recency_status)).collect::<Vec<_>>()
            );
        }

        // Verify Retrieval Bridge `/v1/query_kg` and `/v1/search_memory` temporal grounding
        let bridge_cfg = root.build_app_control_retrieval_config();
        let (st_kg, _, kg_rec) = crate::kb_retrieval_bridge::run_query_kg(
            &bridge_cfg,
            r#"{"query":"近期正在推进哪些工作","hops":2,"limit":10}"#.as_bytes(),
            99,
        );
        assert_eq!(st_kg, 200);
        assert_eq!(kg_rec["current_date"].as_str(), Some(today_str.as_str()));
        assert!(
            kg_rec["temporal_guidance"]
                .as_str()
                .is_some_and(|g| g.contains(&today_str) && g.contains("历史导入资料"))
        );
        let kg_nodes = kg_rec["nodes"].as_array().unwrap();
        assert!(kg_nodes.iter().any(|n| n["title"] == "活跃专项_织记V2发布" && n["recency_status"] == "近期活跃"));
        assert!(!kg_nodes.iter().any(|n| n["title"] == "历史专项_调账清理"));

        let (st_mem, _, mem_rec) = crate::kb_retrieval_bridge::run_search_memory(
            &bridge_cfg,
            r#"{"query":"近期正在推进哪些工作","limit":8}"#.as_bytes(),
            99,
        );
        assert_eq!(st_mem, 200);
        assert_eq!(mem_rec["current_date"].as_str(), Some(today_str.as_str()));
        let mem_items = mem_rec["items"].as_array().unwrap();
        assert!(mem_items.iter().any(|i| i["label"].as_str().is_some_and(|l| l.contains("活跃专项_织记V2发布")) && i["recency_status"] == "近期活跃"));
        assert!(!mem_items.iter().any(|i| i["label"].as_str().is_some_and(|l| l.contains("历史专项_调账清理"))));

        // Verify ITEM-1 calm `待整理` backend copy has zero anxiety-inducing wording
        let detail = crate::desktop_audio_processing::AUDIO_PENDING_ORGANIZE_DETAIL;
        assert!(detail.contains("待整理"), "detail must use calm 待整理 wording: {detail}");
        assert!(detail.contains("空闲时自动完成转写与知识归档"), "detail must explain automatic trigger: {detail}");
        assert!(detail.contains("智能梳理"), "detail must mention manual trigger: {detail}");
        assert!(!detail.contains("整理未完成") && !detail.contains("处理未完成"));
    }

    #[test]
    fn r53_recency_query_with_only_historical_nodes_marks_historical_and_warns_guidance() {
        let workspace_dir = tempfile::tempdir().unwrap();
        let root_folder = workspace_dir.path().join("纯历史三月归档");
        let mar_dir = root_folder.join("三月专项_账务核对");
        std::fs::create_dir_all(&mar_dir).unwrap();
        for (idx, d) in [4u32, 12, 20].iter().enumerate() {
            let p = mar_dir.join(format!("核对报告_{idx}.md"));
            std::fs::write(&p, format!("2026年3月账务核对内容 {idx}")).unwrap();
            set_file_mtime(&p, 2026, 3, *d, 11);
        }

        let profile_dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } =
            ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
        else {
            panic!()
        };
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        )
        .unwrap();
        let DesktopView::FolderImportPlan { plan } = ask(
            &root,
            DesktopAction::AnalyzeFolderForImport {
                path: root_folder.to_string_lossy().into_owned(),
                large_file_threshold_mb: Some(100),
            },
        )
        .unwrap()
        else {
            panic!()
        };
        let mut answers = BTreeMap::new();
        answers.insert("q_parse_scope".into(), "structure_index_only".into());
        let _ = ask(
            &root,
            DesktopAction::ExecuteFolderImportPlan {
                plan_id: plan.plan_id,
                answers,
                group_overrides: None,
                session_id: None,
            },
        )
        .unwrap();

        let bridge_cfg = root.build_app_control_retrieval_config();
        let (st, _, resp) = crate::kb_retrieval_bridge::run_query_kg(
            &bridge_cfg,
            r#"{"query":"近期正在推进哪些工作","hops":2,"limit":10}"#.as_bytes(),
            99,
        );
        assert_eq!(st, 200);
        let guidance = resp["temporal_guidance"].as_str().unwrap_or("");
        assert!(
            guidance.contains("未检索到近 35 天内的活跃工作记录") && guidance.contains("切勿将历史导入资料"),
            "historical-only KB must explicitly warn model not to report historical work as recent: {guidance}"
        );
        let nodes = resp["nodes"].as_array().unwrap();
        assert!(!nodes.is_empty());
        assert!(
            nodes
                .iter()
                .all(|n| n["recency_status"].as_str().is_some_and(|s| s.contains("历史阶段"))),
            "all fallback nodes must be explicitly labeled 历史阶段: {nodes:?}"
        );
    }

    #[test]
    fn walk_readonly_skips_noise_dirs_without_recursing_and_enforces_file_cap() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("工程工作区");
        std::fs::create_dir_all(root.join("业务专项")).unwrap();
        std::fs::write(root.join("业务专项\\方案.md"), "核心业务方案").unwrap();

        // Populate multiple known noise directories with nested subdirs and many files.
        for noise_dir in [
            ".venv\\Lib\\site-packages\\pkg",
            "node_modules\\react\\cjs",
            ".git\\objects\\ab",
            "target\\debug\\deps",
            ".cache\\pip\\http",
        ] {
            let full = root.join(noise_dir);
            std::fs::create_dir_all(&full).unwrap();
            for i in 0..20 {
                std::fs::write(full.join(format!("junk_{i}.md")), "noise content").unwrap();
            }
        }

        let stored = analyze_folder_readonly(&root, Some(100)).unwrap();
        assert_eq!(
            stored.files.len(),
            1,
            "noise directories MUST NOT be recursed into: {:?}",
            stored.files.iter().map(|f| &f.rel_path).collect::<Vec<_>>()
        );
        assert_eq!(stored.skipped_noise_dirs, 5);
        assert_eq!(stored.plan.total_files, 1);
        assert_eq!(stored.plan.noise_files, 5);
        assert!(
            stored.plan.summary.contains("直接跳过 5 个工程依赖/缓存目录"),
            "summary should report skipped noise dirs cleanly: {}",
            stored.plan.summary
        );
        assert!(
            stored
                .plan
                .groups
                .iter()
                .any(|g| g.category == "noise" && g.file_count == 5)
        );

        // Enforce hard scanned-file ceiling cleanly without OOM or unbounded growth.
        let cap_root = tmp.path().join("大目录上限测试");
        let sub = cap_root.join("资料集");
        std::fs::create_dir_all(&sub).unwrap();
        for i in 0..40 {
            std::fs::write(sub.join(format!("doc_{i:03}.md")), format!("doc {i}")).unwrap();
        }
        let capped = analyze_folder_readonly_with_cap(&cap_root, Some(100), 15).unwrap();
        assert_eq!(capped.files.len(), 15);
        assert_eq!(capped.plan.total_files, 15);
        assert!(capped.scan_truncated);
        assert!(
            capped.plan.summary.contains("单次扫描上限"),
            "truncated summary should mention cap: {}",
            capped.plan.summary
        );
    }

    #[test]
    fn analyze_folder_readonly_handles_long_windows_paths_without_leaking_verbatim_prefix() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("长路径归档");
        let mut deep = root.join("核心专项");
        for i in 0..6 {
            deep.push(format!("层级目录_{i:02}_{}", "x".repeat(38)));
        }
        let deep_file = deep.join("超长路径会议纪要.md");
        assert!(
            deep_file.to_string_lossy().len() > 260,
            "expected >260 char path, got {}",
            deep_file.to_string_lossy().len()
        );
        std::fs::create_dir_all(verbatim_fs_path(&deep)).unwrap();
        std::fs::write(verbatim_fs_path(&deep_file), "超长路径正文内容").unwrap();

        let stored = analyze_folder_readonly(&root, Some(100)).unwrap();
        assert_eq!(stored.files.len(), 1, "deep >260-char file must be discovered");
        assert_eq!(stored.files[0].file_name, "超长路径会议纪要.md");
        assert!(
            !stored.plan.root_path.starts_with(r"\\?\"),
            "root_path must not leak verbatim prefix: {}",
            stored.plan.root_path
        );
        assert!(
            !stored.files[0].abs_path.starts_with(r"\\?\"),
            "abs_path must not leak verbatim prefix: {}",
            stored.files[0].abs_path
        );
    }

    #[test]
    fn extract_explicit_period_ms_rejects_version_suffixes_and_id_numbers_while_keeping_real_periods() {
        let now = shanghai_date_to_ms(2026, 12, 24, 12).unwrap();

        // Version/sequence suffixes with 1-digit numbers after `_` or `.` MUST NOT be treated as dates!
        for non_period in [
            "v2024_1.docx",
            "img_2025_2.png",
            "draft_2024.1.pdf",
            "report_2025_9.md",
            "工单202401.docx",
            "工单_202401.md",
            "单号202503.pdf",
            "单号:202503.pdf",
            "订单-202401.xlsx",
            "发票202503.pdf",
            "编号 202401.docx",
            "单202401.txt",
            "号202503.txt",
            "id202401.md",
            "ID_202401.docx",
            "no.202503.pdf",
            "SN-202503.xlsx",
            "#202401.md",
            "2024-12-99.md",
            "SN-2024-12-001.md",
        ] {
            assert_eq!(
                extract_explicit_period_ms(non_period, now),
                None,
                "expected no historical period for {non_period:?}"
            );
        }

        // Valid periods MUST still resolve accurately!
        for (name, expected_ym) in [
            ("2026年3月经营复盘.md", (2026, 3)),
            ("report_2024_03.docx", (2024, 3)),
            ("report_2024.03.docx", (2024, 3)),
            ("report_2024_03_18.docx", (2024, 3)),
            ("2025-11-20会议纪要.md", (2025, 11)),
            ("2024-3-8纪要.md", (2024, 3)),
            ("202403_月报.xlsx", (2024, 3)),
            ("valid_202401.md", (2024, 1)),
        ] {
            let ms = extract_explicit_period_ms(name, now)
                .unwrap_or_else(|| panic!("expected valid period for {name:?}"));
            let (y, m, _, _, _) = shanghai_ymd_hm(ms).unwrap();
            assert_eq!((y, m), expected_ym, "wrong period for {name:?}");
        }
    }
}

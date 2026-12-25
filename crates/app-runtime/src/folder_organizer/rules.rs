//! Folder organizer classification rules, constants, importance scoring, and topic normalization.
use sha2::{Digest, Sha256};

pub const DEFAULT_LARGE_FILE_THRESHOLD_MB: u64 = 100;
/// 2000-01-01T00:00:00Z — floor for real-world file/work timestamps.
pub(crate) const MIN_VALID_WORK_MS: i64 = 946_684_800_000;
pub(crate) const HISTORICAL_AGE_DAYS: i64 = 45;
pub(crate) const HISTORICAL_AGE_MS: i64 = HISTORICAL_AGE_DAYS * 86_400_000;
pub(super) const RECENT_COPY_WINDOW_MS: i64 = 14 * 86_400_000;
pub(super) const EXPLICIT_DATE_GAP_MS: i64 = 30 * 86_400_000;
pub(super) const MAX_SCAN_DEPTH: usize = 20;
pub(super) const MAX_SCAN_FILES: usize = 50_000;
pub(super) const MAX_SKIPPED_NOISE_DIR_SAMPLES: usize = 64;
pub(super) const MAX_PLAN_CACHE: usize = 8;
pub(super) const MAX_REPRESENTATIVE_CHILDREN_PER_GROUP: usize = 8;
pub(super) const PRIORITY_BATCH_MAX_FILES: usize = 200;
pub(super) const PRIORITY_BATCH_MAX_BYTES: u64 = 96 * 1024 * 1024;
pub(super) const ALL_DOCS_BATCH_MAX_FILES: usize = 400;
pub(super) const ALL_DOCS_BATCH_MAX_BYTES: u64 = 112 * 1024 * 1024;

pub(super) const NOISE_DIR_NAMES: &[&str] = &[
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

pub(super) const NOISE_FILE_EXTS: &[&str] = &[
    "pyc", "pyo", "h", "hpp", "c", "cc", "cpp", "pxd", "pxi", "obj", "o", "dll", "exe", "so",
    "pyd", "lib", "pdb", "duckdb", "wal", "parquet", "zip", "rar", "7z", "tar", "gz", "tgz",
    "bz2", "xz", "tmp", "bak", "log", "bat", "ps1", "sh", "cmd", "msi", "lnk", "db", "db-wal",
    "db-shm", "sqlite", "bin", "dat", "wasm", "map", "lock", "whl", "egg", "ico", "ttf", "woff",
    "woff2", "eot", "svg", "css", "js", "ts", "tsx", "jsx", "py", "pyi", "rs", "go", "java",
    "class", "jar",
    // Office / editor / browser transient temp, swap, backup & partial-download artifacts
    "swp", "swo", "swn", "crdownload", "part", "partial", "download", "downloading", "wbk", "asd",
    "xlk", "orig", "rej", "lck", "lockfile",
];

pub(super) const DATA_DUMP_EXTS: &[&str] = &[
    "duckdb", "wal", "parquet", "zip", "rar", "7z", "tar", "gz", "tgz", "db", "sqlite", "bin",
    "dat",
];

pub(super) const CODE_OR_DUMP_EXTS: &[&str] = &[
    "py", "pyc", "pyo", "pyi", "h", "hpp", "c", "cpp", "pxd", "pxi", "js", "ts", "tsx", "jsx",
    "css", "ps1", "bat", "sh", "dll", "pyd", "exe", "so", "lib", "obj", "json", "parquet",
    "duckdb", "wal", "zip", "rar", "7z", "lock", "whl", "ttf", "woff", "woff2",
];

pub(super) const PARSEABLE_DOC_EXTS: &[&str] = &[
    "md", "markdown", "txt", "csv", "docx", "doc", "xlsx", "xls", "pptx", "ppt", "pdf", "png",
    "jpg", "jpeg", "wav", "mp3", "flac", "ogg", "m4a",
];

/// Formats directly importable by `SelectedImport` / `ImportWorkerClient`.
pub(super) const NATIVE_BATCH_EXTS: &[&str] = &[
    "md", "markdown", "txt", "csv", "docx", "xlsx", "pptx", "pdf", "png", "jpg", "jpeg", "wav",
    "mp3", "flac", "ogg",
];

pub(super) const CONTAINER_DIR_NAMES: &[&str] = &[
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

pub(super) const KNOWLEDGE_KEYWORDS: &[&str] = &[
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
    "标准",
    "口径",
    "白皮书",
    "学习",
    "课程",
    "faq",
    "sop",
    "wiki",
    "playbook",
    "policy",
    "guideline",
    "handbook",
    "template",
    "方法论",
    "参考",
];

pub(super) const UNRELATED_KEYWORDS: &[&str] = &[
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

/// Domain-general workstream & project cues spanning operations, engineering, product,
/// compliance, finance, and cross-functional initiatives (no narrow vertical bias).
pub(super) const PROJECT_KEYWORDS: &[&str] = &[
    "专项",
    "项目",
    "计划",
    "方案",
    "分析",
    "治理",
    "优化",
    "建设",
    "推进",
    "升级",
    "迁移",
    "上线",
    "交付",
    "研发",
    "重构",
    "调研",
    "评估",
    "评审",
    "复盘",
    "稽核",
    "审计",
    "检查",
    "合规",
    "风控",
    "运营",
    "经营",
    "营销",
    "推广",
    "采购",
    "合同",
    "招标",
    "需求",
    "工单",
    "梳理",
    "比对",
    "模型",
    "满意度",
    "客服",
    "投诉",
    "账务",
    "结算",
    "财务",
    "例会",
    "办公会",
    "工作流",
    "roadmap",
    "sprint",
    "release",
    "migration",
    "campaign",
    "audit",
    "review",
];

pub(super) const HIGH_IMPORTANCE_KEYWORDS: &[&str] = &[
    "年度",
    "季度",
    "总结",
    "方案",
    "方法论",
    "分析报告",
    "管理办法",
    "需求单",
    "总览",
    "汇报",
    "架构",
    "规划",
    "经营分析",
    "审计",
    "复盘",
    "最终",
    "终版",
    "完整版",
    "会议纪要",
    "操作手册",
    "roadmap",
    "rfc",
    "prd",
];

pub(super) const LOW_IMPORTANCE_KEYWORDS: &[&str] = &[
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

pub(super) const TOPIC_SUFFIXES: &[&str] = &[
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

pub(super) fn is_noise_dir_name(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    NOISE_DIR_NAMES.iter().any(|&n| low == n)
}

pub(super) const TRANSIENT_TEMP_EXTS: &[&str] = &[
    "tmp",
    "bak",
    "swp",
    "swo",
    "swn",
    "crdownload",
    "part",
    "partial",
    "download",
    "downloading",
    "wbk",
    "asd",
    "xlk",
    "orig",
    "rej",
    "lck",
    "lockfile",
];

/// Identifies transient Office/WPS/editor/browser/OS temp, lock, swap, backup &
/// partial-download files. These are quarantined individually (`is_noise = true`)
/// WITHOUT counting toward engineering code-subtree ratios so temp files in a real
/// business project folder can never cause the whole business folder to be quarantined.
pub(super) fn is_transient_temp_file_name(file_name: &str, ext: &str) -> bool {
    let low = file_name.to_ascii_lowercase();
    if low.starts_with("~$")
        || low.starts_with(".~")
        || low.starts_with(".#")
        || low.starts_with(".syncthing.")
        || (low.starts_with('#') && low.ends_with('#') && low.len() > 2)
        || low.ends_with('~')
        || low.contains(".tmp.")
        || (low.starts_with('~')
            && (low.starts_with("~wrl")
                || matches!(
                    ext,
                    "tmp"
                        | "doc"
                        | "docx"
                        | "xls"
                        | "xlsx"
                        | "ppt"
                        | "pptx"
                        | "wps"
                        | "et"
                        | "dps"
                        | "pdf"
                        | "md"
                        | "txt"
                )))
        || matches!(low.as_str(), "thumbs.db" | ".ds_store" | "desktop.ini")
    {
        return true;
    }
    TRANSIENT_TEMP_EXTS.contains(&ext)
}

pub(super) fn is_noise_file_name(file_name: &str, ext: &str) -> bool {
    is_transient_temp_file_name(file_name, ext) || NOISE_FILE_EXTS.contains(&ext)
}

pub(super) fn is_parseable_ext(ext: &str) -> bool {
    PARSEABLE_DOC_EXTS.contains(&ext)
}

pub(crate) fn is_native_batch_ext(ext: &str) -> bool {
    NATIVE_BATCH_EXTS.contains(&ext)
}

pub(super) fn is_container_dir(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    CONTAINER_DIR_NAMES.iter().any(|&c| low == c)
}

pub(super) fn contains_any(hay_lc: &str, keywords: &[&str]) -> bool {
    keywords.iter().any(|kw| hay_lc.contains(kw))
}

pub(super) fn strip_leading_dates_and_prefixes(raw: &str) -> String {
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
/// like `Q3账务治理专项`, `会议\Q3账务治理专项`, `会议\20251120P1Q3账务治理专项会议` or
/// `客户履约分析`, `客户履约稽核` merge cleanly.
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

pub(super) fn classify_file_importance(file_name: &str, rel_path: &str, ext: &str, is_large: bool, is_noise: bool) -> &'static str {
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

pub(super) fn importance_rank(imp: &str) -> u8 {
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


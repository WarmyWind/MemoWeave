//! Structured, human-readable import parse gap classification and hydration.
use crate::{DocumentUnit, ParseGap, RepresentationView, UnavailableReason};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const MAX_REASONS: usize = 16;
const MAX_DETAIL_CHARS: usize = 128;
const MAX_JOINED_DETAILS: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportGapReason {
    pub code: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub count: u64,
    pub severity: String,
}

impl ImportGapReason {
    pub fn ocr_partial(detail: Option<String>, count: u64) -> Self {
        Self {
            code: "ocr_partial".into(),
            label: "部分图片页 OCR 未完整识别".into(),
            detail: detail.and_then(|d| sanitize_detail(&d)),
            count: count.max(1),
            severity: "warning".into(),
        }
    }

    pub fn is_info(&self) -> bool {
        self.severity == "info"
    }
}

/// Returns true only when the import has actionable missing/unextracted content
/// rather than purely informational notes (such as Word external hyperlinks,
/// headers/footers, merged tables, or skipped tracked deletions when body text
/// was successfully extracted).
pub fn has_warning_gaps(units: u32, gaps: u32, gap_reasons: &[ImportGapReason]) -> bool {
    if gaps == 0 {
        return false;
    }
    if units == 0 {
        return true;
    }
    if gap_reasons.is_empty() {
        return true;
    }
    gap_reasons.iter().any(|r| !r.is_info())
}

fn sanitize_code(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return None;
    }
    if trimmed
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

fn sanitize_detail(raw: &str) -> Option<String> {
    let clean: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_DETAIL_CHARS)
        .collect();
    let clean = clean.trim();
    if clean.is_empty() {
        None
    } else {
        Some(clean.to_owned())
    }
}

fn catalog(code: &str) -> (&'static str, &'static str, u8) {
    // (label, severity, sort_rank)
    match code {
        "scanned_or_blank_pdf_page" => ("部分 PDF 页面为纯图或空白页", "warning", 10),
        "truncated_size_limit" => ("超出单文件长度上限已截断", "warning", 11),
        "pdf_xfa_form" => ("含 XFA 动态表单字段", "warning", 12),
        "ocr_partial" => ("部分图片页 OCR 未完整识别", "warning", 13),
        "audio_transcription_pending" => ("音频尚待转写或部分片段未识别", "warning", 14),
        "docx_header_footer" => ("跳过页眉/页脚/脚注，正文已提取", "info", 50),
        "docx_complex_table" => ("含合并单元格/复杂表格，已按纯文本提取", "info", 51),
        "docx_hidden_or_deleted" => ("跳过修订删除或隐藏内容", "info", 52),
        "docx_external_link" => ("含外部超链接（已保留文字）", "info", 53),
        "parse_pending" => ("部分内容尚待后续识别", "warning", 20),
        "source_expired" => ("部分内容已超过保留期限", "warning", 21),
        "source_deleted" => ("来源内容已被移除", "warning", 22),
        "source_excluded" => ("来源已被排除读取", "warning", 23),
        "parse_failed" => ("部分内容解析失败", "warning", 24),
        "unsupported_content" => ("含暂不支持解析的局部结构，其余正文已提取", "warning", 25),
        _ => ("含未完全解析的局部内容，其余正文已提取", "warning", 30),
    }
}

#[derive(Default)]
struct Bucket {
    count: u64,
    pages: BTreeSet<u32>,
    details: Vec<String>,
    seen_details: BTreeSet<String>,
}

impl Bucket {
    fn add(&mut self, page: Option<u32>, detail: Option<String>) {
        self.count = self.count.saturating_add(1);
        if let Some(p) = page
            && p > 0
        {
            self.pages.insert(p);
        }
        if let Some(d) = detail
            && let Some(clean) = sanitize_detail(&d)
            && self.seen_details.insert(clean.clone())
        {
            self.details.push(clean);
        }
    }

    fn into_reason(self, code: String) -> ImportGapReason {
        let (label, severity, _) = catalog(&code);
        let detail = if code == "scanned_or_blank_pdf_page" && !self.pages.is_empty() {
            let pages: Vec<u32> = self.pages.iter().copied().collect();
            if pages.len() == 1 {
                Some(format!("第 {} 页为纯图/空白页", pages[0]))
            } else if pages.len() <= MAX_JOINED_DETAILS {
                let joined = pages
                    .iter()
                    .map(|p| p.to_string())
                    .collect::<Vec<_>>()
                    .join("、");
                Some(format!("第 {joined} 页为纯图/空白页"))
            } else {
                let joined = pages
                    .iter()
                    .take(MAX_JOINED_DETAILS)
                    .map(|p| p.to_string())
                    .collect::<Vec<_>>()
                    .join("、");
                Some(format!("第 {joined} 页等共 {} 页为纯图/空白页", pages.len()))
            }
        } else if !self.details.is_empty() {
            let joined = if self.details.len() <= MAX_JOINED_DETAILS {
                self.details.join("、")
            } else {
                let head = self.details[..MAX_JOINED_DETAILS].join("、");
                format!("{head} 等 {} 项", self.details.len())
            };
            sanitize_detail(&joined)
        } else {
            None
        };
        ImportGapReason {
            code,
            label: label.into(),
            detail,
            count: self.count.max(1),
            severity: severity.into(),
        }
    }
}

fn infer_code_from_gap_fields(
    reason: &UnavailableReason,
    unit: Option<&DocumentUnit>,
    has_image: bool,
    has_audio: bool,
) -> (&'static str, Option<u32>) {
    if let Some(DocumentUnit::PdfPage { page_one_based }) = unit {
        return ("scanned_or_blank_pdf_page", Some(*page_one_based));
    }
    match reason {
        UnavailableReason::Pending => {
            if has_image {
                ("ocr_partial", None)
            } else if has_audio {
                ("audio_transcription_pending", None)
            } else {
                ("parse_pending", None)
            }
        }
        UnavailableReason::Unsupported => {
            if has_image {
                ("ocr_partial", None)
            } else {
                ("unsupported_content", None)
            }
        }
        UnavailableReason::Expired => ("source_expired", None),
        UnavailableReason::Deleted => ("source_deleted", None),
        UnavailableReason::Excluded => ("source_excluded", None),
        UnavailableReason::ParseFailed | UnavailableReason::Corrupt => ("parse_failed", None),
        _ => ("unsupported_content", None),
    }
}

fn finalize_buckets(buckets: BTreeMap<String, Bucket>) -> Vec<ImportGapReason> {
    let mut out: Vec<ImportGapReason> = buckets
        .into_iter()
        .map(|(code, bucket)| bucket.into_reason(code))
        .collect();
    out.sort_by(|a, b| {
        let (_, sev_a, rank_a) = catalog(&a.code);
        let (_, sev_b, rank_b) = catalog(&b.code);
        let prio_a = if sev_a == "info" { 1u8 } else { 0u8 };
        let prio_b = if sev_b == "info" { 1u8 } else { 0u8 };
        prio_a
            .cmp(&prio_b)
            .then_with(|| rank_a.cmp(&rank_b))
            .then_with(|| a.code.cmp(&b.code))
    });
    out.truncate(MAX_REASONS);
    out
}

/// Summarizes raw untrusted worker gap JSON objects alongside already-validated
/// `ParseGap` records into bounded, sanitized, deduplicated `ImportGapReason`s.
pub fn summarize_raw_gap_values(
    raw: &[Value],
    parsed: &[ParseGap],
    has_image: bool,
    has_audio: bool,
) -> Vec<ImportGapReason> {
    if parsed.is_empty() {
        return Vec::new();
    }
    let mut buckets: BTreeMap<String, Bucket> = BTreeMap::new();
    for (idx, gap) in parsed.iter().enumerate() {
        let raw_item = raw.get(idx);
        let raw_code = raw_item
            .and_then(|v| v.get("code"))
            .and_then(Value::as_str)
            .and_then(sanitize_code);
        let raw_detail = raw_item
            .and_then(|v| v.get("detail"))
            .and_then(Value::as_str)
            .and_then(sanitize_detail);
        let (inferred_code, page_num) =
            infer_code_from_gap_fields(&gap.reason, gap.unit.as_ref(), has_image, has_audio);
        let code = raw_code.unwrap_or_else(|| inferred_code.to_owned());
        let page = match &gap.unit {
            Some(DocumentUnit::PdfPage { page_one_based }) => Some(*page_one_based),
            _ => page_num,
        };
        buckets.entry(code).or_default().add(page, raw_detail);
    }
    finalize_buckets(buckets)
}

/// Extracts structured `ImportGapReason` entries from a persisted
/// `RepresentationView` — preferring persisted structured `ING.import` metadata
/// and falling back cleanly to `view.gaps` inspection for historical records
/// imported before structured gap codes existed.
pub fn extract_gap_reasons_from_view(view: &RepresentationView) -> Vec<ImportGapReason> {
    if view.gaps.is_empty() {
        return Vec::new();
    }
    let has_pending = view
        .gaps
        .iter()
        .any(|g| g.reason == UnavailableReason::Pending);
    if let Some(ext) = view
        .extensions
        .iter()
        .find(|e| e.namespace == "ING.import" && e.schema_version == 1)
        && let Some(raw_reasons) = ext
            .payload
            .get("metadata")
            .and_then(|m| m.get("gap_reasons"))
        && let Ok(mut persisted) = serde_json::from_value::<Vec<ImportGapReason>>(raw_reasons.clone())
    {
        if !has_pending {
            persisted.retain(|r| {
                !matches!(
                    r.code.as_str(),
                    "audio_transcription_pending" | "parse_pending"
                )
            });
        }
        if !persisted.is_empty() {
            persisted.truncate(MAX_REASONS);
            return persisted;
        }
    }
    let has_image = view.image_layout.is_some();
    let has_audio = view.audio_layout.is_some();
    let ocr_unavailable = view.extensions.iter().any(|e| {
        e.namespace == "ING.import"
            && e.payload["metadata"]["ocr_status"].as_str()
                == Some("local_recognition_unavailable")
    });
    let mut buckets: BTreeMap<String, Bucket> = BTreeMap::new();
    for gap in &view.gaps {
        let (code, page) =
            infer_code_from_gap_fields(&gap.reason, gap.unit.as_ref(), has_image, has_audio);
        let detail = if code == "ocr_partial" && ocr_unavailable {
            Some("本机图片 OCR 识别未完成".to_owned())
        } else if code == "ocr_partial" && gap.reason == UnavailableReason::Unsupported {
            Some("未识别出可提取文字".to_owned())
        } else {
            None
        };
        buckets
            .entry(code.to_owned())
            .or_default()
            .add(page, detail);
    }
    finalize_buckets(buckets)
}

#[cfg(test)]
mod tests {
    use super::*;
    use memoweave_domain::*;
    use serde_json::json;

    #[test]
    fn docx_info_only_gaps_do_not_trigger_warning_status_while_preserving_structured_reasons() {
        let raw = vec![
            json!({"unit": null, "audio_range": null, "reason": "unsupported", "code": "docx_external_link", "detail": "含 2 处外部超链接"}),
            json!({"unit": null, "audio_range": null, "reason": "unsupported", "code": "docx_header_footer", "detail": "页眉"}),
            json!({"unit": null, "audio_range": null, "reason": "unsupported", "code": "docx_header_footer", "detail": "页脚"}),
            json!({"unit": null, "audio_range": null, "reason": "unsupported", "code": "docx_complex_table", "detail": "第 1 个表格"}),
            json!({"unit": null, "audio_range": null, "reason": "unsupported", "code": "docx_complex_table", "detail": "第 1 个表格"}),
        ];
        let parsed: Vec<ParseGap> = raw
            .iter()
            .map(|v| serde_json::from_value(v.clone()).unwrap())
            .collect();
        let reasons = summarize_raw_gap_values(&raw, &parsed, false, false);
        assert_eq!(reasons.len(), 3);
        assert!(reasons.iter().all(|r| r.severity == "info"));
        assert!(!has_warning_gaps(12, parsed.len() as u32, &reasons));
        assert!(has_warning_gaps(0, parsed.len() as u32, &reasons));
        let hf = reasons.iter().find(|r| r.code == "docx_header_footer").unwrap();
        assert_eq!(hf.label, "跳过页眉/页脚/脚注，正文已提取");
        assert_eq!(hf.detail.as_deref(), Some("页眉、页脚"));
        assert_eq!(hf.count, 2);
        let tbl = reasons.iter().find(|r| r.code == "docx_complex_table").unwrap();
        assert_eq!(tbl.label, "含合并单元格/复杂表格，已按纯文本提取");
        assert_eq!(tbl.detail.as_deref(), Some("第 1 个表格"));
        assert_eq!(tbl.count, 2);
        let link = reasons.iter().find(|r| r.code == "docx_external_link").unwrap();
        assert_eq!(link.label, "含外部超链接（已保留文字）");
        assert_eq!(link.severity, "info");
    }

    #[test]
    fn scanned_pdf_pages_and_truncation_emit_warning_reasons_with_page_numbers() {
        let raw = vec![
            json!({"unit": {"kind": "pdf_page", "page_one_based": 3}, "audio_range": null, "reason": "unsupported", "code": "scanned_or_blank_pdf_page", "detail": "第 3 页"}),
            json!({"unit": {"kind": "pdf_page", "page_one_based": 7}, "audio_range": null, "reason": "unsupported", "code": "scanned_or_blank_pdf_page", "detail": "第 7 页"}),
            json!({"unit": null, "audio_range": null, "reason": "unsupported", "code": "truncated_size_limit", "detail": "第 4 个工作表起超出单文件长度上限"}),
        ];
        let parsed: Vec<ParseGap> = raw
            .iter()
            .map(|v| serde_json::from_value(v.clone()).unwrap())
            .collect();
        let reasons = summarize_raw_gap_values(&raw, &parsed, false, false);
        assert_eq!(reasons.len(), 2);
        assert!(has_warning_gaps(5, parsed.len() as u32, &reasons));
        assert_eq!(reasons[0].code, "scanned_or_blank_pdf_page");
        assert_eq!(reasons[0].detail.as_deref(), Some("第 3、7 页为纯图/空白页"));
        assert_eq!(reasons[0].count, 2);
        assert_eq!(reasons[0].severity, "warning");
        assert_eq!(reasons[1].code, "truncated_size_limit");
        assert_eq!(reasons[1].label, "超出单文件长度上限已截断");
        assert_eq!(reasons[1].severity, "warning");
    }

    #[test]
    fn historical_representation_view_without_gap_metadata_hydrates_clean_chinese_reasons() {
        let view = RepresentationView {
            source: SourceRef {
                device_id: DeviceId::new(),
                stream_id: StreamId::new(),
                sequence: 1,
            },
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 2,
            },
            units: vec![],
            gaps: vec![ParseGap {
                unit: Some(DocumentUnit::PdfPage { page_one_based: 3 }),
                audio_range: None,
                reason: UnavailableReason::Unsupported,
            }],
            audio_layout: None,
            image_layout: None,
            extensions: vec![],
        };
        let reasons = extract_gap_reasons_from_view(&view);
        assert_eq!(reasons.len(), 1);
        assert_eq!(reasons[0].code, "scanned_or_blank_pdf_page");
        assert_eq!(reasons[0].detail.as_deref(), Some("第 3 页为纯图/空白页"));
        assert_eq!(reasons[0].severity, "warning");
    }

    #[test]
    fn unknown_worker_gap_code_uses_clean_fallback_and_strips_control_chars() {
        let raw = vec![json!({
            "unit": null,
            "audio_range": null,
            "reason": "unsupported",
            "code": "custom_vendor_box",
            "detail": "局部图表\n\x07跳过"
        })];
        let parsed: Vec<ParseGap> = vec![serde_json::from_value(raw[0].clone()).unwrap()];
        let reasons = summarize_raw_gap_values(&raw, &parsed, false, false);
        assert_eq!(reasons.len(), 1);
        assert_eq!(reasons[0].code, "custom_vendor_box");
        assert_eq!(reasons[0].label, "含未完全解析的局部内容，其余正文已提取");
        assert_eq!(reasons[0].detail.as_deref(), Some("局部图表跳过"));
        assert_eq!(reasons[0].severity, "warning");
    }
}

//! Media enrichment keeps imported-file identity and exact original coordinates.
use crate::{importers::*, *};
use base64::{Engine, engine::general_purpose::STANDARD};
use memoweave_domain::{Epochs, JobId};
use memoweave_model_gateway::*;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};
use zeroize::Zeroizing;

fn bound(source: &SourceRecord, parsed: &ImportResult, processing_epochs: &Epochs) -> bool {
    parsed.source == source.source
        && parsed.input_revision == source.revision
        && parsed.epochs == *processing_epochs
        && parsed.use_scope == source.use_scope
        && parsed.content_sha256 == source.content_sha256
}

/// Uses the cancellable local adapter directly. No unrestricted provider or cloud fallback.
pub fn enrich_import_image(
    provider: &LocalProvider,
    source: &SourceRecord,
    raw: &[u8],
    parsed: &mut ImportResult,
    cancel: &AtomicBool,
    gate: &ImportCommitGate,
) -> Result<(), ImportError> {
    enrich_import_image_with_epochs(provider, source, &source.epochs, raw, parsed, cancel, gate)
}
pub(crate) fn enrich_import_image_with_epochs(
    provider: &LocalProvider,
    source: &SourceRecord,
    processing_epochs: &Epochs,
    raw: &[u8],
    parsed: &mut ImportResult,
    cancel: &AtomicBool,
    gate: &ImportCommitGate,
) -> Result<(), ImportError> {
    if !bound(source, parsed, processing_epochs)
        || provider.capability() != Capability::Ocr
        || raw.len() as u64 != source.content_bytes
        || format!("{:x}", Sha256::digest(raw)) != source.content_sha256
        || !parsed.units.is_empty()
    {
        return Err(ImportError::Invalid);
    }
    let layout = parsed.image_layout.as_ref().ok_or(ImportError::Invalid)?;
    let live = || !cancel.load(Ordering::Acquire) && gate(parsed.operation_id, source);
    if !live() {
        return Err(ImportError::Revoked);
    }
    let request = InferenceRequest {
        schema_version: 1,
        request_id: parsed.operation_id,
        capability: Capability::Ocr,
        model_identity: provider.model_identity().into(),
        input_revision: source.revision.clone(),
        source: source.source.clone(),
        epochs: processing_epochs.clone(),
        use_scope: source.use_scope.clone(),
        input: InferenceInput::Image {
            encoded_base64: STANDARD.encode(raw),
            mime_type: source.mime_type.clone(),
        },
    };
    let result = provider
        .infer_checked(&request, cancel, live)
        .map_err(|e| match e {
            InferenceError::Cancelled => ImportError::Revoked,
            _ => ImportError::ParseFailed("local_ocr_unavailable".into()),
        })?;
    if result.request_id != request.request_id
        || result.model_identity != request.model_identity
        || result.input_revision != request.input_revision
        || result.epochs != request.epochs
        || result.use_scope != request.use_scope
    {
        return Err(ImportError::Revoked);
    }
    let InferenceOutput::Ocr {
        lines,
        image_width,
        image_height,
    } = result.output
    else {
        return Err(ImportError::Invalid);
    };
    if image_width != layout.width || image_height != layout.height || lines.len() > 2000 {
        return Err(ImportError::Invalid);
    }
    let mut units = vec![];
    let mut boxes = vec![];
    for line in lines {
        if line.text.trim().is_empty() {
            continue;
        }
        if line.text.len() > 65536
            || !line.score.is_finite()
            || !(0.0..=1.0).contains(&line.score)
            || line.quadrilateral.iter().any(|p| {
                !p[0].is_finite()
                    || !p[1].is_finite()
                    || p[0] < 0.0
                    || p[1] < 0.0
                    || p[0] > image_width as f32
                    || p[1] > image_height as f32
            })
        {
            return Err(ImportError::Invalid);
        }
        let unit = DocumentUnit::OcrLine {
            line_zero_based: units.len() as u32,
        };
        boxes.push(json!({"unit":unit,"quadrilateral":line.quadrilateral,"score":line.score}));
        units.push(ParsedUnit {
            unit,
            text: line.text,
            audio_range: None,
        });
    }
    if units.iter().map(|u| u.text.len()).sum::<usize>() > 4 << 20 {
        return Err(ImportError::Invalid);
    }
    if cancel.load(Ordering::Acquire) || !gate(parsed.operation_id, source) {
        return Err(ImportError::Revoked);
    }
    let mut full_text = String::new();
    let mut spans = vec![];
    let mut chars = 0usize;
    for unit in &units {
        if !full_text.is_empty() {
            full_text.push('\n');
            chars += 1;
        }
        let start = chars;
        full_text.push_str(&unit.text);
        chars += unit.text.chars().count();
        spans.push(json!({"unit":unit.unit,"start_char":start,"end_char":chars}));
    }
    let projection = if full_text.is_empty()
        || units.iter().map(|u| u.text.len()).sum::<usize>() + full_text.len() > 4 << 20
    {
        serde_json::Value::Null
    } else {
        let sha256 = format!("{:x}", Sha256::digest(full_text.as_bytes()));
        units.push(ParsedUnit {
            unit: DocumentUnit::Text,
            text: full_text,
            audio_range: None,
        });
        json!({"schema_version":1,"unit":DocumentUnit::Text,"sha256":sha256,"line_spans":spans,"kind":"lossless_line_join"})
    };
    parsed
        .gaps
        .retain(|g| g.reason != UnavailableReason::Pending);
    if units.is_empty() {
        parsed.gaps.push(ParseGap {
            unit: None,
            audio_range: None,
            reason: UnavailableReason::Unsupported,
        });
        parsed.gap_reasons = vec![ImportGapReason::ocr_partial(
            Some("未识别出可提取文字".into()),
            1,
        )];
    } else {
        parsed
            .gap_reasons
            .retain(|r| r.code != "ocr_partial" && r.code != "parse_pending");
    }
    if let Some(obj) = parsed.metadata.as_object_mut() {
        if parsed.gap_reasons.is_empty() {
            obj.remove("gap_reasons");
        } else if let Ok(val) = serde_json::to_value(&parsed.gap_reasons) {
            obj.insert("gap_reasons".into(), val);
        }
    }
    parsed.units = units;
    parsed.metadata["ocr"] = json!({"model_identity":request.model_identity,"coordinates":"encoded_image_pixels","boxes":boxes,"processing_ms":result.processing_ms,"semantic_adoption":"unreviewed","text_projection":projection});
    Ok(())
}
/// Selects the exact complete text projection only after independently checking
/// every Unicode span against the original OCR lines. No model summary is used.
pub fn image_text_projection(
    view: &RepresentationView,
) -> Result<Option<&ParsedUnit>, ImportError> {
    let projection = if let Some(extension) = view
        .extensions
        .iter()
        .find(|e| e.namespace == "SCR.text_projection" && e.schema_version == 1)
    {
        &extension.payload
    } else if let Some(extension) = view
        .extensions
        .iter()
        .find(|e| e.namespace == "ING.import" && e.schema_version == 1)
    {
        &extension.payload["metadata"]["ocr"]["text_projection"]
    } else {
        return Ok(None);
    };
    if projection.is_null() {
        return Ok(None);
    }
    if projection["schema_version"] != 1
        || projection["kind"] != "lossless_line_join"
        || projection["unit"]
            != serde_json::to_value(DocumentUnit::Text).map_err(|_| ImportError::Invalid)?
    {
        return Err(ImportError::Invalid);
    }
    let full = view
        .units
        .iter()
        .filter(|u| u.unit == DocumentUnit::Text)
        .collect::<Vec<_>>();
    if full.len() != 1 {
        return Err(ImportError::Invalid);
    }
    let full = full[0];
    if projection["sha256"].as_str()
        != Some(format!("{:x}", Sha256::digest(full.text.as_bytes())).as_str())
    {
        return Err(ImportError::Invalid);
    }
    let lines = view
        .units
        .iter()
        .filter(|u| matches!(u.unit, DocumentUnit::OcrLine { .. }))
        .collect::<Vec<_>>();
    let spans = projection["line_spans"]
        .as_array()
        .ok_or(ImportError::Invalid)?;
    if spans.len() != lines.len() || lines.is_empty() {
        return Err(ImportError::Invalid);
    }
    let mut cursor = 0usize;
    for (index, (span, line)) in spans.iter().zip(&lines).enumerate() {
        if index > 0 {
            cursor += 1;
        }
        let end = cursor
            .checked_add(line.text.chars().count())
            .ok_or(ImportError::Invalid)?;
        if span["unit"] != serde_json::to_value(&line.unit).map_err(|_| ImportError::Invalid)?
            || span["start_char"].as_u64() != Some(cursor as u64)
            || span["end_char"].as_u64() != Some(end as u64)
        {
            return Err(ImportError::Invalid);
        }
        cursor = end;
    }
    if full.text
        != lines
            .iter()
            .map(|u| u.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    {
        return Err(ImportError::Invalid);
    }
    Ok(Some(full))
}

/// Reusable source-preserving decoder port for ASR, enrollment and playback.
/// Returned samples are always 16kHz mono, with an exact half-open evidence range.
pub fn decode_import_audio_segment(
    client: &ImportWorkerClient,
    source: &SourceRecord,
    raw: &[u8],
    evidence: &EvidenceRef,
    job: JobId,
    cancel: &AtomicBool,
    gate: &ImportCommitGate,
) -> Result<Zeroizing<Vec<f32>>, ImportError> {
    let EvidenceLocator::Audio {
        start_sample,
        end_sample,
        sample_rate: 16000,
        channel: 0,
    } = evidence.locator
    else {
        return Err(ImportError::Invalid);
    };
    if evidence.source != source.source
        || evidence.source_revision != source.revision
        || end_sample <= start_sample
        || end_sample - start_sample > 480000
        || cancel.load(Ordering::Acquire)
        || !gate(job, source)
    {
        return Err(ImportError::Revoked);
    }
    let pcm = if source.mime_type == "audio/x-pcm-f32le" {
        if !raw.len().is_multiple_of(4)
            || raw.len() as u64 != source.content_bytes
            || format!("{:x}", Sha256::digest(raw)) != source.content_sha256
        {
            return Err(ImportError::Invalid);
        }
        Zeroizing::new(
            raw.as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect::<Vec<_>>(),
        )
    } else {
        let format = match source.mime_type.as_str() {
            "audio/wav" | "audio/x-wav" | "audio/wave" => ImportFormat::Wav,
            "audio/mpeg" | "audio/mp3" => ImportFormat::Mp3,
            "audio/flac" | "audio/x-flac" => ImportFormat::Flac,
            "audio/ogg" | "audio/opus" => ImportFormat::OggOpus,
            _ => return Err(ImportError::Invalid),
        };
        client.parse(source, raw, format, job, cancel, gate)?.pcm
    };
    if end_sample > pcm.len() as u64 || pcm.iter().any(|v| !v.is_finite() || v.abs() > 2.0) {
        return Err(ImportError::Invalid);
    }
    let result = Zeroizing::new(pcm[start_sample as usize..end_sample as usize].to_vec());
    if cancel.load(Ordering::Acquire) || !gate(job, source) {
        return Err(ImportError::Revoked);
    }
    Ok(result)
}

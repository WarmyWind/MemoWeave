//! Pure validation/projection for explicit native re-admission of raw ASR.
//! This never grants source access, user confirmation or a new model operation.
use crate::*;
use memoweave_domain::SourceRef;
use memoweave_ingestion::*;
use sha2::{Digest, Sha256};

fn document(view: &RepresentationView) -> Result<TranscriptDocument, SpeechError> {
    let extension = view
        .extensions
        .iter()
        .find(|e| e.namespace == TRANSCRIPT_NAMESPACE)
        .ok_or(SpeechError::Invalid)?;
    if extension.schema_version != 1
        || extension.artifact != TextArtifact::Transcript
        || !extension.dependencies.is_empty()
    {
        return Err(SpeechError::Invalid);
    }
    let doc: TranscriptDocument =
        serde_json::from_value(extension.payload.clone()).map_err(|_| SpeechError::Invalid)?;
    if doc.schema_version != 1 || doc.utterances.is_empty() || doc.utterances.len() > 10000 {
        return Err(SpeechError::Invalid);
    }
    let layout = view.audio_layout.as_ref().ok_or(SpeechError::Invalid)?;
    let mut transcript_units = std::collections::BTreeMap::new();
    for unit in &view.units {
        if let DocumentUnit::TranscriptSegment { segment_zero_based } = &unit.unit
            && transcript_units.insert(*segment_zero_based, unit).is_some()
        {
            return Err(SpeechError::Invalid);
        }
    }
    if transcript_units.len() != doc.utterances.len() {
        return Err(SpeechError::Invalid);
    }
    let mut previous_end = 0;
    let mut identities = std::collections::BTreeSet::new();
    let mut ids = std::collections::BTreeSet::new();
    for (index, u) in doc.utterances.iter().enumerate() {
        if u.source != view.source
            || u.segment_zero_based != index as u32
            || u.revisions.len() != 1
            || !ids.insert(&u.utterance_id)
        {
            return Err(SpeechError::Invalid);
        }
        let r = &u.revisions[0];
        let expected_id = format!(
            "{:x}",
            Sha256::digest(
                serde_json::json!([view.source, u.audio_range])
                    .to_string()
                    .as_bytes()
            )
        );
        if u.utterance_id != expected_id {
            return Err(SpeechError::Invalid);
        }
        let range = match &u.audio_range {
            EvidenceLocator::Audio {
                start_sample,
                end_sample,
                sample_rate,
                channel,
            } if *sample_rate == layout.sample_rate
                && *channel < layout.channels
                && *start_sample >= previous_end
                && start_sample < end_sample
                && *end_sample <= layout.samples_per_channel =>
            {
                previous_end = *end_sample;
                (*start_sample, *end_sample)
            }
            _ => return Err(SpeechError::Invalid),
        };
        if r.revision != 1
            || r.origin != TextOrigin::RawRecognition
            || r.stage != TranscriptStage::Provisional
            || r.effective_stage != TranscriptStage::Provisional
            || r.confirmed_by_user
            || r.conflict
            || !r.applied
            || r.proposed_text != r.effective_text
            || r.user_evidence.is_some()
            || !r.context_evidence.is_empty()
            || r.audio_range != u.audio_range
            || r.proposed_audio_range != u.audio_range
            || r.context_range != u.context_range
        {
            return Err(SpeechError::Invalid);
        }
        if !matches!(&u.context_range,EvidenceLocator::Audio{start_sample,end_sample,sample_rate,channel} if *start_sample<=range.0 && *end_sample>=range.1 && *end_sample<=layout.samples_per_channel && *sample_rate==layout.sample_rate && *channel<layout.channels)
        {
            return Err(SpeechError::Invalid);
        }
        let identity = r
            .model_identity
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or(SpeechError::Invalid)?;
        identities.insert(identity);
        let unit = transcript_units
            .get(&(index as u32))
            .ok_or(SpeechError::Invalid)?;
        if unit.text != r.effective_text || unit.audio_range.as_ref() != Some(&u.audio_range) {
            return Err(SpeechError::Invalid);
        }
    }
    if identities.len() != 1 {
        return Err(SpeechError::Invalid);
    }
    Ok(doc)
}
pub fn validate_raw_import(view: &RepresentationView, model: &str) -> Result<(), SpeechError> {
    let doc = document(view)?;
    if doc
        .utterances
        .iter()
        .any(|u| u.revisions[0].model_identity.as_deref() != Some(model))
    {
        return Err(SpeechError::Invalid);
    }
    Ok(())
}
/// Retain recognition history, including its original operation fingerprints;
/// rekey source-local utterance identity without inventing a recognition run.
/// OPS must independently prove both scopes and the exact selected input.
pub fn rebind_raw_import(
    view: &mut RepresentationView,
    new_source: &SourceRef,
    model: &str,
) -> Result<(), SpeechError> {
    validate_raw_import(view, model)?;
    let mut doc = document(view)?;
    for u in &mut doc.utterances {
        u.source = new_source.clone();
        u.utterance_id = format!(
            "{:x}",
            Sha256::digest(
                serde_json::json!([new_source, u.audio_range])
                    .to_string()
                    .as_bytes()
            )
        );
    }
    let extension = view
        .extensions
        .iter_mut()
        .find(|e| e.namespace == TRANSCRIPT_NAMESPACE)
        .ok_or(SpeechError::Invalid)?;
    extension.payload = serde_json::to_value(doc).map_err(|_| SpeechError::Invalid)?;
    view.source = new_source.clone();
    Ok(())
}

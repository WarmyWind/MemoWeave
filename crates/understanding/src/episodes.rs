//! Observation-based grouping. A summary never becomes an independent observation.
use crate::*;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_policy::UseScope;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const EPISODE_GAP_MS: i64 = 45_000;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkStrength {
    Explicit,
    Corroborated,
    Possible,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopicBinding {
    pub goal_id: EntityId,
    pub project: Option<EntityId>,
    pub objective: String,
    pub object_ids: Vec<EntityId>,
    pub strength: LinkStrength,
    pub evidence: Vec<EvidenceRef>,
}
pub fn binding_confirmation(binding: &TopicBinding) -> String {
    serde_json::json!({"action":"link_work","goal_id":binding.goal_id,"project":binding.project,"objective":binding.objective,"object_ids":binding.object_ids}).to_string()
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObservationInput {
    pub operation_id: JobId,
    /// Producer-owned stable utterance/item identity, independent of text revision.
    pub producer_item: String,
    pub evidence: EvidenceRef,
    pub origin: ObservationOrigin,
    /// Core-owned lane/session marker, not a model's guessed conversation ID.
    pub lane: String,
    pub topic: Option<TopicBinding>,
    pub possible_thread_ids: Vec<EntityId>,
    pub use_scope: UseScope,
    pub processing_epochs: Epochs,
}
impl ObservationInput {
    pub fn key(&self) -> String {
        format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(&self.evidence.source, &self.producer_item)).unwrap()
            )
        )
    }
    pub fn fingerprint(&self) -> String {
        // Retry operation IDs do not create new observations.
        let mut input = serde_json::to_value(self).unwrap();
        input.as_object_mut().unwrap().remove("operation_id");
        input.as_object_mut().unwrap().remove("processing_epochs");
        format!("{:x}", Sha256::digest(input.to_string()))
    }
    pub fn strong_topic_key(&self) -> Option<String> {
        self.topic
            .as_ref()
            .filter(|t| t.strength != LinkStrength::Possible)
            .map(|t| {
                format!(
                    "{:x}",
                    Sha256::digest(serde_json::to_vec(&(t.project, t.goal_id)).unwrap())
                )
            })
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObservationRecord {
    pub key: String,
    pub revision: u64,
    pub input: ObservationInput,
    pub episode_id: EntityId,
    pub canonical_group: String,
    pub occurred: OccurrenceTime,
    pub range_ms: Option<(i64, i64)>,
    pub fingerprint: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EpisodeRecord {
    pub episode: Episode,
    pub revision: u64,
    pub observation_keys: Vec<String>,
    pub track_key: String,
    pub topic_key: Option<String>,
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
    pub use_scope: UseScope,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EpisodeSummary {
    pub operation_id: JobId,
    pub input_fingerprint: String,
    pub revision: RevisionRef,
    pub episode_id: EntityId,
    pub text: String,
    pub model_identity: String,
    pub dependencies: Vec<EvidenceRef>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EpisodeView {
    pub record: EpisodeRecord,
    pub independent_support_groups: usize,
    pub unavailable_observations: usize,
    pub summary: Option<EpisodeSummary>,
}
pub(crate) struct VerifiedInput {
    pub canonical_group: String,
    pub occurred: OccurrenceTime,
    pub range_ms: Option<(i64, i64)>,
    pub track_key: String,
}
pub(crate) fn verify_input(
    input: &ObservationInput,
    resolver: &SourceStore,
) -> Result<VerifiedInput, UnderstandingError> {
    if input.producer_item.is_empty()
        || input.producer_item.len() > 128
        || input.lane.is_empty()
        || input.lane.len() > 128
        || input.possible_thread_ids.len() > 32
        || matches!(
            input.origin,
            ObservationOrigin::ModelInference | ObservationOrigin::SelfReplay
        )
    {
        return Err(UnderstandingError::Invalid);
    }
    let mut resolved = resolver
        .resolve(&input.evidence, &input.use_scope)
        .map_err(|_| UnderstandingError::Unavailable)?;
    if resolved.current_revision != input.evidence.source_revision {
        return Err(UnderstandingError::Unavailable);
    }
    let kind_ok = match input.origin {
        ObservationOrigin::Utterance => matches!(
            resolved.source_kind,
            SourceKind::Microphone | SourceKind::SystemAudio | SourceKind::ImportedAudio
        ),
        ObservationOrigin::VisibleState => resolved.source_kind == SourceKind::Screen,
        ObservationOrigin::UserConfirmation => resolved.source_kind == SourceKind::UserCorrection,
        ObservationOrigin::ImportedMaterial => matches!(
            resolved.source_kind,
            SourceKind::ImportedDocument | SourceKind::ImportedImage
        ),
        // Actual receipt authority is also required by the Core gate; a text claim is insufficient.
        ObservationOrigin::ToolReceipt => resolved.source_kind == SourceKind::AgentArtifact,
        _ => false,
    };
    if !kind_ok
        || resolved
            .exact_text
            .as_ref()
            .is_none_or(|t| t.trim().is_empty())
    {
        return Err(UnderstandingError::Invalid);
    }
    input
        .processing_epochs
        .validate()
        .map_err(|_| UnderstandingError::Invalid)?;
    if matches!(
        resolved.source_kind,
        SourceKind::Microphone | SourceKind::SystemAudio | SourceKind::ImportedAudio
    ) {
        let EvidenceLocator::Text { unit, .. } = &input.evidence.locator else {
            return Err(UnderstandingError::Invalid);
        };
        let view = resolver
            .view(&input.evidence.source, &input.use_scope)
            .map_err(|_| UnderstandingError::Unavailable)?;
        let range = view
            .units
            .iter()
            .find(|u| u.unit == *unit)
            .and_then(|u| u.audio_range.as_ref())
            .ok_or(UnderstandingError::Invalid)?;
        let EvidenceLocator::Audio {
            start_sample,
            end_sample,
            sample_rate,
            channel,
        } = range
        else {
            return Err(UnderstandingError::Invalid);
        };
        if *sample_rate == 0
            || end_sample <= start_sample
            || view.audio_layout.as_ref().is_none_or(|a| {
                a.sample_rate != *sample_rate
                    || a.channels <= *channel
                    || a.samples_per_channel < *end_sample
            })
        {
            return Err(UnderstandingError::Invalid);
        }
        if let OccurrenceTime::Known { at } = &resolved.time.occurred {
            let mut start = at.clone();
            let mut end = at.clone();
            let start_ms = start_sample
                .checked_mul(1000)
                .and_then(|v| i64::try_from(v / u64::from(*sample_rate)).ok())
                .ok_or(UnderstandingError::Invalid)?;
            let end_ms = end_sample
                .checked_mul(1000)
                .and_then(|v| v.checked_add(u64::from(*sample_rate) - 1))
                .and_then(|v| i64::try_from(v / u64::from(*sample_rate)).ok())
                .ok_or(UnderstandingError::Invalid)?;
            start.utc = at
                .utc
                .checked_add_signed(chrono::Duration::milliseconds(start_ms))
                .ok_or(UnderstandingError::Invalid)?;
            end.utc = at
                .utc
                .checked_add_signed(chrono::Duration::milliseconds(end_ms))
                .ok_or(UnderstandingError::Invalid)?;
            resolved.time.occurred = OccurrenceTime::Interval {
                range: TimeRange { start, end },
            };
        }
    }
    if let Some(topic) = &input.topic {
        verify_topic(topic, &input.use_scope, resolver)?;
    }
    let range_ms = match &resolved.time.occurred {
        OccurrenceTime::Known { at } if at.uncertainty_ms <= 5000 => {
            let from = at.utc.timestamp_millis();
            Some((from, from.saturating_add(1)))
        }
        OccurrenceTime::Interval { range }
            if range.start.uncertainty_ms <= 5000
                && range.end.uncertainty_ms <= 5000
                && (range.end.utc - range.start.utc).num_milliseconds() <= 60_000 =>
        {
            Some((
                range.start.utc.timestamp_millis(),
                range.end.utc.timestamp_millis(),
            ))
        }
        _ => None,
    };
    // A different app/window produces a separate episode even when the work goal is shared.
    let resource = resolver
        .current(&input.evidence.source, &input.use_scope)
        .map_err(|_| UnderstandingError::Unavailable)?
        .resource;
    let track_key = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&(
                &input.origin,
                &input.evidence.source.device_id,
                &input.evidence.source.stream_id,
                resource,
                &input.lane
            ))
            .unwrap()
        )
    );
    Ok(VerifiedInput {
        canonical_group: resolved.canonical_group,
        occurred: resolved.time.occurred,
        range_ms,
        track_key,
    })
}
pub(crate) fn verify_topic(
    topic: &TopicBinding,
    scope: &UseScope,
    resolver: &SourceStore,
) -> Result<(), UnderstandingError> {
    if topic.objective.trim().is_empty()
        || topic.objective.len() > 4096
        || topic.object_ids.len() > 32
        || topic.evidence.is_empty()
        || topic.evidence.len() > 16
        || (topic.strength == LinkStrength::Corroborated && topic.evidence.len() < 2)
    {
        return Err(UnderstandingError::Invalid);
    }
    let confirmation =
        (topic.strength == LinkStrength::Explicit).then(|| binding_confirmation(topic));
    for evidence in &topic.evidence {
        let support = resolver
            .resolve(evidence, scope)
            .map_err(|_| UnderstandingError::Unavailable)?;
        if support.current_revision != evidence.source_revision || support.exact_text.is_none() {
            return Err(UnderstandingError::Unavailable);
        }
        if let Some(expected) = &confirmation
            && (support.source_kind != SourceKind::UserCorrection
                || support.exact_text.as_deref() != Some(expected.as_str()))
        {
            return Err(UnderstandingError::Invalid);
        }
    }
    Ok(())
}
pub(crate) fn can_extend(
    episode: &EpisodeRecord,
    input: &ObservationInput,
    verified: &VerifiedInput,
) -> bool {
    if episode.track_key != verified.track_key
        || episode.topic_key != input.strong_topic_key()
        || episode.use_scope != input.use_scope
        || episode.observation_keys.len() >= 200
    {
        return false;
    }
    match (episode.start_ms, episode.end_ms, verified.range_ms) {
        (Some(start), Some(end), Some((from, to))) => {
            from >= end && from - end <= EPISODE_GAP_MS && to - start <= 15 * 60 * 1000
        }
        _ => false,
    }
}

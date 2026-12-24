//! Duplicate evidence proposals. Bytes, transport and event identity are separate.
use crate::*;
use memoweave_domain::*;
use memoweave_policy::UseScope;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, sync::Arc};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CaptureOrigin {
    Original,
    OwnReplay,
    AgentOutput,
    Unknown,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DuplicateProbe {
    pub operation: JobId,
    pub left: EvidenceRef,
    pub right: EvidenceRef,
    pub left_origin: CaptureOrigin,
    pub right_origin: CaptureOrigin,
    pub use_scope: UseScope,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DuplicateDecision {
    TransportRetry,
    SameEvent,
    Possible,
    Distinct,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DuplicateAssessment {
    pub decision: DuplicateDecision,
    /// Same bytes support sharing/referencing a copy, not the same business event.
    pub identical_bytes: bool,
    pub left_characters: usize,
    pub right_characters: usize,
    pub shared_fivegrams: usize,
    pub aligned_coverage: f64,
    pub overlap_fraction: Option<f64>,
    pub reasons: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ByteReference {
    pub source: SourceRef,
    pub revision: RevisionRef,
    pub availability: SourceAvailability,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ByteReferencePage {
    pub references: Vec<ByteReference>,
    pub truncated: bool,
}
/// The Core verifies origin flags against its capture/playback/output registry;
/// source text and model output cannot assert an Original capture.
pub type DuplicateGate = Arc<dyn Fn(&DuplicateProbe) -> bool + Send + Sync>;
pub struct DuplicateDetector {
    sources: Arc<SourceStore>,
    gate: DuplicateGate,
}

fn normalize(text: &str) -> Vec<char> {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .take(4097)
        .collect()
}
fn grams(chars: &[char]) -> BTreeSet<String> {
    chars
        .windows(5)
        .map(|window| window.iter().collect())
        .collect()
}

#[derive(Deserialize)]
struct PhoneSampleBounds {
    sample_rate: u32,
    input_start: u64,
    input_end: u64,
    core_start: u64,
    core_end: u64,
}

#[derive(Deserialize)]
struct WindowsCaptureClock {
    model_sample_rate: u32,
    chunk: WindowsSampleBounds,
}

#[derive(Deserialize)]
struct WindowsSampleBounds {
    timestamp_reliable: bool,
    model_samples: u64,
}

fn occurrence_window(
    sources: &SourceStore,
    reference: &EvidenceRef,
    scope: &UseScope,
) -> Option<(i64, i64, u64)> {
    let record = sources.current(&reference.source, scope).ok()?;
    // Long-form text import time is never an audio capture interval.
    if record.revision != reference.source_revision
        || !matches!(
            record.kind,
            SourceKind::Microphone | SourceKind::SystemAudio | SourceKind::ImportedAudio
        )
    {
        return None;
    }
    let view = sources.view(&reference.source, scope).ok()?;
    if view.revision != reference.source_revision {
        return None;
    }
    let range = match &reference.locator {
        EvidenceLocator::Audio { .. } => &reference.locator,
        EvidenceLocator::Text { unit, .. } => view
            .units
            .iter()
            .find(|u| u.unit == *unit)?
            .audio_range
            .as_ref()?,
        _ => return None,
    };
    let EvidenceLocator::Audio {
        start_sample,
        end_sample,
        sample_rate,
        ..
    } = range
    else {
        return None;
    };
    if *sample_rate == 0 || start_sample >= end_sample {
        return None;
    }
    let to_ms = |sample: u64| -> Option<i64> {
        i64::try_from(
            sample
                .checked_mul(1000)?
                .checked_div(u64::from(*sample_rate))?,
        )
        .ok()
    };
    match &record.time.occurred {
        OccurrenceTime::Known { at } if at.uncertainty_ms <= 2000 => Some((
            at.utc.timestamp_millis().checked_add(to_ms(*start_sample)?)?,
            at.utc.timestamp_millis().checked_add(to_ms(*end_sample)?)?,
            at.uncertainty_ms,
        )),
        OccurrenceTime::Interval { range } if record.kind == SourceKind::Microphone => {
            let uncertainty = range.start.uncertainty_ms.max(range.end.uncertainty_ms);
            if uncertainty > 2000 {
                return None;
            }
            if let Some(capture) = view.extensions.iter().find(|ext| ext.namespace == "WAC.capture") {
                // WASAPI reports elapsed QPC time for the whole input block.
                // Use its first sample as the origin and cap at its last boundary.
                let native = WindowsCaptureClock::deserialize(capture.payload.get("capture")?).ok()?;
                if !native.chunk.timestamp_reliable
                    || native.model_sample_rate != *sample_rate
                    || *end_sample > native.chunk.model_samples
                    || range.start.utc != record.time.captured_at.utc
                {
                    return None;
                }
                let start = range.start.utc.timestamp_millis();
                let first = start.checked_add(to_ms(*start_sample)?)?;
                let last = start
                    .checked_add(to_ms(*end_sample)?)?
                    .min(range.end.utc.timestamp_millis());
                return (first < last).then_some((first, last, uncertainty));
            }

            // The Android manifest reports the speech core interval. The ASR
            // offsets are relative to the input clip, including leading context.
            let capture = view.extensions.iter().find(|ext| ext.namespace == "SYN.capture")?;
            let layout = PhoneSampleBounds::deserialize(capture.payload.get("layout")?).ok()?;
            let core_start = layout.core_start.checked_sub(layout.input_start)?;
            let core_end = layout.core_end.checked_sub(layout.input_start)?;
            let input_len = layout.input_end.checked_sub(layout.input_start)?;
            let max_len = view
                .audio_layout
                .as_ref()
                .map_or(input_len, |a| a.samples_per_channel.max(input_len));
            if layout.sample_rate != *sample_rate
                || layout.core_end > layout.input_end
                || *end_sample > max_len
            {
                return None;
            }
            let duration = |samples: u64| {
                let nanos = samples.checked_mul(1_000_000_000)? / u64::from(*sample_rate);
                Some(chrono::Duration::nanoseconds(i64::try_from(nanos).ok()?))
            };
            if range.end.utc - range.start.utc != duration(core_end.checked_sub(core_start)?)? {
                return None;
            }
            let position = |sample: u64| {
                let delta_samples = i128::from(sample) - i128::from(core_start);
                let delta_ns = delta_samples.checked_mul(1_000_000_000)? / i128::from(*sample_rate);
                range
                    .start
                    .utc
                    .checked_add_signed(chrono::Duration::nanoseconds(i64::try_from(delta_ns).ok()?))
                    .map(|time| time.timestamp_millis())
            };
            Some((position(*start_sample)?, position(*end_sample)?, uncertainty))
        }
        _ => None,
    }
}
struct AudioOverlap {
    duration_ms: i64,
    fraction: f64,
}

impl AudioOverlap {
    fn substantial(&self) -> bool {
        self.duration_ms >= 5000 && self.fraction >= 0.6
    }
}

fn evidence_overlap(
    sources: &SourceStore,
    left: &EvidenceRef,
    right: &EvidenceRef,
    scope: &UseScope,
) -> Option<AudioOverlap> {
    let (ls, le, lu) = occurrence_window(sources, left, scope)?;
    let (rs, re, ru) = occurrence_window(sources, right, scope)?;
    let uncertainty = i64::try_from(lu.saturating_add(ru)).ok()?;
    let overlap = le.min(re).saturating_sub(ls.max(rs)).saturating_sub(uncertainty).max(0);
    let duration_ms = le.saturating_sub(ls).max(re.saturating_sub(rs)).max(1);
    Some(AudioOverlap { duration_ms, fraction: overlap as f64 / duration_ms as f64 })
}

/// Recheck that two current audio-evidence windows agree in occurrence time.
/// Callers still need current association and goal/subject proof.
pub fn audio_evidence_overlaps(
    sources: &SourceStore,
    left: &EvidenceRef,
    right: &EvidenceRef,
    scope: &UseScope,
) -> bool {
    evidence_overlap(sources, left, right, scope).is_some_and(|overlap| overlap.substantial())
}

impl DuplicateDetector {
    pub fn new(sources: Arc<SourceStore>, gate: DuplicateGate) -> Self {
        Self { sources, gate }
    }
    fn live(&self, p: &DuplicateProbe) -> bool {
        (self.gate)(p)
            && [&p.left, &p.right].into_iter().all(|e| {
                self.sources
                    .resolve(e, &p.use_scope)
                    .is_ok_and(|r| r.current_revision == e.source_revision)
            })
    }
    pub fn assess(&self, p: &DuplicateProbe) -> Result<DuplicateAssessment, IngestionError> {
        if [&p.left,&p.right].iter().any(|e|matches!(&e.locator,EvidenceLocator::Text{start_char,end_char,..} if end_char.saturating_sub(*start_char)>4096)) {return Err(IngestionError::Invalid);}
        if !self.live(p) {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        let left = self.sources.current(&p.left.source, &p.use_scope)?;
        let right = self.sources.current(&p.right.source, &p.use_scope)?;
        let identical_bytes = left.content_sha256 == right.content_sha256;
        let l = self
            .sources
            .resolve(&p.left, &p.use_scope)?
            .exact_text
            .unwrap_or_default();
        let r = self
            .sources
            .resolve(&p.right, &p.use_scope)?
            .exact_text
            .unwrap_or_default();
        let lc = normalize(&l);
        let rc = normalize(&r);
        if lc.len() > 4096 || rc.len() > 4096 {
            return Err(IngestionError::Invalid);
        }
        let lg = grams(&lc);
        let rg = grams(&rc);
        let common = lg.intersection(&rg).count();
        let coverage = common as f64 / lg.len().max(rg.len()).max(1) as f64;
        let mut result = DuplicateAssessment {
            decision: DuplicateDecision::Possible,
            identical_bytes,
            left_characters: lc.len(),
            right_characters: rc.len(),
            shared_fivegrams: common,
            aligned_coverage: coverage,
            overlap_fraction: None,
            reasons: vec![],
        };
        if p.left.source == p.right.source {
            result.decision = DuplicateDecision::TransportRetry;
            result
                .reasons
                .push("same_transport_source_no_new_observation".into());
        } else if p.left_origin != CaptureOrigin::Original
            || p.right_origin != CaptureOrigin::Original
            || matches!(left.kind, SourceKind::AgentArtifact)
            || matches!(right.kind, SourceKind::AgentArtifact)
        {
            result
                .reasons
                .push("origin_not_independent_original_capture".into());
        } else if lc.len().min(rc.len()) < 40
            || common < 24
            || lc
                .iter()
                .copied()
                .collect::<BTreeSet<_>>()
                .len()
                .min(rc.iter().copied().collect::<BTreeSet<_>>().len())
                < 16
        {
            result
                .reasons
                .push("short_or_low_diversity_text_never_proves_same_event".into());
        } else if coverage < 0.8 {
            result.decision = DuplicateDecision::Distinct;
            result.reasons.push("long_literal_alignment_missing".into());
        } else if let Some(overlap) = evidence_overlap(&self.sources, &p.left, &p.right, &p.use_scope) {
            result.overlap_fraction = Some(overlap.fraction);
            if overlap.substantial() && p.left.source.device_id != p.right.source.device_id {
                result.decision = DuplicateDecision::SameEvent;
                result
                    .reasons
                    .push("long_original_alignment_and_independent_precise_capture_overlap".into());
            } else if overlap.fraction == 0.0 {
                result.decision = DuplicateDecision::Distinct;
                result
                    .reasons
                    .push("same_words_at_a_different_occurrence".into());
            } else {
                result
                    .reasons
                    .push("capture_overlap_or_independent_device_insufficient".into());
            }
        } else {
            result
                .reasons
                .push("original_capture_interval_unknown_import_time_is_not_evidence".into());
        }
        if !self.live(p) {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        Ok(result)
    }
}

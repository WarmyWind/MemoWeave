//! Read-only registration guidance. Enough samples never proves calibration.
use crate::enrollment::{EnrollmentSample, EnrollmentStore};
use crate::*;
use memoweave_domain::{EntityId, RevisionRef};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EnrollmentAdvice {
    AddAnotherSample,
    UseAnotherRecording,
    CollectMoreVoicedSpeech,
}

/// UI-safe metadata only: no voice vector, PCM, raw path or inferred real name.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EnrollmentReview {
    pub profile: RevisionRef,
    pub person: PersonRef,
    pub sample_count: usize,
    pub independent_recordings_lower_bound: usize,
    pub voiced_ms: u64,
    pub suggested_sample_target_met: bool,
    pub advice: Vec<EnrollmentAdvice>,
}

pub(crate) fn diversity(samples: &[EnrollmentSample]) -> (usize, u64) {
    let hashes: BTreeSet<_> = samples.iter().map(|s| &s.recording_sha256).collect();
    let streams: BTreeSet<_> = samples
        .iter()
        .map(|s| s.evidence.source.stream_id)
        .collect();
    let voiced_ms = samples
        .iter()
        .fold(0u64, |n, s| n.saturating_add(s.quality.voiced_ms));
    // Different crops/encodings retaining the same parent stream count once.
    // Equal hashes also cannot become independent just by changing stream IDs.
    (hashes.len().min(streams.len()), voiced_ms)
}

impl EnrollmentStore {
    pub fn review_profile(&self, id: EntityId) -> Result<EnrollmentReview, IdentityError> {
        let _serial = self.writes.lock().map_err(|_| IdentityError::Pending)?;
        let profile = self.profile(id)?;
        let samples = self.samples(id)?;
        let ids: Vec<_> = samples.iter().map(|s| s.sample_id).collect();
        if ids != profile.enrollment_sample_ids {
            return Err(IdentityError::Revoked);
        }
        let (independent, voiced_ms) = diversity(&samples);
        let mut advice = vec![];
        if samples.len() < 2 {
            advice.push(EnrollmentAdvice::AddAnotherSample);
        }
        if independent < 2 {
            advice.push(EnrollmentAdvice::UseAnotherRecording);
        }
        if voiced_ms < 20_000 {
            advice.push(EnrollmentAdvice::CollectMoreVoicedSpeech);
        }
        // Recheck current permissions/consent after assembling the projection.
        if self.profile(id)?.revision != profile.revision {
            return Err(IdentityError::Revoked);
        }
        Ok(EnrollmentReview {
            profile: profile.revision,
            person: profile.person,
            sample_count: samples.len(),
            independent_recordings_lower_bound: independent,
            voiced_ms,
            suggested_sample_target_met: advice.is_empty(),
            advice,
        })
    }
}

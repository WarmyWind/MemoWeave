//! Anonymous acoustic clusters, people, biometric features and matches are distinct.
use memoweave_domain::{DeviceId, EntityId, MAX_WIRE_INTEGER, RevisionRef, RunId};
use memoweave_ingestion::{EvidenceLocator, EvidenceRef};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonRef {
    pub entity_id: EntityId,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SpeakerClusterId {
    pub recording_id: RunId,
    pub cluster_id: EntityId,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VoiceQuality {
    pub voiced_ms: u64,
    /// Unknown noise/overlap quality is not silently treated as clean audio.
    pub snr_db: Option<f32>,
    pub overlap: Option<bool>,
    pub clipped_fraction: f32,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VoiceRejection {
    TooShort,
    LowSnr,
    Overlap,
    Clipped,
    QualityUnknown,
    FeatureSpaceMismatch,
    InvalidAudio,
}
impl VoiceQuality {
    pub fn rejection(&self) -> Option<VoiceRejection> {
        if self.voiced_ms < 3000 {
            return Some(VoiceRejection::TooShort);
        }
        if self.voiced_ms > 30000
            || !self.clipped_fraction.is_finite()
            || !(0.0..=1.0).contains(&self.clipped_fraction)
        {
            return Some(VoiceRejection::InvalidAudio);
        }
        if self.overlap == Some(true) {
            return Some(VoiceRejection::Overlap);
        }
        let Some(snr) = self.snr_db else {
            return Some(VoiceRejection::QualityUnknown);
        };
        if !snr.is_finite() {
            return Some(VoiceRejection::InvalidAudio);
        }
        if self.overlap.is_none() {
            return Some(VoiceRejection::QualityUnknown);
        }
        if snr < 10.0 {
            return Some(VoiceRejection::LowSnr);
        }
        if self.clipped_fraction > 0.02 {
            return Some(VoiceRejection::Clipped);
        }
        None
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SpeakerSegment {
    pub cluster: SpeakerClusterId,
    pub evidence: EvidenceRef,
    /// Describes recording equipment, never the speaker's PersonRef.
    pub recording_device: DeviceId,
    pub quality: VoiceQuality,
}
impl SpeakerSegment {
    pub fn sample_count(&self) -> Result<u64, IdentityError> {
        self.evidence
            .validate()
            .map_err(|_| IdentityError::Invalid)?;
        if self.recording_device != self.evidence.source.device_id {
            return Err(IdentityError::Invalid);
        }
        match self.evidence.locator {
            EvidenceLocator::Audio {
                start_sample,
                end_sample,
                sample_rate: 16000,
                channel: 0,
            } => Ok(end_sample - start_sample),
            _ => Err(IdentityError::Invalid),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FeatureSpace {
    /// Includes exact weights, conversion, preprocessing and runtime identity.
    pub model_identity: String,
    pub dimension: u32,
    pub sample_rate: u32,
    pub normalization: String,
}
impl FeatureSpace {
    pub fn validate(&self) -> Result<(), IdentityError> {
        if self.model_identity.is_empty()
            || self.model_identity.len() > 512
            || self.dimension == 0
            || self.dimension > 4096
            || self.sample_rate != 16000
            || self.normalization != "unit_l2"
        {
            return Err(IdentityError::Invalid);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VoiceFeature {
    pub space: FeatureSpace,
    pub values: Vec<f32>,
}
impl VoiceFeature {
    pub fn validate(&self) -> Result<(), IdentityError> {
        self.space.validate()?;
        if self.values.len() != self.space.dimension as usize
            || self.values.iter().any(|x| !x.is_finite())
        {
            return Err(IdentityError::Invalid);
        }
        let norm = self
            .values
            .iter()
            .map(|x| f64::from(*x).powi(2))
            .sum::<f64>()
            .sqrt();
        if (norm - 1.0).abs() > 0.002 {
            return Err(IdentityError::Invalid);
        }
        Ok(())
    }
}
pub fn cosine(a: &VoiceFeature, b: &VoiceFeature) -> Result<f32, IdentityError> {
    a.validate()?;
    b.validate()?;
    if a.space != b.space {
        return Err(IdentityError::IncompatibleSpace);
    }
    let dot = a
        .values
        .iter()
        .zip(&b.values)
        .map(|(x, y)| f64::from(*x) * f64::from(*y))
        .sum::<f64>();
    let norm_a = a
        .values
        .iter()
        .map(|x| f64::from(*x).powi(2))
        .sum::<f64>()
        .sqrt();
    let norm_b = b
        .values
        .iter()
        .map(|x| f64::from(*x).powi(2))
        .sum::<f64>()
        .sqrt();
    Ok((dot / (norm_a * norm_b)).clamp(-1.0, 1.0) as f32)
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VoiceProfileVersion {
    pub profile_id: EntityId,
    pub person: PersonRef,
    pub revision: RevisionRef,
    pub space: FeatureSpace,
    pub enrollment_sample_ids: Vec<EntityId>,
    pub features: Vec<VoiceFeature>,
    pub enabled: bool,
}
impl VoiceProfileVersion {
    pub fn validate(&self) -> Result<(), IdentityError> {
        self.space.validate()?;
        if self.revision.entity_id != self.profile_id
            || self.revision.number == 0
            || self.revision.number > MAX_WIRE_INTEGER
            || (self.enabled && self.features.is_empty())
            || self.features.len() > 32
            || self.features.len() != self.enrollment_sample_ids.len()
            || self
                .features
                .iter()
                .any(|f| f.space != self.space || f.validate().is_err())
            || self
                .enrollment_sample_ids
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != self.enrollment_sample_ids.len()
        {
            return Err(IdentityError::Invalid);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MatchStatus {
    Unknown,
    NeedsReview,
    AutoMatched,
    UserConfirmed,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct IdentityCandidate {
    pub person: PersonRef,
    pub profile_revision: RevisionRef,
    pub cosine: f32,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct IdentityMatch {
    pub cluster: SpeakerClusterId,
    pub status: MatchStatus,
    pub person: Option<PersonRef>,
    pub candidates: Vec<IdentityCandidate>,
    pub rejection: Option<VoiceRejection>,
    pub user_confirmation: Option<EvidenceRef>,
    pub threshold_version: Option<String>,
}
impl IdentityMatch {
    pub fn validate(&self) -> Result<(), IdentityError> {
        if self.candidates.len() > 5
            || self.candidates.iter().any(|c| {
                !c.cosine.is_finite()
                    || !(-1.0..=1.0).contains(&c.cosine)
                    || c.profile_revision.number == 0
                    || c.profile_revision.number > MAX_WIRE_INTEGER
            })
        {
            return Err(IdentityError::Invalid);
        }
        match self.status {
            MatchStatus::Unknown | MatchStatus::NeedsReview if self.person.is_some() => {
                return Err(IdentityError::Invalid);
            }
            MatchStatus::AutoMatched
                if self.person.is_none()
                    || self.rejection.is_some()
                    || self.threshold_version.as_ref().is_none_or(|v| v.is_empty())
                    || self
                        .candidates
                        .first()
                        .is_none_or(|c| Some(c.person) != self.person) =>
            {
                return Err(IdentityError::Invalid);
            }
            MatchStatus::UserConfirmed
                if self.person.is_none() || self.user_confirmation.is_none() =>
            {
                return Err(IdentityError::Invalid);
            }
            _ => (),
        }
        if let Some(e) = &self.user_confirmation {
            e.validate().map_err(|_| IdentityError::Invalid)?;
        }
        Ok(())
    }
    /// No identity state grants application, source, execution or account access.
    pub fn can_authorize(&self) -> bool {
        false
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct IdentityRevision {
    pub segment: EvidenceRef,
    pub previous_revision: RevisionRef,
    pub revision: RevisionRef,
    pub decision: IdentityMatch,
    pub rejected_person: Option<PersonRef>,
    pub correction_witness: EvidenceRef,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct IdentityContract {
    pub segment: SpeakerSegment,
    pub profile: VoiceProfileVersion,
    pub identity: IdentityMatch,
    pub correction: IdentityRevision,
}
#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error("identity input rejected")]
    Invalid,
    #[error("voice sample rejected: {0:?}")]
    Rejected(VoiceRejection),
    #[error("voice feature spaces are incompatible")]
    IncompatibleSpace,
    #[error("identity source or job no longer eligible")]
    Revoked,
    #[error("local speaker model unavailable")]
    Pending,
}

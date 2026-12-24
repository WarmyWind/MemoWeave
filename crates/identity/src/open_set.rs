//! Acoustic matching is open set; semantic/name hints are deliberately absent from the decision input.
use crate::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MatchingPolicy {
    pub version: String,
    pub space: FeatureSpace,
    pub calibrated_domain: String,
    pub accept_cosine: f32,
    pub review_cosine: f32,
    pub minimum_margin: f32,
    /// Query admission may be calibrated separately from strict enrollment. Missing means the original strict gate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query_admission: Option<QueryAdmission>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QueryAdmission {
    pub minimum_voiced_ms: u64,
    /// Missing/weak SNR is retained as weak evidence, never rewritten as a clean measurement.
    pub weak_snr_cosine_penalty: f32,
    pub weak_snr_margin_penalty: f32,
}
impl MatchingPolicy {
    pub fn validate(&self) -> Result<(), IdentityError> {
        self.space.validate()?;
        if self.version.is_empty()
            || self.version.len() > 256
            || self.calibrated_domain.is_empty()
            || self.calibrated_domain.len() > 128
            || !self.accept_cosine.is_finite()
            || !self.review_cosine.is_finite()
            || !self.minimum_margin.is_finite()
            || !(-1.0..=1.0).contains(&self.accept_cosine)
            || !(-1.0..=self.accept_cosine).contains(&self.review_cosine)
            || !(0.0..=2.0).contains(&self.minimum_margin)
        {
            return Err(IdentityError::Invalid);
        }
        if let Some(admission) = &self.query_admission
            && (!(2000..=30000).contains(&admission.minimum_voiced_ms)
                || !admission.weak_snr_cosine_penalty.is_finite()
                || !(0.0..=0.5).contains(&admission.weak_snr_cosine_penalty)
                || !admission.weak_snr_margin_penalty.is_finite()
                || !(0.0..=0.5).contains(&admission.weak_snr_margin_penalty))
        {
            return Err(IdentityError::Invalid);
        }
        Ok(())
    }
    pub fn query_rejection(&self, quality: &VoiceQuality) -> Option<VoiceRejection> {
        let Some(admission) = &self.query_admission else {
            return quality.rejection();
        };
        if quality.voiced_ms < admission.minimum_voiced_ms {
            return Some(VoiceRejection::TooShort);
        }
        if quality.voiced_ms > 30000
            || !quality.clipped_fraction.is_finite()
            || !(0.0..=1.0).contains(&quality.clipped_fraction)
            || quality.snr_db.is_some_and(|n| !n.is_finite())
        {
            return Some(VoiceRejection::InvalidAudio);
        }
        if quality.overlap == Some(true) {
            return Some(VoiceRejection::Overlap);
        }
        if quality.overlap.is_none() {
            return Some(VoiceRejection::QualityUnknown);
        }
        if quality.clipped_fraction > 0.02 {
            return Some(VoiceRejection::Clipped);
        }
        None
    }

    /// Allows the UI to surface a candidate for explicit review in a new device domain.
    pub fn confident_first<'a>(
        &self,
        quality: &VoiceQuality,
        ranked_candidates: &'a [IdentityCandidate],
    ) -> Option<&'a IdentityCandidate> {
        let first = ranked_candidates.first()?;
        let margin = ranked_candidates
            .get(1)
            .map_or(2.0, |second| first.cosine - second.cosine);
        let weak = quality.snr_db.is_none_or(|n| n < 10.0);
        let penalty = self.query_admission.as_ref().filter(|_| weak);
        let cosine = self.accept_cosine + penalty.map_or(0.0, |p| p.weak_snr_cosine_penalty);
        let required_margin =
            self.minimum_margin + penalty.map_or(0.0, |p| p.weak_snr_margin_penalty);
        (self.query_rejection(quality).is_none()
            && first.cosine >= cosine
            && margin >= required_margin)
            .then_some(first)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReviewReason {
    QualityRejected,
    NoEnabledProfile,
    UnknownVoice,
    AmbiguousCandidates,
    UncalibratedDomain,
    FeatureSpaceMismatch,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AcousticDecision {
    pub identity: IdentityMatch,
    pub reason: Option<ReviewReason>,
}

fn profile_score(
    query: &VoiceFeature,
    profile: &VoiceProfileVersion,
) -> Result<f32, IdentityError> {
    let mut mean = vec![0f64; query.values.len()];
    for feature in &profile.features {
        for (acc, value) in mean.iter_mut().zip(&feature.values) {
            *acc += f64::from(*value)
        }
    }
    let norm = mean.iter().map(|v| v * v).sum::<f64>().sqrt();
    if norm < 1e-8 {
        return Err(IdentityError::Invalid);
    }
    let centroid = VoiceFeature {
        space: query.space.clone(),
        values: mean.into_iter().map(|v| (v / norm) as f32).collect(),
    };
    cosine(query, &centroid)
}
pub fn match_open_set(
    cluster: SpeakerClusterId,
    quality: &VoiceQuality,
    feature: &VoiceFeature,
    profiles: &[VoiceProfileVersion],
    domain: &str,
    policy: &MatchingPolicy,
) -> Result<AcousticDecision, IdentityError> {
    policy.validate()?;
    feature.validate()?;
    if profiles.len() > 64 || domain.len() > 128 {
        return Err(IdentityError::Invalid);
    }
    let mut identity = IdentityMatch {
        cluster,
        status: MatchStatus::Unknown,
        person: None,
        candidates: vec![],
        rejection: None,
        user_confirmation: None,
        threshold_version: Some(policy.version.clone()),
    };
    let outcome = |identity, reason| {
        Ok(AcousticDecision {
            identity,
            reason: Some(reason),
        })
    };
    if let Some(reason) = policy.query_rejection(quality) {
        identity.rejection = Some(reason);
        return outcome(identity, ReviewReason::QualityRejected);
    }
    if feature.space != policy.space {
        identity.rejection = Some(VoiceRejection::FeatureSpaceMismatch);
        return outcome(identity, ReviewReason::FeatureSpaceMismatch);
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut candidates: Vec<IdentityCandidate> = Vec::new();
    let mut enabled = 0;
    for profile in profiles {
        profile.validate()?;
        if !seen.insert(profile.profile_id) {
            return Err(IdentityError::Invalid);
        }
        if !profile.enabled {
            continue;
        }
        enabled += 1;
        if profile.space != feature.space {
            continue;
        }
        let score = profile_score(feature, profile)?;
        let candidate = IdentityCandidate {
            person: profile.person,
            profile_revision: profile.revision.clone(),
            cosine: score,
        };
        if let Some(previous) = candidates.iter_mut().find(|c| c.person == profile.person) {
            if score > previous.cosine {
                *previous = candidate
            }
        } else {
            candidates.push(candidate)
        }
    }
    candidates.sort_by(|a, b| {
        b.cosine
            .total_cmp(&a.cosine)
            .then_with(|| a.person.entity_id.cmp(&b.person.entity_id))
    });
    candidates.truncate(5);
    identity.candidates = candidates;
    if identity.candidates.is_empty() {
        return outcome(
            identity,
            if enabled == 0 {
                ReviewReason::NoEnabledProfile
            } else {
                ReviewReason::FeatureSpaceMismatch
            },
        );
    }
    if domain != policy.calibrated_domain {
        identity.status = MatchStatus::NeedsReview;
        return outcome(identity, ReviewReason::UncalibratedDomain);
    }
    let first = &identity.candidates[0];
    if policy
        .confident_first(quality, &identity.candidates)
        .is_some()
    {
        identity.status = MatchStatus::AutoMatched;
        identity.person = Some(first.person);
        identity.validate()?;
        return Ok(AcousticDecision {
            identity,
            reason: None,
        });
    }
    if first.cosine >= policy.review_cosine {
        identity.status = MatchStatus::NeedsReview;
        return outcome(identity, ReviewReason::AmbiguousCandidates);
    }
    outcome(identity, ReviewReason::UnknownVoice)
}

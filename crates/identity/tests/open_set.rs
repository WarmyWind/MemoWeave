use memoweave_domain::*;
use memoweave_identity::*;
fn space() -> FeatureSpace {
    FeatureSpace {
        model_identity: "controlled-rule-fixture-v1".into(),
        dimension: 2,
        sample_rate: 16000,
        normalization: "unit_l2".into(),
    }
}
fn feature(values: Vec<f32>) -> VoiceFeature {
    VoiceFeature {
        space: space(),
        values,
    }
}
fn profile(person: PersonRef, values: Vec<f32>) -> VoiceProfileVersion {
    let id = EntityId::new();
    VoiceProfileVersion {
        profile_id: id,
        person,
        revision: RevisionRef {
            entity_id: id,
            revision_id: RevisionId::new(),
            number: 1,
        },
        space: space(),
        enrollment_sample_ids: vec![EntityId::new()],
        features: vec![feature(values)],
        enabled: true,
    }
}
fn policy() -> MatchingPolicy {
    MatchingPolicy {
        version: "authored-rule-policy-not-acoustic-calibration".into(),
        space: space(),
        calibrated_domain: "known-test-domain".into(),
        accept_cosine: 0.8,
        review_cosine: 0.4,
        minimum_margin: 0.15,
        query_admission: None,
    }
}
fn cluster() -> SpeakerClusterId {
    SpeakerClusterId {
        recording_id: RunId::new(),
        cluster_id: EntityId::new(),
    }
}
fn quality() -> VoiceQuality {
    VoiceQuality {
        voiced_ms: 8000,
        snr_db: Some(20.),
        overlap: Some(false),
        clipped_fraction: 0.,
    }
}
#[test]
fn accepted_unknown_ambiguous_and_unseen_domain_have_distinct_states() {
    let a = PersonRef {
        entity_id: EntityId::new(),
    };
    let b = PersonRef {
        entity_id: EntityId::new(),
    };
    let profiles = [profile(a, vec![1., 0.]), profile(b, vec![0., 1.])];
    let result = match_open_set(
        cluster(),
        &quality(),
        &feature(vec![1., 0.]),
        &profiles,
        "known-test-domain",
        &policy(),
    )
    .unwrap();
    assert_eq!(result.identity.person, Some(a));
    assert_eq!(result.identity.status, MatchStatus::AutoMatched);
    assert!(!result.identity.can_authorize());
    let unknown = match_open_set(
        cluster(),
        &quality(),
        &feature(vec![-1., 0.]),
        &profiles,
        "known-test-domain",
        &policy(),
    )
    .unwrap();
    assert_eq!(unknown.identity.status, MatchStatus::Unknown);
    assert_eq!(unknown.reason, Some(ReviewReason::UnknownVoice));
    let ambiguous = match_open_set(
        cluster(),
        &quality(),
        &feature(vec![0.70710677, 0.70710677]),
        &profiles,
        "known-test-domain",
        &policy(),
    )
    .unwrap();
    assert_eq!(ambiguous.identity.status, MatchStatus::NeedsReview);
    assert!(ambiguous.identity.person.is_none());
    let domain = match_open_set(
        cluster(),
        &quality(),
        &feature(vec![1., 0.]),
        &profiles,
        "unseen-phone-or-far-field",
        &policy(),
    )
    .unwrap();
    assert_eq!(domain.reason, Some(ReviewReason::UncalibratedDomain));
    assert_eq!(domain.identity.status, MatchStatus::NeedsReview);
    assert!(domain.identity.person.is_none());
}
#[test]
fn multiple_profiles_for_one_person_do_not_manufacture_a_second_candidate() {
    let person = PersonRef {
        entity_id: EntityId::new(),
    };
    let profiles = [profile(person, vec![1., 0.]), profile(person, vec![1., 0.])];
    let result = match_open_set(
        cluster(),
        &quality(),
        &feature(vec![1., 0.]),
        &profiles,
        "known-test-domain",
        &policy(),
    )
    .unwrap();
    assert_eq!(result.identity.candidates.len(), 1);
    assert_eq!(result.identity.person, Some(person));
    let mut bad = quality();
    bad.overlap = Some(true);
    let rejected = match_open_set(
        cluster(),
        &bad,
        &feature(vec![1., 0.]),
        &profiles,
        "known-test-domain",
        &policy(),
    )
    .unwrap();
    assert!(rejected.identity.person.is_none());
    assert_eq!(rejected.identity.rejection, Some(VoiceRejection::Overlap));
    let mut different = feature(vec![1., 0.]);
    different.space.model_identity = "different-weights".into();
    let incompatible = match_open_set(
        cluster(),
        &quality(),
        &different,
        &profiles,
        "known-test-domain",
        &policy(),
    )
    .unwrap();
    assert_eq!(
        incompatible.reason,
        Some(ReviewReason::FeatureSpaceMismatch)
    );
}
#[test]
fn query_calibration_does_not_change_enrollment_quality_or_unknown_overlap() {
    let person = PersonRef {
        entity_id: EntityId::new(),
    };
    let profiles = [profile(person, vec![1., 0.])];
    let mut q = quality();
    q.voiced_ms = 2500;
    q.snr_db = None;
    assert_eq!(q.rejection(), Some(VoiceRejection::TooShort));
    let mut candidate = policy();
    candidate.query_admission = Some(QueryAdmission {
        minimum_voiced_ms: 2000,
        weak_snr_cosine_penalty: 0.1,
        weak_snr_margin_penalty: 0.1,
    });
    let accepted = match_open_set(
        cluster(),
        &q,
        &feature(vec![1., 0.]),
        &profiles,
        "known-test-domain",
        &candidate,
    )
    .unwrap();
    assert_eq!(accepted.identity.status, MatchStatus::AutoMatched);
    assert!(q.snr_db.is_none());
    assert_eq!(q.rejection(), Some(VoiceRejection::TooShort));
    q.overlap = None;
    let unknown = match_open_set(
        cluster(),
        &q,
        &feature(vec![1., 0.]),
        &profiles,
        "known-test-domain",
        &candidate,
    )
    .unwrap();
    assert_eq!(
        unknown.identity.rejection,
        Some(VoiceRejection::QualityUnknown)
    );
    assert!(unknown.identity.person.is_none());
    candidate
        .query_admission
        .as_mut()
        .unwrap()
        .minimum_voiced_ms = 1;
    assert!(candidate.validate().is_err());
}

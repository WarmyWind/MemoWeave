use memoweave_domain::*;
use memoweave_identity::*;

#[test]
fn people_clusters_and_devices_are_distinct_and_no_match_is_authentication() {
    let person_a = PersonRef {
        entity_id: EntityId::new(),
    };
    let person_b = PersonRef {
        entity_id: EntityId::new(),
    };
    let same_display_name_a = ("王主任", person_a);
    let same_display_name_b = ("王主任", person_b);
    assert_eq!(same_display_name_a.0, same_display_name_b.0);
    assert_ne!(same_display_name_a.1, same_display_name_b.1);
    let cluster = SpeakerClusterId {
        recording_id: RunId::new(),
        cluster_id: EntityId::new(),
    };
    let unknown = IdentityMatch {
        cluster,
        status: MatchStatus::Unknown,
        person: None,
        candidates: vec![],
        rejection: Some(VoiceRejection::TooShort),
        user_confirmation: None,
        threshold_version: None,
    };
    unknown.validate().unwrap();
    assert!(!unknown.can_authorize());
    let mut invalid = unknown;
    invalid.person = Some(person_a);
    assert!(invalid.validate().is_err());
    let _equipment_only = DeviceId::new();
}
#[test]
fn poor_short_overlap_and_unknown_quality_can_all_refuse_without_a_name() {
    let clean = VoiceQuality {
        voiced_ms: 8000,
        snr_db: Some(20.),
        overlap: Some(false),
        clipped_fraction: 0.,
    };
    assert_eq!(clean.rejection(), None);
    let mut q = clean.clone();
    q.voiced_ms = 500;
    assert_eq!(q.rejection(), Some(VoiceRejection::TooShort));
    let mut q = clean.clone();
    q.snr_db = Some(3.);
    assert_eq!(q.rejection(), Some(VoiceRejection::LowSnr));
    let mut q = clean.clone();
    q.overlap = Some(true);
    assert_eq!(q.rejection(), Some(VoiceRejection::Overlap));
    let mut q = clean.clone();
    q.overlap = None;
    assert_eq!(q.rejection(), Some(VoiceRejection::QualityUnknown));
    let mut q = clean;
    q.clipped_fraction = 0.1;
    assert_eq!(q.rejection(), Some(VoiceRejection::Clipped));
}
#[test]
fn same_dimension_with_changed_weights_or_preprocessing_is_not_comparable() {
    let a = VoiceFeature {
        space: FeatureSpace {
            model_identity: "CAM++-weight-a-preprocess-a".into(),
            dimension: 2,
            sample_rate: 16000,
            normalization: "unit_l2".into(),
        },
        values: vec![0.6, 0.8],
    };
    assert!((cosine(&a, &a).unwrap() - 1.).abs() < 1e-6);
    let mut b = a.clone();
    b.space.model_identity = "CAM++-weight-a-preprocess-b".into();
    assert!(matches!(
        cosine(&a, &b),
        Err(IdentityError::IncompatibleSpace)
    ));
    b.space = a.space.clone();
    b.values = vec![0., 0.];
    assert!(b.validate().is_err());
}

#[test]
fn profile_cannot_mix_feature_spaces_or_duplicate_enrollment_witnesses() {
    let space = FeatureSpace {
        model_identity: "fixed-space".into(),
        dimension: 2,
        sample_rate: 16000,
        normalization: "unit_l2".into(),
    };
    let id = EntityId::new();
    let sample = EntityId::new();
    let mut profile = VoiceProfileVersion {
        profile_id: id,
        person: PersonRef {
            entity_id: EntityId::new(),
        },
        revision: RevisionRef {
            entity_id: id,
            revision_id: RevisionId::new(),
            number: 1,
        },
        space: space.clone(),
        enrollment_sample_ids: vec![sample],
        features: vec![VoiceFeature {
            space,
            values: vec![0.6, 0.8],
        }],
        enabled: true,
    };
    profile.validate().unwrap();
    profile.features[0].space.model_identity = "upgraded-without-rebuild".into();
    assert!(profile.validate().is_err());
    profile.features[0].space = profile.space.clone();
    profile.features.push(profile.features[0].clone());
    profile.enrollment_sample_ids.push(sample);
    assert!(profile.validate().is_err());
}

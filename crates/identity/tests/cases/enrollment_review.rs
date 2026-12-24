//! Real encrypted repository; deterministic acoustic provider, not accuracy.
use super::*;
use memoweave_identity::enrollment_review::EnrollmentAdvice;

#[test]
fn guidance_counts_parent_recordings_and_never_exposes_biometrics_or_promotes_calibration() {
    let folder = tempfile::tempdir().unwrap();
    let setup = Setup::new(folder.path());
    let store = setup.store();
    let person = setup.person();
    let profile = EntityId::new();
    let source = audio(&setup.sources, UseScope::LongTerm, 200.);
    let first = store
        .enroll(&command(&setup, person, &source, false, profile, None))
        .unwrap();
    let review = store.review_profile(profile).unwrap();
    assert_eq!(review.sample_count, 1);
    assert_eq!(review.independent_recordings_lower_bound, 1);
    assert!(!review.suggested_sample_target_met);
    assert!(review.advice.contains(&EnrollmentAdvice::AddAnotherSample));
    assert!(
        review
            .advice
            .contains(&EnrollmentAdvice::UseAnotherRecording)
    );
    // Another excerpt from the same recording has a new source/hash, but the
    // same parent stream. It does not meet independent-recording guidance.
    let bytes = setup
        .sources
        .raw_bytes(&source.source, &source.use_scope)
        .unwrap();
    let mut next_bytes = bytes.clone();
    next_bytes[0] ^= 1;
    let mut meta = record(&next_bytes, UseScope::LongTerm);
    meta.source.stream_id = source.source.stream_id;
    meta.source.sequence = 2;
    let next = setup.sources.accept(meta, &next_bytes).unwrap();
    let second = store
        .enroll(&command(
            &setup,
            person,
            &next,
            false,
            profile,
            Some(first.profile_revision),
        ))
        .unwrap();
    let review = store.review_profile(profile).unwrap();
    assert_eq!(review.sample_count, 2);
    assert_eq!(review.voiced_ms, 20_000);
    assert_eq!(review.advice, vec![EnrollmentAdvice::UseAnotherRecording]);
    assert!(!review.suggested_sample_target_met);
    let third = audio(&setup.sources, UseScope::LongTerm, 201.);
    store
        .enroll(&command(
            &setup,
            person,
            &third,
            false,
            profile,
            Some(second.profile_revision),
        ))
        .unwrap();
    let calls = setup.calls.load(Ordering::SeqCst);
    let review = store.review_profile(profile).unwrap();
    assert!(review.suggested_sample_target_met && review.advice.is_empty());
    assert_eq!(review.independent_recordings_lower_bound, 2);
    let value = serde_json::to_value(review).unwrap();
    for forbidden in [
        "features",
        "vector",
        "pcm",
        "path",
        "automatic_matching_ready",
        "calibrated",
    ] {
        assert!(value.get(forbidden).is_none());
    }
    assert_eq!(setup.calls.load(Ordering::SeqCst), calls);
}

#[test]
fn guidance_rechecks_feature_permission_and_consent_instead_of_returning_cached_readiness() {
    let folder = tempfile::tempdir().unwrap();
    let setup = Setup::new(folder.path());
    let store = setup.store();
    let person = setup.person();
    let source = audio(&setup.sources, UseScope::LongTerm, 200.);
    let cmd = command(&setup, person, &source, false, EntityId::new(), None);
    store.enroll(&cmd).unwrap();
    assert!(store.review_profile(cmd.profile_id).is_ok());
    let calls = setup.calls.load(Ordering::SeqCst);
    setup.features.store(false, Ordering::SeqCst);
    assert!(store.review_profile(cmd.profile_id).is_err());
    setup.features.store(true, Ordering::SeqCst);
    assert!(store.review_profile(cmd.profile_id).is_ok());
    setup
        .sources
        .set_lifecycle(&cmd.consent_witness.source, SourceLifecycle::Deleted)
        .unwrap();
    assert!(store.review_profile(cmd.profile_id).is_err());
    assert_eq!(setup.calls.load(Ordering::SeqCst), calls);
}

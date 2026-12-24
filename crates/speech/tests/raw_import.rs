mod common;
use common::*;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_speech::*;
use std::sync::{Arc, atomic::AtomicBool};
fn view() -> RepresentationView {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, speech) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let bytes = b"raw-transfer contract fixture, not model quality";
    let source = sources.accept(record(bytes), bytes).unwrap();
    let commit = speech
        .record_recognition(
            &source,
            edit(&source, "不要改成已完成，金额1200.50。"),
            "local-asr-fixed",
        )
        .unwrap();
    sources
        .view(&commit.source.source, &commit.source.use_scope)
        .unwrap()
}
#[test]
fn re_admission_keeps_raw_words_ranges_and_history_but_rekeys_source_identity() {
    let mut v = view();
    let old = v.clone();
    let new = SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 1,
    };
    raw_import::rebind_raw_import(&mut v, &new, "local-asr-fixed").unwrap();
    raw_import::validate_raw_import(&v, "local-asr-fixed").unwrap();
    assert_eq!(
        serde_json::to_value(&v.units).unwrap(),
        serde_json::to_value(&old.units).unwrap()
    );
    assert_eq!(v.source, new);
    let before: TranscriptDocument =
        serde_json::from_value(old.extensions[0].payload.clone()).unwrap();
    let after: TranscriptDocument =
        serde_json::from_value(v.extensions[0].payload.clone()).unwrap();
    assert_ne!(
        before.utterances[0].utterance_id,
        after.utterances[0].utterance_id
    );
    assert_eq!(after.utterances[0].source, new);
    assert_eq!(
        serde_json::to_value(&before.utterances[0].revisions).unwrap(),
        serde_json::to_value(&after.utterances[0].revisions).unwrap()
    );
}
#[test]
fn copied_text_wrong_model_confirmation_and_dependencies_cannot_be_raw_re_admission() {
    let v = view();
    assert!(raw_import::validate_raw_import(&v, "other-model").is_err());
    let mut changed = v.clone();
    changed.units[0].text = "已经完成".into();
    assert!(raw_import::validate_raw_import(&changed, "local-asr-fixed").is_err());
    for field in ["confirmed_by_user", "conflict"] {
        let mut bad = v.clone();
        bad.extensions[0].payload["utterances"][0]["revisions"][0][field] = true.into();
        assert!(raw_import::validate_raw_import(&bad, "local-asr-fixed").is_err());
    }
    let mut correction = v.clone();
    correction.extensions[0].payload["utterances"][0]["revisions"][0]["origin"] =
        "user_correction".into();
    assert!(raw_import::validate_raw_import(&correction, "local-asr-fixed").is_err());
}

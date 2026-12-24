//! Replays public bytes uploaded by Android through the production Windows audio sink.
use super::super::capture_link_tests::{confirm_task, event_count, grant, voice_block};
use super::*;
use memoweave_capture_audio_windows::{
    AudioRoute,
    ingest::{CaptureIdentity, ClockAnchor},
};
use memoweave_ingestion::{
    import_media::decode_import_audio_segment,
    importers::{ImportCommitGate, ImportWorkerClient},
};
use std::sync::atomic::AtomicBool;
use zeroize::Zeroizing;

pub(super) fn eligible_audio(view: &RepresentationView) -> bool {
    view.audio_layout.as_ref().is_some_and(|layout| {
        layout.sample_rate == 16000
            && layout.channels == 1
            && (48_000..=160_000).contains(&layout.samples_per_channel)
    })
}

pub(super) fn replay(
    root: &DesktopRoot,
    sources: &[SourceRef],
    phone: &SourceRecord,
    task: EntityId,
) -> serde_json::Value {
    let scope = UseScope::LongTerm;
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap();
    let python = PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let decoder = ImportWorkerClient::open(workspace, python.clone()).unwrap();
    root.configure_import_speech(workspace, python).unwrap();
    let read_view =
        |record: &SourceRecord| root.modules.sources.view(&record.source, &scope).unwrap();
    let phone_view = read_view(phone);
    let original_text = &phone_view.units[0].text;
    let other = sources
        .iter()
        .filter_map(|source| root.modules.sources.current(source, &scope).ok())
        .find(|record| {
            let view = read_view(record);
            eligible_audio(&view)
                && view.units.len() == 1
                && view.units[0].text.chars().count() >= 40
                && &view.units[0].text != original_text
        })
        .expect("an independent uploaded speech excerpt");
    let pcm = |source: &SourceRecord, view: &RepresentationView| {
        let layout = view.audio_layout.as_ref().unwrap();
        let evidence = EvidenceRef {
            source: source.source.clone(),
            source_revision: source.revision.clone(),
            locator: EvidenceLocator::Audio {
                start_sample: 0,
                end_sample: layout.samples_per_channel,
                sample_rate: 16000,
                channel: 0,
            },
        };
        let raw = Zeroizing::new(
            root.modules
                .sources
                .display_raw_bytes(&source.source, &scope)
                .unwrap(),
        );
        let job = JobId::new();
        let revision = source.revision.clone();
        let gate: ImportCommitGate =
            Arc::new(move |current, record| current == job && record.revision == revision);
        decode_import_audio_segment(
            &decoder,
            source,
            &raw,
            &evidence,
            job,
            &AtomicBool::new(false),
            &gate,
        )
        .unwrap()
    };
    let known_pcm = pcm(phone, &phone_view);
    let other_pcm = pcm(&other, &read_view(&other));
    let OccurrenceTime::Interval { range } = &phone.time.occurred else {
        panic!("calibrated phone capture interval")
    };
    let resource = Resource {
        channel: Channel::Microphone,
        id: format!("dual-capture-replay:{}", RunId::new()),
    };
    grant(root, resource.clone());
    let sink = root.audio.capture_sink(false, Arc::default());
    let replay_windows = |samples: &[f32], at: TimeMark| {
        let identity = CaptureIdentity {
            stream_id: StreamId::new(),
            route: AudioRoute::Microphone {
                endpoint_id: "public-dual-replay".into(),
            },
            resource_id: resource.id.clone(),
            scope: scope.clone(),
            epochs: root.profile.policy().cache_stamp().unwrap().epochs,
            clock: ClockAnchor {
                qpc_100ns: 10_000_000,
                at,
                elapsed_ms: 1000,
                device_id: root.profile.identity().device,
                boot_id: BootId::new(),
            },
        };
        let (source, units) = sink
            .process(
                &identity,
                &voice_block(samples),
                "Public dual capture replay",
                Arc::new(|| true),
            )
            .unwrap();
        assert_eq!(units, 1);
        let record = root.modules.sources.current(&source, &scope).unwrap();
        let view = read_view(&record);
        (record, view)
    };
    let matched = replay_windows(&known_pcm, range.start.clone());
    let unrelated = replay_windows(&other_pcm, range.start.clone());
    let mut earlier = range.start.clone();
    earlier.utc -= chrono::Duration::hours(2);
    let different_time = replay_windows(&known_pcm, earlier);
    let group = |source| root.modules.canonical.group_status(source, &scope).unwrap();
    let expected = group(&phone.source);
    assert!(expected.current_verified);
    assert!(group(&matched.0.source).current_verified);
    assert_eq!(group(&matched.0.source).group, expected.group);
    assert_ne!(group(&unrelated.0.source).group, expected.group);
    assert_ne!(group(&different_time.0.source).group, expected.group);
    assert_eq!(confirm_task(root, &matched), task);
    let result = root.modules.tasks.task(task, &scope).unwrap();
    assert_eq!(result.origins.len(), 2);
    assert_eq!(event_count(root, "task.created"), 1);
    assert_eq!(event_count(root, "task.source_attached"), 1);
    let side_effects = root
        .profile
        .storage()
        .pending_outbox("phone-work-replay", 1000)
        .unwrap();
    assert!(
        !side_effects
            .iter()
            .any(|event| event.topic.starts_with("execution."))
    );
    serde_json::json!({
        "actual_android_original_opus": true, "same_input_pcm_replayed_through_windows_capture_sink": true,
        "windows_local_asr_units": 3, "original_phone_sha256": phone.content_sha256,
        "related_windows_sha256": matched.0.content_sha256, "separate_other_and_other_time": true,
        "task_count": 1, "task_original_sources": result.origins.len(), "execution_events": 0,
        "clock_schedule": "controlled occurrence alignment based on the phone transfer's observed interval",
        "review_proposals": "authored from the exact local transcription and applied by production native review",
    })
}

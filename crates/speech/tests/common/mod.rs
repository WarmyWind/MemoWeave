#![allow(dead_code)]
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_speech::*;
use memoweave_storage::*;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub fn record(bytes: &[u8]) -> SourceRecord {
    let at = TimeMark {
        utc: chrono::DateTime::parse_from_rfc3339("2026-10-12T02:00:00Z")
            .unwrap()
            .to_utc(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    };
    let pending = Availability::Unavailable {
        reason: UnavailableReason::Pending,
    };
    SourceRecord {
        schema_version: 1,
        source: SourceRef {
            device_id: DeviceId::new(),
            stream_id: StreamId::new(),
            sequence: 1,
        },
        revision: RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        },
        kind: SourceKind::ImportedAudio,
        resource: Resource {
            channel: Channel::ImportedAudio,
            id: "public-audio-test".into(),
        },
        display_name: "公开语音测试".into(),
        mime_type: "audio/x-pcm-f32le".into(),
        content_sha256: format!("{:x}", Sha256::digest(bytes)),
        content_bytes: bytes.len() as u64,
        time: TemporalContext {
            occurred: OccurrenceTime::Known { at: at.clone() },
            captured_at: at.clone(),
            received_at: at.clone(),
            recorded_at: at,
            valid: None,
            monotonic: None,
        },
        provenance: None,
        purpose: ImportPurpose::Background,
        use_scope: UseScope::LongTerm,
        availability: SourceAvailability {
            raw: pending.clone(),
            transcript: pending.clone(),
            excerpt: pending.clone(),
            image: pending,
        },
        processing: ProcessingState::Received,
        lifecycle: SourceLifecycle::Active,
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
    }
}
pub fn setup(
    path: &Path,
    allowed: Arc<AtomicBool>,
) -> (Storage, Arc<SourceStore>, TranscriptStore) {
    let mut registry = MigrationRegistry::default();
    registry.register(memoweave_ingestion::migration()).unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([14; 16]), [9; 32]);
    let db = Storage::open(path.join("main.db"), key.database_key().unwrap(), &registry).unwrap();
    let blobs = Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap());
    let sources = Arc::new(SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        blobs,
        Arc::new(move |_, _| allowed.load(Ordering::SeqCst)),
    ));
    let speech = TranscriptStore::new(sources.clone(), Arc::new(|_, _| true)); // contract fixture only
    (db, sources, speech)
}
pub fn edit(source: &SourceRecord, text: &str) -> TranscriptEdit {
    TranscriptEdit {
        operation_id: JobId::new(),
        expected_source_revision: source.revision.clone(),
        utterance_id: None,
        segment: AudioSegment {
            core_start: 1600,
            core_end: 16000,
            input_start: 0,
            input_end: 18000,
            forced_split: false,
            quality: SegmentQuality::Normal,
        },
        audio_layout: AudioLayout {
            samples_per_channel: 32000,
            sample_rate: 16000,
            channels: 1,
        },
        channel: 0,
        text: text.into(),
        input_fingerprint: None,
    }
}
pub fn user_witness(sources: &SourceStore, text: &str) -> EvidenceRef {
    let mut source = record(text.as_bytes());
    source.kind = SourceKind::UserCorrection;
    source.resource.channel = Channel::TextInput;
    source.resource.id = "explicit-user-correction".into();
    source.mime_type = "text/plain".into();
    let source = sources.accept(source, text.as_bytes()).unwrap();
    let view = RepresentationView {
        source: source.source.clone(),
        revision: source.revision.clone(),
        units: vec![ParsedUnit {
            unit: DocumentUnit::UserStatement,
            text: text.into(),
            audio_range: None,
        }],
        gaps: vec![],
        audio_layout: None,
        image_layout: None,
        extensions: vec![],
    };
    let source = sources
        .publish_representation(&source.source, &source.revision, view, false)
        .unwrap();
    EvidenceRef {
        source: source.source,
        source_revision: source.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::UserStatement,
            start_char: 0,
            end_char: text.chars().count() as u32,
        },
    }
}

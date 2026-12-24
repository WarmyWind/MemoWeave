use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_storage::{BlobStore, MigrationRegistry, ProfileKey, Storage};
use sha2::{Digest, Sha256};
use std::sync::Arc;
fn record(bytes: &[u8]) -> SourceRecord {
    let at = TimeMark {
        utc: chrono::DateTime::parse_from_rfc3339("2026-10-12T02:00:00Z")
            .unwrap()
            .to_utc(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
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
        kind: SourceKind::ImportedDocument,
        resource: Resource {
            channel: Channel::File,
            id: "granted-document".into(),
        },
        display_name: "虚构状态测试.md".into(),
        mime_type: "text/markdown".into(),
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
            raw: Availability::Available,
            transcript: Availability::Available,
            excerpt: Availability::Available,
            image: Availability::Unavailable {
                reason: UnavailableReason::NotCollected,
            },
        },
        processing: ProcessingState::Received,
        lifecycle: SourceLifecycle::Active,
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
    }
}
#[test]
fn failed_parse_is_retryable_without_losing_raw_or_marking_received_as_understood() {
    let temp = tempfile::tempdir().unwrap();
    let mut registry = MigrationRegistry::default();
    registry.register(memoweave_ingestion::migration()).unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::from_u128(93), [93; 32]);
    let db = Storage::open(
        temp.path().join("main.db"),
        key.database_key().unwrap(),
        &registry,
    )
    .unwrap();
    let sources = SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        Arc::new(BlobStore::new(temp.path().join("blobs"), &key).unwrap()),
        Arc::new(|_, _| true),
    );
    let bytes = b"stable raw import fixture";
    let source = sources.accept(record(bytes), bytes).unwrap();
    assert!(
        sources
            .mark_understood(&source.source, &source.revision)
            .is_err()
    );
    assert!(
        sources
            .mark_parse_failed(&source.source, &source.revision, |_| false)
            .is_err()
    );
    sources
        .mark_parse_failed(&source.source, &source.revision, |_| true)
        .unwrap();
    let failed = sources.current(&source.source, &source.use_scope).unwrap();
    assert_eq!(failed.processing, ProcessingState::Failed);
    assert_eq!(failed.availability.raw, Availability::Available);
    assert_eq!(
        sources
            .raw_bytes(&source.source, &source.use_scope)
            .unwrap(),
        bytes
    );
    assert!(
        sources
            .mark_understood(&source.source, &source.revision)
            .is_err()
    );
    let view = RepresentationView {
        source: source.source.clone(),
        revision: source.revision.clone(),
        units: vec![ParsedUnit {
            unit: DocumentUnit::Text,
            text: "stable parsed text".into(),
            audio_range: None,
        }],
        gaps: vec![ParseGap {
            unit: None,
            audio_range: None,
            reason: UnavailableReason::Pending,
        }],
        audio_layout: None,
        image_layout: None,
        extensions: vec![],
    };
    let partial = sources
        .publish_representation(&source.source, &source.revision, view, true)
        .unwrap();
    assert_eq!(
        partial.availability.excerpt,
        Availability::Partial {
            reason: UnavailableReason::Pending
        }
    );
    assert!(
        sources
            .mark_parse_failed(&source.source, &source.revision, |_| true)
            .is_err()
    );
    sources
        .mark_parse_failed(&source.source, &partial.revision, |_| true)
        .unwrap();
    assert_eq!(
        sources
            .current(&source.source, &source.use_scope)
            .unwrap()
            .processing,
        ProcessingState::PartiallyParsed
    );
}

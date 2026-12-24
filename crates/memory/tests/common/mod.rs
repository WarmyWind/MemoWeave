#![allow(dead_code)]
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::*;
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_storage::*;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub fn at(day: u32) -> TimeMark {
    TimeMark {
        utc: chrono::DateTime::parse_from_rfc3339(&format!("2026-11-{day:02}T02:00:00Z"))
            .unwrap()
            .to_utc(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    }
}
pub fn setup(
    path: &std::path::Path,
    allowed: Arc<AtomicBool>,
) -> (Storage, Arc<SourceStore>, MemoryRepository) {
    let mut registry = MigrationRegistry::default();
    registry.register(memoweave_ingestion::migration()).unwrap();
    registry.register(memoweave_memory::migration()).unwrap();
    registry
        .register(memoweave_memory::lifecycle::lifecycle_migration())
        .unwrap();
    registry
        .register(memoweave_memory::proposal_migration())
        .unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([8; 16]), [12; 32]);
    let db = Storage::open(path.join("main.db"), key.database_key().unwrap(), &registry).unwrap();
    let source_gate = allowed.clone();
    let sources = Arc::new(SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap()),
        Arc::new(move |_, _| source_gate.load(Ordering::SeqCst)),
    ));
    let repo = MemoryRepository::new(
        db.module_writer("MEM").unwrap(),
        db.read_view(),
        sources.clone(),
        Arc::new(move |_| allowed.load(Ordering::SeqCst)),
    )
    .unwrap();
    (db, sources, repo)
}
pub fn source(sources: &SourceStore, text: &str, day: u32, scope: UseScope) -> EvidenceRef {
    source_with_record_hook(sources, text, day, scope, |_| {})
}
pub fn source_with_record_hook(
    sources: &SourceStore,
    text: &str,
    day: u32,
    scope: UseScope,
    before_accept: impl Fn(&SourceRecord),
) -> EvidenceRef {
    let availability = SourceAvailability {
        raw: Availability::Available,
        transcript: Availability::Unavailable {
            reason: UnavailableReason::NotCollected,
        },
        excerpt: Availability::Unavailable {
            reason: UnavailableReason::Pending,
        },
        image: Availability::Unavailable {
            reason: UnavailableReason::NotCollected,
        },
    };
    let record = SourceRecord {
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
        kind: SourceKind::UserCorrection,
        resource: Resource {
            channel: Channel::TextInput,
            id: "consented-test-input".into(),
        },
        display_name: "虚构确认语句".into(),
        mime_type: "text/plain".into(),
        content_sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
        content_bytes: text.len() as u64,
        time: TemporalContext {
            occurred: OccurrenceTime::Known { at: at(day) },
            captured_at: at(day),
            received_at: at(day),
            recorded_at: at(day),
            valid: None,
            monotonic: None,
        },
        provenance: None,
        purpose: if matches!(scope, UseScope::RunOnly { .. }) {
            ImportPurpose::ThisRun
        } else {
            ImportPurpose::Background
        },
        use_scope: scope,
        availability,
        processing: ProcessingState::Received,
        lifecycle: SourceLifecycle::Active,
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
    };
    before_accept(&record);
    let saved = sources.accept(record, text.as_bytes()).unwrap();
    let view = RepresentationView {
        source: saved.source.clone(),
        revision: saved.revision.clone(),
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
    let parsed = sources
        .publish_representation(&saved.source, &saved.revision, view, false)
        .unwrap();
    EvidenceRef {
        source: parsed.source,
        source_revision: parsed.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::UserStatement,
            start_char: 0,
            end_char: text.chars().count() as u32,
        },
    }
}
pub fn proposal(
    evidence: EvidenceRef,
    text: &str,
    deadline: &str,
    from: u32,
    scope: UseScope,
) -> MemoryProposal {
    MemoryProposal {
        schema_version: 1,
        proposal_id: RunId::new(),
        kind: ProposalKind::Add,
        expected_revision: None,
        corrects: None,
        candidate: ClaimBody {
            subject: None,
            project: None,
            predicate: "task.deadline".into(),
            fields: BTreeMap::from([("deadline".into(), json!(deadline))]),
            valid: BusinessValidity::Known {
                from: at(from),
                until: None,
            },
            origin: AssertionOrigin::UserStatement,
            confirmed_by_user: true,
            confidence: None,
            verifications: vec![],
            evidence: vec![evidence.clone()],
            use_scope: scope,
        },
        witnesses: vec![FieldWitness {
            field: "deadline".into(),
            evidence: evidence.clone(),
            exact_quote: text.into(),
            literal_value: Some(deadline.into()),
        }],
        input_revisions: vec![evidence.source_revision],
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        producer_identity: "user-interface".into(),
    }
}
pub fn query(valid: u32, known: u32, scope: UseScope) -> MemoryQuery {
    MemoryQuery {
        project: None,
        subject: None,
        predicate: Some("task.deadline".into()),
        valid_at: at(valid),
        known_at: at(known),
        include_unknown: true,
        use_scope: scope,
        limit: 100,
    }
}
pub fn deadline(repo: &MemoryRepository, valid: u32, known: u32) -> String {
    repo.query(&query(valid, known, UseScope::LongTerm))
        .unwrap()[0]
        .claim
        .body
        .fields["deadline"]
        .as_str()
        .unwrap()
        .into()
}

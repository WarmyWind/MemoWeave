//! Real SQLCipher/BlobStore/ING resolver; parsed text is an authored fixture.
use super::*;
use memoweave_ingestion::*;
use memoweave_policy::{Channel, Resource};
use memoweave_storage::{BlobStore, MigrationRegistry, ProfileKey, Storage};
use sha2::{Digest, Sha256};
use std::thread::JoinHandle;
type FilterResult = Result<(Vec<FulltextHit>, Option<serde_json::Value>), ToolError>;
#[test]
fn native_project_scope_prevents_a_version_family_from_reintroducing_another_source(){
    let s=Setup::new();let other=s.add("same-work-v1.md",311);let chosen=s.add("same-work-v2.md",722);
    assert!(s.sources.document_versions(std::slice::from_ref(&chosen.source),||true).unwrap().members.len()>1);
    let guard=PiVersions::new(s.sources.clone(),Arc::new(AtomicBool::new(false)));
    let(hits,selection)=guard.filter_scoped(s.hits(&[chosen.clone(),other.clone()]),&epochs(),&||true,&|source|*source==chosen.source).unwrap();
    assert!(selection.is_none());assert_eq!(hits.len(),1);assert_eq!(hits[0].reference.source,chosen.source);assert!(!hits[0].exact_text.contains("311.00"));assert!(guard.pending(&epochs(),&||true).is_none());
}
fn epochs() -> Epochs {
    Epochs {
        policy: 1,
        deletion: 1,
    }
}
struct Setup {
    _temp: tempfile::TempDir,
    _db: Storage,
    sources: Arc<SourceStore>,
    allow: Arc<AtomicBool>,
}
impl Setup {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let mut schema = MigrationRegistry::default();
        for m in [
            memoweave_ingestion::migration(),
            binary_retention_migration(),
            canonical_links::canonical_links_migration(),
            lifecycle_migration(),
            reassessment_migration(),
            batch_jobs::batch_jobs_migration(),
            document_versions::migration(),
        ] {
            schema.register(m).unwrap();
        }
        let key = ProfileKey::from_bytes(uuid::Uuid::new_v4(), [136; 32]);
        let db = Storage::open(
            temp.path().join("main.db"),
            key.database_key().unwrap(),
            &schema,
        )
        .unwrap();
        let allow = Arc::new(AtomicBool::new(true));
        let a = allow.clone();
        let sources = Arc::new(SourceStore::new(
            db.module_writer("ING").unwrap(),
            db.read_view(),
            Arc::new(BlobStore::new(temp.path().join("blobs"), &key).unwrap()),
            Arc::new(move |_, _| a.load(Ordering::Acquire)),
        ));
        Self {
            _temp: temp,
            _db: db,
            sources,
            allow,
        }
    }
    fn add(&self, name: &str, amount: u32) -> EvidenceRef {
        let body = format!(
            "Explicit authored fixture. The lighthouse project requires checking original receipts, keeping separate review records, recording unresolved questions and obtaining confirmation before submission. This is proposed financial information, never proof of work completion. Proposed ceiling: {amount}.00 yuan."
        );
        self.body(name, &body)
    }
    fn body(&self, name: &str, body: &str) -> EvidenceRef {
        let at = TimeMark {
            utc: chrono::Utc::now(),
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        };
        let unavailable = Availability::Unavailable {
            reason: UnavailableReason::Pending,
        };
        let raw = self
            .sources
            .accept(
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
                        id: RunId::new().to_string(),
                    },
                    display_name: name.into(),
                    mime_type: "text/plain".into(),
                    content_sha256: format!("{:x}", Sha256::digest(body.as_bytes())),
                    content_bytes: body.len() as u64,
                    time: TemporalContext {
                        occurred: OccurrenceTime::Unknown {
                            reason: UnknownTimeReason::NotProvided,
                        },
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
                        transcript: unavailable.clone(),
                        excerpt: unavailable.clone(),
                        image: unavailable,
                    },
                    processing: ProcessingState::Received,
                    lifecycle: SourceLifecycle::Active,
                    epochs: epochs(),
                },
                body.as_bytes(),
            )
            .unwrap();
        self.publish(&raw, body)
    }
    fn publish(&self, raw: &SourceRecord, body: &str) -> EvidenceRef {
        let parsed = self
            .sources
            .publish_representation(
                &raw.source,
                &raw.revision,
                RepresentationView {
                    source: raw.source.clone(),
                    revision: raw.revision.clone(),
                    units: vec![ParsedUnit {
                        unit: DocumentUnit::Text,
                        text: body.into(),
                        audio_range: None,
                    }],
                    gaps: vec![],
                    audio_layout: None,
                    image_layout: None,
                    extensions: vec![],
                },
                false,
            )
            .unwrap();
        self.sources
            .register_document_version(&parsed.source, &parsed.revision, &epochs(), || true)
            .unwrap();
        EvidenceRef {
            source: parsed.source,
            source_revision: parsed.revision,
            locator: EvidenceLocator::Text {
                unit: DocumentUnit::Text,
                start_char: 0,
                end_char: body.chars().count() as u32,
            },
        }
    }
    fn hits(&self, refs: &[EvidenceRef]) -> Vec<FulltextHit> {
        refs.iter()
            .map(|r| FulltextHit {
                document_key: key(&r.source),
                reference: r.clone(),
                exact_text: self
                    .sources
                    .resolve(r, &UseScope::LongTerm)
                    .unwrap()
                    .exact_text
                    .unwrap(),
                project: None,
                rank: 0.,
            })
            .collect()
    }
    fn start(&self, refs: &[EvidenceRef]) -> (Arc<PiVersions>, JoinHandle<FilterResult>) {
        self.start_hits(self.hits(refs))
    }
    fn start_hits(&self, hits: Vec<FulltextHit>) -> (Arc<PiVersions>, JoinHandle<FilterResult>) {
        let guard = PiVersions::new(self.sources.clone(), Arc::new(AtomicBool::new(false)));
        let run = guard.clone();
        let allow = self.allow.clone();
        let handle = std::thread::spawn(move || {
            run.filter(hits, &epochs(), &|| {
                allow.load(Ordering::Acquire) && !run.stop.load(Ordering::Acquire)
            })
        });
        (guard, handle)
    }
}
fn pending(guard: &PiVersions) -> BuiltinVersionChoice {
    let at = Instant::now();
    loop {
        if let Some(p) = guard.pending(&epochs(), &|| true) {
            return p;
        }
        assert!(at.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn choose(
    guard: &PiVersions,
    p: &BuiltinVersionChoice,
    sources: &[SourceRef],
    separate: bool,
) -> Result<(), ToolError> {
    guard.decide(
        p.ticket,
        &p.snapshot_sha256,
        sources,
        separate,
        &epochs(),
        &|| true,
    )
}

#[test]
fn selected_version_outside_top_hits_is_resolved_without_releasing_the_unselected_text() {
    let s = Setup::new();
    let old = s.add("budget-v1.txt", 111);
    let current = s.add("budget-v2.txt", 999);
    let seq = s._db.memory_seq().unwrap();
    let (guard, handle) = s.start(std::slice::from_ref(&old));
    let p = pending(&guard);
    assert_eq!(p.groups.len(), 1);
    assert_eq!(p.groups[0].len(), 2);
    assert!(!handle.is_finished());
    choose(&guard, &p, std::slice::from_ref(&current.source), false).unwrap();
    let (hits, note) = handle.join().unwrap().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].reference.source, current.source);
    assert!(hits[0].exact_text.contains("999.00"));
    assert!(!hits[0].exact_text.contains("111.00"));
    assert_eq!(
        s.sources
            .resolve(&hits[0].reference, &UseScope::LongTerm)
            .unwrap()
            .exact_text
            .as_ref(),
        Some(&hits[0].exact_text)
    );
    assert_eq!(note.unwrap()["final_adoption_confirmed"], false);
    assert_eq!(
        choose(&guard, &p, std::slice::from_ref(&old.source), false),
        Err(ToolError::Stale)
    );
    let (again, _) = guard.filter(s.hits(&[old]), &epochs(), &|| true).unwrap();
    assert_eq!(again[0].reference.source, current.source);
    assert!(guard.pending(&epochs(), &|| true).is_none());
    assert_eq!(s._db.memory_seq().unwrap(), seq);
}
#[test]
fn choosing_a_version_with_a_short_search_span_rereads_its_actual_budget_value() {
    let s = Setup::new();
    let a = s.add("budget-v1.txt", 111);
    let b = s.add("budget-v2.txt", 999);
    let mut hits = s.hits(&[a, b.clone()]);
    for hit in &mut hits {
        hit.reference.locator = EvidenceLocator::Text {
            unit: DocumentUnit::Text,
            start_char: 0,
            end_char: 32,
        };
        hit.exact_text = hit.exact_text.chars().take(32).collect();
        assert!(!hit.exact_text.contains("999.00"));
    }
    let (guard, handle) = s.start_hits(hits);
    let p = pending(&guard);
    choose(&guard, &p, std::slice::from_ref(&b.source), false).unwrap();
    let (quotes, _) = handle.join().unwrap().unwrap();
    assert_eq!(quotes.len(), 1);
    assert!(quotes[0].exact_text.contains("999.00"));
    assert_eq!(
        s.sources
            .resolve(&quotes[0].reference, &UseScope::LongTerm)
            .unwrap()
            .exact_text
            .as_ref(),
        Some(&quotes[0].exact_text)
    );
}
#[test]
fn forged_ticket_snapshot_nonmember_duplicate_and_incomplete_groups_do_not_approve() {
    let s = Setup::new();
    let a = s.add("budget-v1.txt", 111);
    s.add("budget-v2.txt", 999);
    let c = s.add("schedule-v1.txt", 111);
    s.add("schedule-v2.txt", 999);
    let outsider = s.add("unrelated.txt", 765);
    let (guard, handle) = s.start(&[a.clone(), c.clone()]);
    let p = pending(&guard);
    assert_eq!(p.groups.len(), 2);
    assert_eq!(
        guard.decide(
            RunId::new(),
            &p.snapshot_sha256,
            &[],
            true,
            &epochs(),
            &|| true
        ),
        Err(ToolError::Stale)
    );
    assert_eq!(
        guard.decide(p.ticket, &"0".repeat(64), &[], true, &epochs(), &|| true),
        Err(ToolError::Stale)
    );
    assert_eq!(
        choose(&guard, &p, std::slice::from_ref(&a.source), false),
        Err(ToolError::Invalid)
    );
    assert_eq!(
        choose(&guard, &p, &[a.source.clone(), a.source.clone()], false),
        Err(ToolError::Invalid)
    );
    assert_eq!(
        choose(&guard, &p, &[a.source.clone(), outsider.source], false),
        Err(ToolError::Invalid)
    );
    choose(&guard, &p, &[a.source.clone(), c.source.clone()], false).unwrap();
    let (hits, _) = handle.join().unwrap().unwrap();
    assert_eq!(hits.len(), 2);
    assert!(
        hits.iter()
            .all(|h| h.reference.source == a.source || h.reference.source == c.source)
    );
}
#[test]
fn separate_comparison_returns_each_version_with_distinct_real_references() {
    let s = Setup::new();
    let a = s.add("budget-v1.txt", 111);
    let b = s.add("budget-v2.txt", 999);
    let (guard, handle) = s.start(std::slice::from_ref(&a));
    let p = pending(&guard);
    choose(&guard, &p, &[], true).unwrap();
    let (hits, note) = handle.join().unwrap().unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!(note.unwrap()["compare_separately"], true);
    assert!(hits.iter().any(|h| h.reference.source == a.source));
    assert!(hits.iter().any(|h| h.reference.source == b.source));
}
#[test]
fn revision_change_invalidates_the_visible_preview_and_cannot_be_adopted() {
    let s = Setup::new();
    let a = s.add("budget-v1.txt", 111);
    let b = s.add("budget-v2.txt", 999);
    let (guard, handle) = s.start(&[a]);
    let p = pending(&guard);
    let raw = s.sources.current(&b.source, &UseScope::LongTerm).unwrap();
    s.publish(
        &raw,
        "Explicit replacement with completely different content; previous preview is stale.",
    );
    assert_eq!(
        choose(&guard, &p, std::slice::from_ref(&b.source), false),
        Err(ToolError::Stale)
    );
    assert!(guard.pending(&epochs(), &|| true).is_none());
    assert!(handle.join().unwrap().is_err());
    assert!(guard.stop.load(Ordering::Acquire));
}
#[test]
fn revocation_cancel_and_expiry_release_no_unresolved_version_text() {
    for mode in 0..3 {
        let s = Setup::new();
        let a = s.add("budget-v1.txt", 111);
        s.add("budget-v2.txt", 999);
        let (guard, handle) = s.start(&[a]);
        let p = pending(&guard);
        match mode {
            0 => s.allow.store(false, Ordering::Release),
            1 => {
                guard.stop.store(true, Ordering::Release);
                guard.clear();
            }
            _ => {
                guard.state.lock().unwrap().pending.as_mut().unwrap().at = Instant::now() - WAIT;
            }
        }
        assert!(guard.pending(&epochs(), &|| true).is_none());
        assert!(handle.join().unwrap().is_err());
        assert!(choose(&guard, &p, &[], true).is_err());
    }
}
#[test]
fn identical_readable_content_does_not_force_a_version_question() {
    let s = Setup::new();
    let a = s.add("budget-v1.txt", 111);
    s.add("budget-v2.txt", 111);
    let (guard, handle) = s.start(&[a]);
    let (hits, note) = handle.join().unwrap().unwrap();
    assert_eq!(hits.len(), 1);
    assert!(note.is_none());
    assert!(guard.pending(&epochs(), &|| true).is_none());
}
#[test]
fn more_than_sixteen_candidates_fails_without_silently_selecting_a_subset() {
    let s = Setup::new();
    let mut first = None;
    for i in 1..=17 {
        let source = s.add(&format!("budget-v{i}.txt"), i * 100);
        if first.is_none() {
            first = Some(source);
        }
    }
    let (guard, handle) = s.start(&[first.unwrap()]);
    assert!(matches!(
        handle.join().unwrap(),
        Err(ToolError::Unavailable)
    ));
    assert!(guard.pending(&epochs(), &|| true).is_none());
}
#[test]
fn model_admission_requires_current_revisions_even_when_historical_resolution_remains_available() {
    let s = Setup::new();
    let old = s.add("budget-v1.txt", 111);
    assert!(crate::desktop_pi::model_context_current(
        &s.sources,
        std::slice::from_ref(&old),
        |_| true
    ));
    let current = s.sources.current(&old.source, &UseScope::LongTerm).unwrap();
    s.publish(
        &current,
        "Explicit new revision. The old budget must not be reused as current.",
    );
    assert!(s.sources.resolve(&old, &UseScope::LongTerm).is_ok());
    assert!(!crate::desktop_pi::model_context_current(
        &s.sources,
        &[old],
        |_| true
    ));
}
#[test]
fn model_admission_rechecks_source_access_excerpts_and_external_consent() {
    let s = Setup::new();
    let reference = s.add("budget-v1.txt", 111);
    assert!(crate::desktop_pi::model_context_current(
        &s.sources,
        std::slice::from_ref(&reference),
        |_| true
    ));
    assert!(!crate::desktop_pi::model_context_current(
        &s.sources,
        std::slice::from_ref(&reference),
        |_| false
    ));
    s.allow.store(false, Ordering::Release);
    assert!(!crate::desktop_pi::model_context_current(
        &s.sources,
        std::slice::from_ref(&reference),
        |_| true
    ));
    s.allow.store(true, Ordering::Release);
    let mut availability = s
        .sources
        .current(&reference.source, &UseScope::LongTerm)
        .unwrap()
        .availability;
    availability.excerpt = Availability::Unavailable {
        reason: UnavailableReason::Expired,
    };
    s.sources
        .set_availability(&reference.source, availability)
        .unwrap();
    assert!(!crate::desktop_pi::model_context_current(
        &s.sources,
        &[reference],
        |_| true
    ));
    assert!(crate::desktop_pi::model_context_current(
        &s.sources,
        &[],
        |_| false
    ));
}

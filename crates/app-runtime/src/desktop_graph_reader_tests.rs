//! Authored provider inputs in the real Root/SQLCipher/POL/retention graph.
//! Media bytes are public assets; authored text is not ASR/OCR quality truth.
#[path = "desktop_graph_ui_fixture_tests.rs"]
mod ui_fixture;
use super::*;
use crate::native_batch::FrozenBatch;
use memoweave_ingestion::batch_jobs::{BatchItemResult, BatchItemState, BatchJobs};
use memoweave_lifecycle::retention::{RetentionClass, RetentionRegistration};
use memoweave_memory::{AssertionOrigin, ClaimBody, FieldWitness, MemoryProposal, ProposalKind};
use serde_json::json;
fn ask(root: &DesktopRoot, action: DesktopAction) -> DesktopView {
    let label = format!("{action:?}");
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
    .unwrap_or_else(|error| panic!("{label}: {error:?}"))
}
struct Fixture {
    root: Arc<DesktopRoot>,
    _dir: tempfile::TempDir,
    event: EntityId,
    reference: EvidenceRef,
}
fn fixture(kind: SourceKind, raw: &[u8], value: &str, expired: bool) -> Fixture {
    fixture_source(kind, raw, value, expired, true)
}

#[test]
fn person_candidates_keep_their_document_and_disappear_when_memory_is_closed() {
    let text = "姓名：张琳；称呼：张工；身份：工程师；项目角色：验收负责人\n姓名：张琳；身份：运营";
    let fixture = fixture(SourceKind::ImportedDocument, text.as_bytes(), text, false);
    let action = || DesktopAction::ListPeople {
        event: Some(fixture.event),
        after: None,
        query: "张琳".into(),
    };
    let DesktopView::PersonDirectory { items, .. } = ask(&fixture.root, action()) else {
        panic!("missing directory");
    };
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|item| {
        item.person.is_none()
            && item.voice_revision.is_none()
            && item
                .links
                .iter()
                .any(|link| link.relation == memoweave_memory_graph::Relation::MentionedIn)
    }));
    assert!(items.iter().any(|item| {
        item.addresses == ["张工"]
            && item
                .evidence
                .as_deref()
                .is_some_and(|e| e.contains("验收负责人"))
    }));
    let mention = graph(&fixture)
        .edges
        .into_iter()
        .find(|edge| {
            edge.relation == memoweave_memory_graph::Relation::MentionedIn
                && edge.to.starts_with("source:")
        })
        .unwrap();
    let read = || DesktopAction::ReadGraphEdge {
        event: Some(fixture.event),
        after: None,
        focus: None,
        edge: mention.clone(),
    };
    let DesktopView::GraphEdgeDetail { detail } = ask(&fixture.root, read()) else {
        panic!("missing relation evidence");
    };
    assert_eq!(detail.origin, GraphEvidenceOrigin::TextRule);
    let quote = &detail.sources[0].units[0].text;
    assert!(text.contains(quote) && quote.contains("张琳") && quote != text);
    ask(
        &fixture.root,
        DesktopAction::SetMemorySettings {
            enabled: false,
            expected_policy: fixture
                .root
                .profile
                .policy()
                .cache_stamp()
                .unwrap()
                .epochs
                .policy,
        },
    );
    assert!(
        fixture
            .root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: action(),
            })
            .is_err()
    );
    assert!(
        fixture
            .root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: read(),
            })
            .is_err()
    );
}
fn fixture_source(
    kind: SourceKind,
    raw: &[u8],
    value: &str,
    expired: bool,
    record_batch: bool,
) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(&dir.path().join("profile"), None).unwrap();
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: root.profile.policy().cache_stamp().unwrap().epochs.policy,
        },
    );
    let (event, reference) =
        add_fixture_source(&root, dir.path(), kind, raw, value, expired, record_batch);
    Fixture {
        root,
        event,
        reference,
        _dir: dir,
    }
}

fn add_fixture_source(
    root: &DesktopRoot,
    directory: &Path,
    kind: SourceKind,
    raw: &[u8],
    value: &str,
    expired: bool,
    record_batch: bool,
) -> (EntityId, EvidenceRef) {
    let audio = kind == SourceKind::ImportedAudio;
    let image = kind == SourceKind::ImportedImage;
    let file = directory.join(if audio {
        "public-audio.wav"
    } else if image {
        "public-image.png"
    } else {
        "authored-graph.txt"
    });
    std::fs::write(&file, raw).unwrap();
    let selection = root
        .stage_selected_batch(FrozenBatch::from_files(&[file]).unwrap())
        .unwrap();
    let source = SourceRef {
        device_id: root.profile.identity().device,
        stream_id: StreamId::new(),
        sequence: 1,
    };
    let resource = Resource {
        channel: if audio {
            Channel::ImportedAudio
        } else if image {
            Channel::ImportedImage
        } else {
            Channel::File
        },
        id: format!("root-import-{}", source.stream_id),
    };
    let snapshot = root.profile.policy().snapshot().unwrap();
    let mut grants = snapshot.grants;
    grants.push(Grant {
        id: GrantId::new(),
        permission: Permission::Memory,
        resources: [resource.clone()].into_iter().collect(),
        purposes: ["work_memory".into()].into_iter().collect(),
        use_scope: UseScope::LongTerm,
        external_providers: Default::default(),
        expires_at: None,
        revoked: false,
    });
    root.profile
        .policy()
        .replace_grants(
            snapshot.epochs.policy,
            grants,
            "explicit-authored-graph-fixture",
        )
        .unwrap();
    let epochs = root.profile.policy().cache_stamp().unwrap().epochs;
    let at = now();
    let unavailable = Availability::Unavailable {
        reason: UnavailableReason::Pending,
    };
    let record = SourceRecord {
        schema_version: 1,
        source: source.clone(),
        revision: RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        },
        kind,
        resource,
        display_name: selection.files[0].name.clone(),
        mime_type: if audio {
            "audio/wav"
        } else if image {
            "image/png"
        } else {
            "text/plain"
        }
        .into(),
        content_sha256: format!("{:x}", Sha256::digest(raw)),
        content_bytes: raw.len() as u64,
        time: TemporalContext {
            occurred: OccurrenceTime::Unknown {
                reason: UnknownTimeReason::NotProvided,
            },
            captured_at: at.clone(),
            received_at: at.clone(),
            recorded_at: at.clone(),
            valid: None,
            monotonic: None,
        },
        provenance: None,
        purpose: ImportPurpose::Background,
        use_scope: UseScope::LongTerm,
        availability: SourceAvailability {
            raw: Availability::Available,
            excerpt: unavailable.clone(),
            transcript: unavailable.clone(),
            image: unavailable,
        },
        processing: ProcessingState::Received,
        lifecycle: SourceLifecycle::Active,
        epochs: epochs.clone(),
    };
    let anchor = at.utc.timestamp_millis();
    root.profile
        .retention()
        .register_batch(
            vec![
                RetentionRegistration {
                    key: text_retention_key(&source),
                    owner: "ING".into(),
                    class: RetentionClass::WorkText,
                    anchor_ms: anchor,
                    explicit_until_ms: None,
                    sources: vec![source.clone()],
                    derived_keys: vec![],
                },
                RetentionRegistration {
                    key: binary_retention_key(&source),
                    owner: "ING".into(),
                    class: if audio {
                        RetentionClass::OriginalAudio
                    } else {
                        RetentionClass::FixedOriginal
                    },
                    anchor_ms: if expired { anchor - 2000 } else { anchor },
                    explicit_until_ms: Some(if expired {
                        anchor - 1
                    } else {
                        anchor + 86_400_000
                    }),
                    sources: vec![source.clone()],
                    derived_keys: vec![],
                },
            ],
            epochs.clone(),
        )
        .unwrap();
    // Producer-only fixture store. All reads below use the actual Root's gates.
    let producer = SourceStore::new(
        root.profile.storage().module_writer("ING").unwrap(),
        root.profile.storage().read_view(),
        Arc::new(root.profile.blobs().unwrap()),
        Arc::new(|_, _| true),
    );
    let accepted = producer.accept(record, raw).unwrap();
    let audio_layout = audio.then(|| {
        let mut offset = 12usize;
        let mut rate = 16000u32;
        let mut channels = 1u16;
        let mut align = 2u16;
        let mut length = 0u64;
        while offset + 8 <= raw.len() {
            let size = u32::from_le_bytes(raw[offset + 4..offset + 8].try_into().unwrap()) as usize;
            let start = offset + 8;
            if &raw[offset..offset + 4] == b"fmt " && size >= 16 && start + 16 <= raw.len() {
                channels = u16::from_le_bytes(raw[start + 2..start + 4].try_into().unwrap());
                rate = u32::from_le_bytes(raw[start + 4..start + 8].try_into().unwrap());
                align = u16::from_le_bytes(raw[start + 12..start + 14].try_into().unwrap());
            }
            if &raw[offset..offset + 4] == b"data" {
                length = size as u64;
            }
            offset = start + size + (size % 2);
        }
        AudioLayout {
            samples_per_channel: length / u64::from(align),
            sample_rate: rate,
            channels,
        }
    });
    let unit = if audio {
        DocumentUnit::TranscriptSegment {
            segment_zero_based: 0,
        }
    } else if image {
        DocumentUnit::OcrLine { line_zero_based: 0 }
    } else {
        DocumentUnit::Text
    };
    let range = audio_layout.as_ref().map(|l| EvidenceLocator::Audio {
        start_sample: 0,
        end_sample: l.samples_per_channel,
        sample_rate: l.sample_rate,
        channel: 0,
    });
    let parsed = producer
        .publish_representation(
            &source,
            &accepted.revision,
            RepresentationView {
                source: source.clone(),
                revision: accepted.revision.clone(),
                units: vec![ParsedUnit {
                    unit: unit.clone(),
                    text: value.into(),
                    audio_range: range,
                }],
                gaps: vec![],
                audio_layout,
                image_layout: image.then(|| ImageLayout {
                    width: u32::from_be_bytes(raw[16..20].try_into().unwrap()),
                    height: u32::from_be_bytes(raw[20..24].try_into().unwrap()),
                }),
                extensions: vec![],
            },
            false,
        )
        .unwrap();
    let reference = EvidenceRef {
        source: source.clone(),
        source_revision: parsed.revision.clone(),
        locator: EvidenceLocator::Text {
            unit,
            start_char: 0,
            end_char: value.chars().count() as u32,
        },
    };
    assert!(
        root.modules
            .sources
            .current(&source, &UseScope::LongTerm)
            .is_ok(),
        "actual Root source gate denied fixture"
    );
    if !record_batch {
        return (
            EntityId::try_from(selection.id.as_uuid()).unwrap(),
            reference,
        );
    }
    let q = BatchJobs::new(
        root.profile.storage().module_writer("ING").unwrap(),
        root.profile.storage().read_view(),
        Arc::new(|_| true),
    );
    let mut batch = q
        .begin(
            &selection,
            &[source],
            ImportPurpose::Background,
            epochs,
            anchor,
        )
        .unwrap();
    let item = batch.items[0].id;
    for (from, to, result) in [
        (BatchItemState::AwaitingBytes, BatchItemState::Queued, None),
        (BatchItemState::Queued, BatchItemState::Running, None),
        (
            BatchItemState::Running,
            BatchItemState::Parsed,
            Some(BatchItemResult {
                revision: parsed.revision,
                units: 1,
                gaps: 0,
                processing_ms: 0,
                gap_reasons: vec![],
            }),
        ),
    ] {
        q.transition(&batch, item, from, to, result).unwrap();
        batch = q.get(batch.id).unwrap();
    }
    (EntityId::try_from(batch.id.as_uuid()).unwrap(), reference)
}
fn model_fact(f: &Fixture, value: &str) -> memoweave_memory::ClaimRevision {
    model_fact_project(f, value, None)
}
fn model_fact_project(
    f: &Fixture,
    value: &str,
    project: Option<EntityId>,
) -> memoweave_memory::ClaimRevision {
    model_fact_with_evidence(f, value, project, vec![f.reference.clone()])
}

fn model_fact_with_evidence(
    f: &Fixture,
    value: &str,
    project: Option<EntityId>,
    evidence: Vec<EvidenceRef>,
) -> memoweave_memory::ClaimRevision {
    let input_revisions = evidence.iter().map(|r| r.source_revision.clone()).collect();
    let witnesses: Vec<_> = evidence
        .iter()
        .enumerate()
        .map(|(index, reference)| {
            let (field, quote) = if index == 0 {
                ("value".into(), value.to_owned())
            } else {
                let quote = f
                    .root
                    .modules
                    .sources
                    .resolve(reference, &UseScope::LongTerm)
                    .unwrap()
                    .exact_text
                    .unwrap();
                (format!("supporting_note_{index}"), quote)
            };
            FieldWitness {
                field,
                evidence: reference.clone(),
                exact_quote: quote.clone(),
                literal_value: Some(quote),
            }
        })
        .collect();
    let fields = witnesses
        .iter()
        .map(|witness| (witness.field.clone(), json!(witness.exact_quote)))
        .collect();
    f.root
        .modules
        .memory
        .submit_model(
            MemoryProposal {
                schema_version: 1,
                proposal_id: RunId::new(),
                kind: ProposalKind::Add,
                expected_revision: None,
                corrects: None,
                candidate: ClaimBody {
                    subject: None,
                    project,
                    predicate: "note".into(),
                    fields,
                    valid: BusinessValidity::Unknown {
                        reason: "authored read contract".into(),
                    },
                    origin: AssertionOrigin::ModelSuggestion,
                    confirmed_by_user: false,
                    confidence: None,
                    verifications: vec![],
                    evidence,
                    use_scope: UseScope::LongTerm,
                },
                witnesses,
                input_revisions,
                epochs: f.root.profile.policy().cache_stamp().unwrap().epochs,
                producer_identity: "authored-graph-contract-not-a-model".into(),
            },
            "authored-graph-contract-not-a-model",
            now(),
        )
        .unwrap()
}
fn graph(f: &Fixture) -> memoweave_memory_graph::GraphSlice {
    let DesktopView::MemoryGraph { graph } = ask(
        &f.root,
        DesktopAction::GetMemoryGraph {
            event: Some(f.event),
            after: None,
        },
    ) else {
        panic!()
    };
    graph
}
fn read(f: &Fixture, node: &str) -> Box<GraphNodeDetail> {
    let DesktopView::GraphNodeDetail { detail } = ask(
        &f.root,
        DesktopAction::ReadGraphNode {
            event: Some(f.event),
            after: None,
            node: node.into(),
            focus: None,
        },
    ) else {
        panic!()
    };
    detail
}
#[test]
fn real_root_projects_unconfirmed_facts_and_exact_quotes_without_creating_people() {
    let f = fixture(
        SourceKind::ImportedDocument,
        b"Authored graph control",
        "Authored graph control",
        false,
    );
    let fact = model_fact(&f, "Authored graph control");
    let g = graph(&f);
    let node = g.nodes.iter().find(|n| n.kind == NodeKind::Fact).unwrap();
    assert_eq!(node.revision.as_ref(), Some(&fact.revision));
    assert!(!g.nodes.iter().any(|n| n.kind == NodeKind::Person));
    assert!(
        g.edges
            .iter()
            .any(|e| e.relation == memoweave_memory_graph::Relation::CandidateFact)
    );
    let detail = read(&f, &node.id);
    assert_eq!(detail.fact.as_ref().unwrap().state, "unconfirmed");
    assert_eq!(detail.sources[0].units[0].text, "Authored graph control");
    assert_eq!(detail.fact.as_ref().unwrap().effective_time, "生效时间未知");
    let edge = g
        .edges
        .iter()
        .find(|edge| edge.to == node.id && edge.from.starts_with("source:"))
        .unwrap();
    let DesktopView::GraphEdgeDetail { detail } = ask(
        &f.root,
        DesktopAction::ReadGraphEdge {
            event: Some(f.event),
            after: None,
            focus: Some(GraphFocus {
                node: node.id.clone(),
                hops: 1,
            }),
            edge: edge.clone(),
        },
    ) else {
        panic!("missing source proof")
    };
    assert_eq!(detail.origin, GraphEvidenceOrigin::ModelSuggestion);
    assert_eq!(detail.sources[0].units[0].text, "Authored graph control");
    let mut invented = edge.clone();
    invented.evidence_key = "invented".into();
    assert!(
        f.root
            .read_graph_edge(Some(f.event), None, None, &invented)
            .is_err()
    );
    assert!(
        f.root
            .read_graph_node(Some(f.event), None, "fact:forged", None)
            .is_err()
    );
}

#[test]
fn focus_reaches_another_batch_through_a_shared_fact_and_rechecks_both_sources() {
    let f = fixture(
        SourceKind::ImportedDocument,
        b"Approved amount 82400",
        "Approved amount 82400",
        false,
    );
    let directory = f._dir.path().join("related-batch");
    std::fs::create_dir(&directory).unwrap();
    let (_, peer) = add_fixture_source(
        &f.root,
        &directory,
        SourceKind::ImportedDocument,
        b"Written quote 82400",
        "Written quote 82400",
        false,
        true,
    );
    model_fact_with_evidence(
        &f,
        "Approved amount 82400",
        None,
        vec![f.reference.clone(), peer.clone()],
    );
    let start = format!("source:{}", f.reference.source.idempotency_key());
    let peer_id = format!("source:{}", peer.source.idempotency_key());
    assert!(!graph(&f).nodes.iter().any(|node| node.id == peer_id));
    let get = |hops| {
        let DesktopView::MemoryGraph { graph } = ask(
            &f.root,
            DesktopAction::GetMemoryNeighborhood {
                event: Some(f.event),
                after: None,
                node: start.clone(),
                hops,
            },
        ) else {
            panic!("missing neighborhood")
        };
        graph
    };
    assert!(!get(1).nodes.iter().any(|node| node.id == peer_id));
    let two = get(2);
    assert!(two.nodes.iter().any(|node| node.id == peer_id));
    assert!(!two.anchors.contains(&peer_id));
    let edge = two
        .edges
        .iter()
        .find(|e| e.from == peer_id)
        .unwrap()
        .clone();
    let focus = GraphFocus {
        node: start.clone(),
        hops: 2,
    };
    let DesktopView::GraphEdgeDetail { detail } = f
        .root
        .read_graph_edge(Some(f.event), None, Some(&focus), &edge)
        .unwrap()
    else {
        panic!("missing relation evidence")
    };
    assert_eq!(detail.sources[0].units[0].text, "Written quote 82400");
    assert!(
        f.root
            .read_graph_node(Some(f.event), None, &peer_id, Some(&focus))
            .is_ok()
    );
    assert!(
        f.root
            .read_graph_node(Some(f.event), None, &peer_id, None)
            .is_err()
    );
    let mut neighborhood_ms = Vec::new();
    let mut edge_ms = Vec::new();
    for _ in 0..30 {
        let start = std::time::Instant::now();
        assert_eq!(get(2).edges, two.edges);
        neighborhood_ms.push(start.elapsed().as_secs_f64() * 1000.0);
        let start = std::time::Instant::now();
        assert!(
            f.root
                .read_graph_edge(Some(f.event), None, Some(&focus), &edge)
                .is_ok()
        );
        edge_ms.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    neighborhood_ms.sort_by(f64::total_cmp);
    edge_ms.sort_by(f64::total_cmp);
    println!(
        "GRAPH_ROOT samples=30 neighborhood_p95_ms={:.3} edge_p95_ms={:.3}",
        neighborhood_ms[28], edge_ms[28]
    );
    f.root.delete_source(&peer.source).unwrap();
    assert!(
        f.root
            .read_graph_edge(Some(f.event), None, Some(&focus), &edge)
            .is_err()
    );
}
#[test]
fn permission_revoked_after_native_assembly_suppresses_the_entire_old_detail() {
    let f = fixture(
        SourceKind::ImportedDocument,
        b"Authored revoke control",
        "Authored revoke control",
        false,
    );
    model_fact(&f, "Authored revoke control");
    let node = graph(&f)
        .nodes
        .into_iter()
        .find(|n| n.kind == NodeKind::Fact)
        .unwrap();
    let root = f.root.clone();
    let mut revoke = move |_: &GraphNode| {
        let p = root.profile.policy();
        let n = p.cache_stamp().unwrap().epochs.policy;
        p.replace_grants(n, vec![], "actual-graph-read-in-flight-revocation")
            .unwrap();
    };
    assert!(
        f.root
            .read_graph_node_observed(Some(f.event), None, &node.id, None, &mut revoke)
            .is_err()
    );
    assert!(
        f.root
            .read_graph_node(Some(f.event), None, &node.id, None)
            .is_err()
    );
}
#[test]
fn a_linked_project_is_an_actual_mem_entity_and_the_proposed_scope_stays_distinct() {
    use memoweave_memory::{Entity, EntityKind};
    let text = "灯塔项目的编写验证说明。";
    let f = fixture(SourceKind::ImportedDocument, text.as_bytes(), text, false);
    let project = f
        .root
        .modules
        .memory
        .create_entity(
            Entity {
                id: EntityId::new(),
                kind: EntityKind::Project,
                name: "灯塔项目".into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            f.root.profile.policy().cache_stamp().unwrap().epochs,
        )
        .unwrap();
    model_fact_project(&f, text, Some(project.entity.id));
    let g = graph(&f);
    let node = g
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Project)
        .unwrap();
    assert_eq!(node.entity, Some(project.entity.id));
    assert_eq!(node.revision.as_ref(), Some(&project.revision));
    assert!(
        g.edges
            .iter()
            .any(|e| e.to == node.id && e.status == "candidate_scope")
    );
    assert!(read(&f, &node.id).fact.is_none());
    let DesktopView::WorkReport { report } = ask(
        &f.root,
        DesktopAction::RunWorkspaceCommand {
            text: "生成上月灯塔项目的汇报".into(),
            event: None,
        },
    ) else {
        panic!("known project scope should save a report");
    };
    assert_eq!(
        report.coverage.as_ref().unwrap().project.as_deref(),
        Some("灯塔项目")
    );
    let DesktopView::WorkReports { reports, .. } =
        ask(&f.root, DesktopAction::ListWorkReports { after: None })
    else {
        panic!("missing report catalogue");
    };
    assert!(
        reports.iter().any(
            |row| row.id == report.body.entity_id && row.project.as_deref() == Some("灯塔项目")
        )
    );
}
#[test]
#[ignore = "requires acquired public AISHELL4 WAV; explicit native media read validation"]
fn real_public_wav_bytes_use_display_permission_without_reopening_a_parse_job() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let bytes = std::fs::read(
        workspace.join("data/public/derived/asr-comparison/aishell4-L_R003S01C02-006-M-125.wav"),
    )
    .unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(&bytes)),
        "4f5acc2ad0f73aa2bda46560a699e6df59f648fad3d346e37ae48c1d5313b826"
    );
    let f = fixture(
        SourceKind::ImportedAudio,
        &bytes,
        "编写的回看控制文字，不是ASR质量真值。",
        false,
    );
    let node = graph(&f)
        .nodes
        .into_iter()
        .find(|n| n.kind == NodeKind::Audio)
        .unwrap();
    let d = read(&f, &node.id);
    let handle = d.sources[0].media_handle.unwrap();
    assert!(
        f.root
            .modules
            .sources
            .raw_bytes(&f.reference.source, &UseScope::LongTerm)
            .is_err()
    );
    let DesktopView::SourceMedia {
        base64, mime_type, ..
    } = f.root.read_graph_media(handle).unwrap()
    else {
        panic!()
    };
    assert_eq!(mime_type, "audio/wav");
    assert_eq!(STANDARD.decode(base64).unwrap(), bytes);
    ask(
        &f.root,
        DesktopAction::SetMemorySettings {
            enabled: false,
            expected_policy: f.root.profile.policy().cache_stamp().unwrap().epochs.policy,
        },
    );
    assert!(f.root.read_graph_media(handle).is_err());
}
#[test]
#[ignore = "requires acquired public AISHELL4 WAV; explicit actual retention validation"]
fn an_expired_original_keeps_the_actual_independent_text_readable_and_no_media_handle() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let bytes = std::fs::read(
        workspace.join("data/public/derived/asr-comparison/aishell4-L_R003S01C02-006-M-125.wav"),
    )
    .unwrap();
    let text = "编写的保留验证转录，不是ASR识别质量真值。";
    let f = fixture(SourceKind::ImportedAudio, &bytes, text, true);
    let node = graph(&f)
        .nodes
        .into_iter()
        .find(|n| n.kind == NodeKind::Audio)
        .unwrap();
    assert_eq!(node.availability, "text_only");
    let d = read(&f, &node.id);
    let s = &d.sources[0];
    assert_eq!(s.availability["raw"].state, "unavailable");
    assert_eq!(s.availability["transcript"].state, "available");
    assert_eq!(s.units[0].text, text);
    assert!(s.media_handle.is_none());
    assert!(
        f.root
            .modules
            .sources
            .display_raw_bytes(&f.reference.source, &UseScope::LongTerm)
            .is_err()
    );
}
#[test]
#[ignore = "requires acquired public PowerToys PNG; explicit native media read validation"]
fn public_image_bytes_are_bound_to_the_selected_current_source_and_unknown_handles_fail() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let bytes =
        std::fs::read(workspace.join("data/public/raw/microsoft-PowerToys/doc/specs/workflow.png"))
            .unwrap();
    let f = fixture(
        SourceKind::ImportedImage,
        &bytes,
        "编写的图片回看备注，不是OCR识别结果。",
        false,
    );
    let node = graph(&f)
        .nodes
        .into_iter()
        .find(|n| n.kind == NodeKind::Image)
        .unwrap();
    let detail = read(&f, &node.id);
    let handle = detail.sources[0].media_handle.unwrap();
    let DesktopView::SourceMedia { base64, .. } = f.root.read_graph_media(handle).unwrap() else {
        panic!()
    };
    assert_eq!(STANDARD.decode(base64).unwrap(), bytes);
    assert!(f.root.read_graph_media(RunId::new()).is_err());
    assert!(
        f.root
            .delete_source(&f.reference.source)
            .unwrap()
            .local_complete
    );
    assert!(f.root.read_graph_media(handle).is_err());
    assert!(
        f.root
            .read_graph_node(Some(f.event), None, &node.id, None)
            .is_err()
    );
}

#[test]
fn actual_root_focus_expands_relations_and_cannot_lookup_an_unlisted_node() {
    let text = "Existing focus project authored focus control";
    let f = fixture(SourceKind::ImportedDocument, text.as_bytes(), text, false);
    model_fact(&f, text);
    // A fact, source, and event form a real triangle; add an actual project
    // linked to another fact so the source's second hop contains a new record.
    let project = f
        .root
        .modules
        .memory
        .create_entity(
            memoweave_memory::Entity {
                id: EntityId::new(),
                kind: memoweave_memory::EntityKind::Project,
                name: "Existing focus project".into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            f.root.profile.policy().cache_stamp().unwrap().epochs,
        )
        .unwrap();
    model_fact_project(&f, text, Some(project.entity.id));
    let source = graph(&f)
        .nodes
        .into_iter()
        .find(|n| n.source.is_some())
        .unwrap();
    let run = |hops| {
        let DesktopView::MemoryGraph { graph } = ask(
            &f.root,
            DesktopAction::GetMemoryNeighborhood {
                event: Some(f.event),
                after: None,
                node: source.id.clone(),
                hops,
            },
        ) else {
            panic!()
        };
        graph
    };
    let one = run(1);
    let two = run(2);
    assert!(!one.nodes.iter().any(|n| n.kind == NodeKind::Project));
    assert!(
        two.nodes
            .iter()
            .any(|n| n.entity == Some(project.entity.id))
    );
    assert_eq!(one.center.as_deref(), Some(source.id.as_str()));
    assert_eq!(run(1).nodes, one.nodes);
    assert!(
        f.root
            .memory_neighborhood(Some(f.event), None, "entity:forged", 2)
            .is_err()
    );
    assert!(
        f.root
            .memory_neighborhood(Some(f.event), None, &source.id, 3)
            .is_err()
    );
    f.root.delete_source(&f.reference.source).unwrap();
    assert!(
        f.root
            .memory_neighborhood(Some(f.event), None, &source.id, 2)
            .is_err()
    );
}

fn user_fact(
    f: &Fixture,
    reference: EvidenceRef,
    value: &str,
    old: Option<RevisionRef>,
) -> memoweave_memory::ClaimRevision {
    let (correction, epochs) = f
        .root
        .user_inputs
        .publish(
            "Explicit authored graph correction",
            f.root.profile.policy().cache_stamp().unwrap().epochs.policy,
            |_| value.into(),
        )
        .unwrap();
    f.root
        .modules
        .memory
        .confirm_user(
            MemoryProposal {
                schema_version: 1,
                proposal_id: RunId::new(),
                kind: if old.is_some() {
                    ProposalKind::CorrectObservation
                } else {
                    ProposalKind::Add
                },
                expected_revision: old.clone(),
                corrects: old,
                candidate: ClaimBody {
                    subject: None,
                    project: None,
                    predicate: "note".into(),
                    fields: [("value".into(), json!(value))].into_iter().collect(),
                    valid: BusinessValidity::Unknown {
                        reason: "authored correction contract".into(),
                    },
                    origin: AssertionOrigin::UserStatement,
                    confirmed_by_user: true,
                    confidence: None,
                    verifications: vec![],
                    evidence: vec![reference.clone(), correction.clone()],
                    use_scope: UseScope::LongTerm,
                },
                witnesses: vec![FieldWitness {
                    field: "value".into(),
                    evidence: correction.clone(),
                    exact_quote: value.into(),
                    literal_value: Some(value.into()),
                }],
                input_revisions: vec![reference.source_revision, correction.source_revision],
                epochs,
                producer_identity: "explicit-authored-user-correction".into(),
            },
            now(),
        )
        .unwrap()
}

#[test]
fn same_event_fact_correction_replaces_edge_proofs_and_survives_real_profile_reopen() {
    let text = "Old authored value.\nCorrected authored value.";
    let f = fixture(SourceKind::ImportedDocument, text.as_bytes(), text, false);
    let mut old_ref = f.reference.clone();
    old_ref.locator = EvidenceLocator::Text {
        unit: DocumentUnit::Text,
        start_char: 0,
        end_char: 19,
    };
    let old = user_fact(&f, old_ref, "Old authored value.", None);
    let old_node = graph(&f)
        .nodes
        .into_iter()
        .find(|n| n.kind == NodeKind::Fact)
        .unwrap();
    assert_eq!(old_node.revision.as_ref(), Some(&old.revision));
    let mut new_ref = f.reference.clone();
    new_ref.locator = EvidenceLocator::Text {
        unit: DocumentUnit::Text,
        start_char: 20,
        end_char: text.chars().count() as u32,
    };
    let new = user_fact(
        &f,
        new_ref,
        "Corrected authored value.",
        Some(old.revision.clone()),
    );
    let updated = graph(&f);
    assert_eq!(updated.center, Some(format!("event:{}", f.event)));
    assert!(!updated.nodes.iter().any(|n| n.id == old_node.id));
    assert!(
        !updated
            .edges
            .iter()
            .any(|e| e.evidence_key == old.revision.revision_id.to_string())
    );
    assert!(
        updated
            .edges
            .iter()
            .any(|e| e.evidence_key == new.revision.revision_id.to_string())
    );
    assert!(
        f.root
            .read_graph_node(Some(f.event), None, &old_node.id, None)
            .is_err()
    );
    let current = updated
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Fact)
        .unwrap()
        .clone();
    assert_eq!(
        read(&f, &current.id).sources[0].units[0].text,
        "Corrected authored value."
    );
    let Fixture {
        root,
        _dir,
        event,
        reference,
    } = f;
    drop(root);
    let started = std::time::Instant::now();
    let root = loop {
        match DesktopRoot::open(&_dir.path().join("profile"), None) {
            Ok(root) => break root,
            Err(_error) if started.elapsed() < std::time::Duration::from_secs(5) => {
                std::thread::sleep(std::time::Duration::from_millis(20))
            }
            Err(error) => panic!("real profile reopen: {error:?}"),
        }
    };
    let reopened = Fixture {
        root,
        _dir,
        event,
        reference,
    };
    let cold = graph(&reopened);
    assert_eq!(cold.nodes, updated.nodes);
    assert_eq!(cold.edges, updated.edges);
    assert_eq!(
        read(&reopened, &current.id).fact.unwrap().fields["value"],
        json!("Corrected authored value.")
    );
    reopened
        .root
        .delete_source(&reopened.reference.source)
        .unwrap();
    assert!(
        reopened
            .root
            .read_graph_node(Some(event), None, &current.id, None)
            .is_err()
    );
}

#[test]
#[ignore = "requires acquired public PowerToys PNG; explicit native handle capacity validation"]
fn a_hundred_actual_media_details_retain_no_more_than_sixty_four_native_handles() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let bytes =
        std::fs::read(workspace.join("data/public/raw/microsoft-PowerToys/doc/specs/workflow.png"))
            .unwrap();
    let f = fixture(
        SourceKind::ImportedImage,
        &bytes,
        "authored media capacity note, not OCR",
        false,
    );
    let node = graph(&f)
        .nodes
        .into_iter()
        .find(|n| n.kind == NodeKind::Image)
        .unwrap();
    let mut curve = vec![];
    let mut first = None;
    for i in 1..=100 {
        let d = read(&f, &node.id);
        let handle = d.sources[0].media_handle.unwrap();
        first.get_or_insert(handle);
        let count = f.root.graph_media.lock().unwrap().len();
        assert!(count <= 64);
        if i % 20 == 0 {
            curve.push(json!({"reads":i,"native_metadata_handles":count}));
        }
    }
    assert_eq!(f.root.graph_media.lock().unwrap().len(), 64);
    let retained = f
        .root
        .graph_media
        .lock()
        .unwrap()
        .keys()
        .copied()
        .collect::<Vec<_>>();
    assert!(
        retained
            .iter()
            .all(|id| f.root.read_graph_media(*id).is_ok())
    );
    f.root.delete_source(&f.reference.source).unwrap();
    assert!(
        retained
            .iter()
            .all(|id| f.root.read_graph_media(*id).is_err())
    );
    println!("GRAPH_NATIVE_HANDLES={}", json!(curve));
}

#[test]
fn screen_source_with_event_visual_reports_keyframe_and_summary_in_graph_and_reader() {
    let mut png = vec![0u8; 32];
    png[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    png[16..20].copy_from_slice(&16u32.to_be_bytes());
    png[20..24].copy_from_slice(&16u32.to_be_bytes());
    let f = fixture(SourceKind::ImportedImage, &png, "Q4 营收 120万", true);
    let event_id = EntityId::new();
    let entry = crate::kb_store::StoredTimelineEntry {
        id: event_id,
        entry_type: "work_event".into(),
        source_type: "screen".into(),
        title: "窗口记录 · 灯塔计划".into(),
        body: "Q4 营收 120万".into(),
        occurred_date: "2026-12-19".into(),
        occurred_time: "07:00".into(),
        occurred_ms: 1_797_634_800_000,
        tags: vec!["屏幕".into()],
        project_id: None,
        person_ids: vec![],
        todo_status: None,
        source_ref: Some(f.reference.source.clone()),
        extra_source_refs: vec![],
        source_label: Some("灯塔计划".into()),
        dedupe_key: None,
        created_ms: 1_797_634_800_000,
        updated_ms: 1_797_634_800_000,
        deleted: false,
    };
    f.root.kb.upsert_timeline_entry(&entry).unwrap();
    let kf_dir = f.root.perception.keyframes_dir();
    std::fs::create_dir_all(&kf_dir).unwrap();
    let rel = format!("{event_id}.png");
    std::fs::write(kf_dir.join(&rel), b"\x89PNG\r\n\x1a\n").unwrap();
    f.root
        .perception
        .upsert_event_visual(&crate::perception_policy::EventVisualRecord {
            event_id: event_id.to_string(),
            keyframe_rel: Some(rel),
            visual_summary: Some("柱状图显示 Q4 为 120，绿色向上箭头。".into()),
            visual_model: Some("glm-5.4".into()),
            visual_status: "done".into(),
            window_label: Some("灯塔计划".into()),
            updated_ms: 1_797_634_800_000,
        })
        .unwrap();

    let node = graph(&f)
        .nodes
        .into_iter()
        .find(|n| n.kind == NodeKind::Image)
        .expect("image source node");
    assert_eq!(node.availability, "keyframe_and_summary");
    let detail = read(&f, &node.id);
    assert_eq!(detail.node.availability, "keyframe_and_summary");
}

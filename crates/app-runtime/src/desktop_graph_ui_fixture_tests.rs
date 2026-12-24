//! Real default Root profile for native UI traversal. Public bytes and a replay
//! of a previously measured ASR result; authored contact links/action times.
use super::*;

fn scroll_controls(
    f: &Fixture,
    template: &SourceRef,
) -> Vec<(std::path::PathBuf, SourceRef, RevisionRef)> {
    let mut rows = vec![];
    for i in 0..34 {
        if i == 20 {
            continue;
        }
        let source = SourceRef {
            device_id: f.root.profile.identity().device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let name = format!("scroll-control-{i:03}.txt");
        let text =
            format!("Explicit authored timeline scroll control {i}; not natural work history.");
        let file = f._dir.path().join(&name);
        std::fs::write(&file, &text).unwrap();
        rows.push((file, source, name, text));
    }
    let policy = f.root.profile.policy();
    let snapshot = policy.snapshot().unwrap();
    let mut grants = snapshot.grants;
    grants.push(Grant {
        id: GrantId::new(),
        permission: Permission::Memory,
        resources: rows
            .iter()
            .map(|(_, s, _, _)| Resource {
                channel: Channel::File,
                id: format!("root-import-{}", s.stream_id),
            })
            .collect(),
        purposes: ["work_memory".into()].into_iter().collect(),
        use_scope: UseScope::LongTerm,
        external_providers: Default::default(),
        expires_at: None,
        revoked: false,
    });
    let epochs = policy
        .replace_grants(
            snapshot.epochs.policy,
            grants,
            "explicit-authored-scroll-controls",
        )
        .unwrap();
    let original = f
        .root
        .modules
        .sources
        .current(template, &UseScope::LongTerm)
        .unwrap();
    let anchor = now().utc.timestamp_millis();
    let producer = SourceStore::new(
        f.root.profile.storage().module_writer("ING").unwrap(),
        f.root.profile.storage().read_view(),
        Arc::new(f.root.profile.blobs().unwrap()),
        Arc::new(|_, _| true),
    );
    let mut result = vec![];
    for (file, source, name, text) in rows {
        f.root
            .profile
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
                        class: RetentionClass::FixedOriginal,
                        anchor_ms: anchor,
                        explicit_until_ms: Some(anchor + 86400000),
                        sources: vec![source.clone()],
                        derived_keys: vec![],
                    },
                ],
                epochs.clone(),
            )
            .unwrap();
        let mut record = original.clone();
        record.source = source.clone();
        record.revision = RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        };
        record.resource = Resource {
            channel: Channel::File,
            id: format!("root-import-{}", source.stream_id),
        };
        record.display_name = name;
        record.mime_type = "text/plain".into();
        record.content_sha256 = format!("{:x}", Sha256::digest(text.as_bytes()));
        record.content_bytes = text.len() as u64;
        record.processing = ProcessingState::Received;
        record.epochs = epochs.clone();
        record.availability.excerpt = Availability::Unavailable {
            reason: UnavailableReason::Pending,
        };
        let accepted = producer.accept(record, text.as_bytes()).unwrap();
        let parsed = producer
            .publish_representation(
                &source,
                &accepted.revision,
                RepresentationView {
                    source: source.clone(),
                    revision: accepted.revision.clone(),
                    units: vec![ParsedUnit {
                        unit: DocumentUnit::Text,
                        text,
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
        result.push((file, source, parsed.revision));
    }
    result
}

#[test]
#[ignore = "explicit public audio/document Root UI profile export; no fresh model inference"]
fn export_real_root_graph_ui_profile() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let output = workspace.join("artifacts/desktop/graph-root-ui-fixture.json");
    let wav =
        workspace.join("data/public/derived/asr-comparison/aishell4-L_R003S01C02-006-M-125.wav");
    let raw = std::fs::read(&wav).unwrap();
    let audio_sha = format!("{:x}", Sha256::digest(&raw));
    assert_eq!(
        audio_sha,
        "4f5acc2ad0f73aa2bda46560a699e6df59f648fad3d346e37ae48c1d5313b826"
    );
    let matrix_path =
        workspace.join("evals/modules/OPS/evidence-progress/default-speech/matrix.json");
    let matrix: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&matrix_path).unwrap()).unwrap();
    let sample = matrix["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == "aishell4-L_R003S01C02-006-M-125")
        .unwrap();
    assert_eq!(sample["sha256"].as_str(), Some(audio_sha.as_str()));
    let text = sample["hypothesis"].as_str().unwrap();
    let f = fixture_source(SourceKind::ImportedAudio, &raw, text, false, false);

    let doc_file =
        workspace.join("data/public/raw/microsoft-PowerToys/doc/specs/FancyZones-DCR.md");
    let doc_bytes = std::fs::read(&doc_file).unwrap();
    let doc_sha = format!("{:x}", Sha256::digest(&doc_bytes));
    assert_eq!(
        doc_sha,
        "a28a1abe3cda24c6a1fe75b000561d5f32081aa6cd445f1286b11d486a1b2af3"
    );
    let doc_text = std::str::from_utf8(&doc_bytes).unwrap();
    let doc_path = f._dir.path().join("FancyZones-DCR.md");
    std::fs::write(&doc_path, &doc_bytes).unwrap();
    let source = SourceRef {
        device_id: f.root.profile.identity().device,
        stream_id: StreamId::new(),
        sequence: 1,
    };
    let resource = Resource {
        channel: Channel::File,
        id: format!("root-import-{}", source.stream_id),
    };
    let policy = f.root.profile.policy();
    let snapshot = policy.snapshot().unwrap();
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
    let epochs = policy
        .replace_grants(
            snapshot.epochs.policy,
            grants,
            "explicit-authored-ui-fixture-document",
        )
        .unwrap();
    let mut record = f
        .root
        .modules
        .sources
        .current(&f.reference.source, &UseScope::LongTerm)
        .unwrap();
    record.source = source.clone();
    record.revision = RevisionRef {
        entity_id: EntityId::new(),
        revision_id: RevisionId::new(),
        number: 1,
    };
    record.kind = SourceKind::ImportedDocument;
    record.resource = resource;
    record.display_name = "FancyZones-DCR.md".into();
    record.mime_type = "text/markdown".into();
    record.content_sha256 = doc_sha.clone();
    record.content_bytes = doc_bytes.len() as u64;
    record.processing = ProcessingState::Received;
    record.epochs = epochs.clone();
    record.availability = SourceAvailability {
        raw: Availability::Available,
        excerpt: Availability::Unavailable {
            reason: UnavailableReason::Pending,
        },
        transcript: Availability::Unavailable {
            reason: UnavailableReason::NotCollected,
        },
        image: Availability::Unavailable {
            reason: UnavailableReason::NotCollected,
        },
    };
    let anchor = now().utc.timestamp_millis();
    f.root
        .profile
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
                    class: RetentionClass::FixedOriginal,
                    anchor_ms: anchor,
                    explicit_until_ms: Some(anchor + 86400000),
                    sources: vec![source.clone()],
                    derived_keys: vec![],
                },
            ],
            epochs.clone(),
        )
        .unwrap();
    let producer = SourceStore::new(
        f.root.profile.storage().module_writer("ING").unwrap(),
        f.root.profile.storage().read_view(),
        Arc::new(f.root.profile.blobs().unwrap()),
        Arc::new(|_, _| true),
    );
    let accepted = producer.accept(record, &doc_bytes).unwrap();
    let parsed = producer
        .publish_representation(
            &source,
            &accepted.revision,
            RepresentationView {
                source: source.clone(),
                revision: accepted.revision.clone(),
                units: vec![ParsedUnit {
                    unit: DocumentUnit::Text,
                    text: doc_text.into(),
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
    let doc_ref = EvidenceRef {
        source: source.clone(),
        source_revision: parsed.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::Text,
            start_char: 0,
            end_char: doc_text.chars().count() as u32,
        },
    };
    let person = f
        .root
        .modules
        .memory
        .create_entity(
            memoweave_memory::Entity {
                id: EntityId::new(),
                kind: memoweave_memory::EntityKind::Person,
                name: "界面核对联系人".into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            epochs,
        )
        .unwrap();
    let statement =
        "请把这两份资料关联到界面核对联系人；这是编写的界面控制，不代表真实说话人身份。";
    let (correction, epochs) = f
        .root
        .user_inputs
        .publish(
            "编写的资料联系人关联",
            f.root.profile.policy().cache_stamp().unwrap().epochs.policy,
            |_| statement.into(),
        )
        .unwrap();
    let claim = f
        .root
        .modules
        .memory
        .confirm_user(
            MemoryProposal {
                schema_version: 1,
                proposal_id: RunId::new(),
                kind: ProposalKind::Add,
                expected_revision: None,
                corrects: None,
                candidate: ClaimBody {
                    subject: Some(person.entity.id),
                    project: None,
                    predicate: "source_contact".into(),
                    fields: [("value".into(), json!(statement))].into_iter().collect(),
                    valid: BusinessValidity::Unknown {
                        reason: "explicit UI relation control".into(),
                    },
                    origin: AssertionOrigin::UserStatement,
                    confirmed_by_user: true,
                    confidence: None,
                    verifications: vec![],
                    evidence: vec![f.reference.clone(), doc_ref.clone(), correction.clone()],
                    use_scope: UseScope::LongTerm,
                },
                witnesses: vec![FieldWitness {
                    field: "value".into(),
                    evidence: correction.clone(),
                    exact_quote: statement.into(),
                    literal_value: Some(statement.into()),
                }],
                input_revisions: vec![
                    f.reference.source_revision.clone(),
                    doc_ref.source_revision.clone(),
                    correction.source_revision,
                ],
                epochs: epochs.clone(),
                producer_identity: "explicit-authored-ui-contact".into(),
            },
            now(),
        )
        .unwrap();

    let controls = scroll_controls(&f, &doc_ref.source);
    let epochs = f.root.profile.policy().cache_stamp().unwrap().epochs;
    let q = BatchJobs::new(
        f.root.profile.storage().module_writer("ING").unwrap(),
        f.root.profile.storage().read_view(),
        Arc::new(|_| true),
    );
    let mut target = None;
    // Thirty-four persistent logical import actions make scroll restoration
    // observable. Their simulated action times are not capture timestamps.
    for i in 0..34 {
        let pad = controls.iter().find(|(p, _, _)| {
            p.file_name().unwrap().to_string_lossy() == format!("scroll-control-{i:03}.txt")
        });
        let paths = if i == 20 {
            vec![f._dir.path().join("public-audio.wav"), doc_path.clone()]
        } else {
            vec![pad.unwrap().0.clone()]
        };
        let selection = FrozenBatch::from_files(&paths).unwrap().preview;
        let sources = selection
            .files
            .iter()
            .map(|m| {
                if m.name == "public-audio.wav" {
                    f.reference.source.clone()
                } else if m.name == "FancyZones-DCR.md" {
                    source.clone()
                } else {
                    pad.unwrap().1.clone()
                }
            })
            .collect::<Vec<_>>();
        let mut batch = q
            .begin(
                &selection,
                &sources,
                ImportPurpose::Background,
                epochs.clone(),
                anchor - i * 60_000,
            )
            .unwrap();
        for item in batch.items.clone() {
            let revision = if item.source == f.reference.source {
                f.reference.source_revision.clone()
            } else if item.source == source {
                doc_ref.source_revision.clone()
            } else {
                pad.unwrap().2.clone()
            };
            for (from, to, result) in [
                (BatchItemState::AwaitingBytes, BatchItemState::Queued, None),
                (BatchItemState::Queued, BatchItemState::Running, None),
                (
                    BatchItemState::Running,
                    BatchItemState::Parsed,
                    Some(BatchItemResult {
                        revision,
                        units: 1,
                        gaps: 0,
                        processing_ms: 0,
                        gap_reasons: vec![],
                    }),
                ),
            ] {
                q.transition(&batch, item.id, from, to, result).unwrap();
                batch = q.get(batch.id).unwrap();
            }
        }
        if i == 20 {
            target = Some(EntityId::try_from(batch.id.as_uuid()).unwrap());
        }
    }
    let target = target.unwrap();
    let DesktopView::MemoryGraph { graph } = ask(
        &f.root,
        DesktopAction::GetMemoryGraph {
            event: Some(target),
            after: None,
        },
    ) else {
        panic!()
    };
    assert!(graph.nodes.iter().any(|n| n.kind == NodeKind::Audio));
    assert!(graph.nodes.iter().any(|n| n.kind == NodeKind::Document));
    assert!(
        graph
            .nodes
            .iter()
            .any(|n| n.entity == Some(person.entity.id))
    );
    assert!(
        graph
            .edges
            .iter()
            .any(|e| e.relation == memoweave_memory_graph::Relation::Subject)
    );
    assert!(
        !graph
            .edges
            .iter()
            .any(|e| e.relation == memoweave_memory_graph::Relation::Participant)
    );
    let Fixture { root, _dir, .. } = f;
    drop(producer);
    drop(q);
    drop(root);
    let kept = _dir.keep();
    let manifest = json!({"actual_default_root_profile":true,"profile":kept.join("profile"),"event":target,"person":person.entity.id,"claim":claim.revision,"audio_sha256":audio_sha,"document_sha256":doc_sha,"audio_text":text,"asr_result_replayed_from":"evals/modules/OPS/evidence-progress/default-speech/matrix.json","asr_result_sha256":format!("{:x}",Sha256::digest(std::fs::read(matrix_path).unwrap())),"authored_contact_relation":true,"speaker_identity_inferred":false,"simulated_action_times":true,"simulated_actions":34,"new_model_inference":false,"producer_admission":"explicit compiled provider fixture; all display reads use real Root policy/retention"});
    std::fs::create_dir_all(output.parent().unwrap()).unwrap();
    std::fs::write(output, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    println!("ROOT_GRAPH_UI_PROFILE_READY event={target}");
}

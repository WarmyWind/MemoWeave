use super::*;
use crate::source_fixture;
use memoweave_lifecycle::retention::{RetentionClass, RetentionRegistration};
use std::collections::BTreeSet;
#[test]
fn many_closed_temporary_runs_reclaim_the_project_review_owner() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let mut closed = BTreeSet::new();
    for _ in 0..180 {
        let run = root.temporary.open().unwrap();
        assert!(closed.insert(run));
        assert!(root.temporary.allows(run));
        let receipt = root.temporary.close(run).unwrap();
        assert!(receipt.complete, "cleanup pending: {:?}", receipt.pending_modules);
        assert!(!root.temporary.allows(run));
    }
    drop(root);
    let cold = DesktopRoot::open(dir.path(), None).unwrap();
    assert!(closed.into_iter().all(|run| !cold.temporary.allows(run)));
    let fresh = cold.temporary.open().unwrap();
    assert!(cold.temporary.close(fresh).unwrap().complete);
}
#[test]
fn actual_default_cleanup_reads_require_retention_and_cannot_escape_or_restore_deleted_data() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let seed = SourceStore::new(
        root.profile.storage().module_writer("ING").unwrap(),
        root.profile.storage().read_view(),
        Arc::new(root.profile.blobs().unwrap()),
        Arc::new(|_, _| true),
    );
    let kept = source_fixture::source(
        &seed,
        "Explicit retained cleanup witness",
        12,
        UseScope::LongTerm,
    );
    let missing =
        source_fixture::source(&seed, "No retention registration", 12, UseScope::LongTerm);
    let policy = root.profile.policy();
    policy
        .replace_grants(
            policy.cache_stamp().unwrap().epochs.policy,
            vec![Grant {
                id: GrantId::new(),
                permission: Permission::Memory,
                resources: BTreeSet::from([memory_resource()]),
                purposes: BTreeSet::from(["work_memory".into()]),
                use_scope: UseScope::LongTerm,
                external_providers: BTreeSet::new(),
                expires_at: None,
                revoked: false,
            }],
            "explicit-test-retention-registration",
        )
        .unwrap();
    root.profile
        .retention()
        .register(
            RetentionRegistration {
                key: text_retention_key(&kept.source),
                owner: "ING".into(),
                class: RetentionClass::WorkText,
                anchor_ms: chrono::Utc::now().timestamp_millis(),
                explicit_until_ms: None,
                sources: vec![kept.source.clone()],
                derived_keys: vec![],
            },
            policy.cache_stamp().unwrap().epochs,
        )
        .unwrap();
    policy
        .replace_grants(
            policy.cache_stamp().unwrap().epochs.policy,
            vec![],
            "explicit-test-memory-display-off",
        )
        .unwrap();
    let sources = &root.modules.sources;
    let profile = root.profile.identity().profile;
    assert!(sources.resolve(&kept, &UseScope::LongTerm).is_err());
    crate::cleanup_scope::run(profile, || {
        assert!(sources.resolve(&kept, &UseScope::LongTerm).is_ok());
        assert!(sources.resolve(&missing, &UseScope::LongTerm).is_err());
        assert!(
            sources
                .raw_bytes(&kept.source, &UseScope::LongTerm)
                .is_err()
        );
        let sources = sources.clone();
        let kept = kept.clone();
        assert!(
            std::thread::spawn(move || sources.resolve(&kept, &UseScope::LongTerm).is_err())
                .join()
                .unwrap()
        );
    });
    crate::cleanup_scope::run(uuid::Uuid::new_v4(), || {
        assert!(sources.resolve(&kept, &UseScope::LongTerm).is_err())
    });
    assert!(sources.resolve(&kept, &UseScope::LongTerm).is_err());
    assert!(root.delete_source(&kept.source).unwrap().local_complete);
    crate::cleanup_scope::run(profile, || {
        assert!(sources.resolve(&kept, &UseScope::LongTerm).is_err())
    });
    assert!(policy.snapshot().unwrap().grants.is_empty());
}

#[test]
fn quick_search_respects_memory_gate_and_returns_indexed_evidence_without_llm() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let denied = root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action: DesktopAction::QuickSearch {
            query: "灯塔预算".into(),
            limit: Some(10),
        },
    });
    assert!(denied.is_err());

    let expected_policy = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action: DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy,
        },
    })
    .unwrap();

    let empty = root
        .handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::QuickSearch {
                query: "灯塔预算".into(),
                limit: Some(10),
            },
        })
        .unwrap();
    assert!(matches!(empty, DesktopView::QuickSearchResults { results } if results.evidence.is_empty()));
    assert_eq!(DesktopRoot::work_stage_label(&memoweave_understanding::WorkStage::Delivered), "已有交付回执");
    assert_eq!(DesktopRoot::work_stage_label(&memoweave_understanding::WorkStage::Assigned), "任务交办");
}

#[test]
fn round2_bridge_json_ipc_actions_deserialize_and_succeed_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let expected_policy = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action: DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy,
        },
    })
    .unwrap();

    let dispatch_json = |payload: serde_json::Value| -> Result<DesktopView, UiError> {
        let req: IpcRequest = serde_json::from_value(payload)
            .expect("exact bridge.ts JSON payload MUST deserialize into IpcRequest");
        memoweave_desktop::dispatch(root.as_ref(), "main", "http://tauri.localhost", &req)
    };

    // 1. save_chat_session (exact bridge.ts SavedChatSession shape)
    let save_res = dispatch_json(serde_json::json!({
        "schema_version": 1,
        "request_id": RunId::new(),
        "action": {
            "kind": "save_chat_session",
            "session": {
                "id": "sess-r2-test-1",
                "title": "Antigravity 多轮对话测试",
                "backend": "agy",
                "model": "gemini-4-neon-high",
                "updated_at_ms": 1765612800000u64,
                "turns": [{
                    "id": "turn-1",
                    "question": "19 乘以 21 等于多少？",
                    "answer": "399",
                    "citations": [],
                    "state": "answered",
                    "created_at_ms": 1765612800000u64
                }]
            }
        }
    }))
    .unwrap();
    assert!(matches!(save_res, DesktopView::ChatSessions { ref sessions } if sessions.len() == 1 && sessions[0].id == "sess-r2-test-1"));

    // 2. list_chat_sessions
    let list_res = dispatch_json(serde_json::json!({
        "schema_version": 1,
        "request_id": RunId::new(),
        "action": { "kind": "list_chat_sessions" }
    }))
    .unwrap();
    assert!(matches!(list_res, DesktopView::ChatSessions { ref sessions } if sessions.len() == 1 && sessions[0].turns.len() == 1));

    // 3. delete_chat_session (exact bridge.ts `session_id` key!)
    let del_res = dispatch_json(serde_json::json!({
        "schema_version": 1,
        "request_id": RunId::new(),
        "action": {
            "kind": "delete_chat_session",
            "session_id": "sess-r2-test-1"
        }
    }))
    .unwrap();
    assert!(matches!(del_res, DesktopView::ChatSessions { ref sessions } if sessions.is_empty()));

    // 4. confirm_person_candidate (exact bridge.ts shape with identity/project_role, no expected_policy)
    let person_res = dispatch_json(serde_json::json!({
        "schema_version": 1,
        "request_id": RunId::new(),
        "action": {
            "kind": "confirm_person_candidate",
            "name": "陈明远",
            "identity": "系统架构师",
            "project_role": "架构负责人"
        }
    }))
    .unwrap();
    assert!(matches!(person_res, DesktopView::PersonConfirmed { ref name, .. } if name == "陈明远"));

    // 5. chat_send_with_history (exact bridge.ts ChatHistoryTurn { question, answer } shape!)
    let history_payload = serde_json::json!({
        "schema_version": 1,
        "request_id": RunId::new(),
        "action": {
            "kind": "chat_send_with_history",
            "text": "把刚才 19 乘以 21 的结果减去 99 等于多少？",
            "event_refs": [],
            "input_ids": [],
            "history": [{
                "question": "19 乘以 21 等于多少？",
                "answer": "399"
            }]
        }
    });
    let parsed: IpcRequest = serde_json::from_value(history_payload)
        .expect("chat_send_with_history JSON MUST deserialize cleanly");
    // Verify dispatch reaches DesktopRoot (fails only because no external agent is selected on fresh test profile, NEVER serde error!)
    let history_err = memoweave_desktop::dispatch(root.as_ref(), "main", "http://tauri.localhost", &parsed).unwrap_err();
    assert_eq!(history_err.code, "agent_not_selected");

    // 6. SQL injection / gibberish quick_search returns 0 results
    let sqli = dispatch_json(serde_json::json!({
        "schema_version": 1,
        "request_id": RunId::new(),
        "action": {
            "kind": "quick_search",
            "query": "' OR 1=1 -- \"DROP TABLE\" %^&*()_+<script>alert(1)</script>",
            "limit": 15
        }
    }))
    .unwrap();
    assert!(matches!(sqli, DesktopView::QuickSearchResults { ref results } if results.evidence.is_empty() && results.facts.is_empty()));

    // 7. LAN IP detection on Windows should return a real private IPv4 (never 198.18.* TUN!)
    #[cfg(windows)]
    {
        let detected = crate::desktop_phone_sync::detect_local_lan_address();
        assert!(
            detected.as_deref().is_some_and(|addr| !addr.starts_with("198.18.") && addr.ends_with(":37277")),
            "expected real private LAN IPv4:37277, got {detected:?}"
        );
    }

    // 8. Notification read state persists across cold restart
    let notice_id = RunId::new();
    root.notifications
        .lock()
        .unwrap()
        .update(
            notice_id,
            memoweave_notifications::Category::Memory,
            memoweave_notifications::Title::OrganizingMemory,
            memoweave_notifications::State::Completed,
            Some(memoweave_notifications::Action::OpenImports),
        )
        .unwrap();
    assert_eq!(root.notifications.lock().unwrap().snapshot().unread, 1);
    root.acknowledge_notification(notice_id, false).unwrap();
    assert_eq!(root.notifications.lock().unwrap().snapshot().unread, 0);
    drop(root);

    let reopened = DesktopRoot::open(dir.path(), None).unwrap();
    reopened
        .notifications
        .lock()
        .unwrap()
        .update(
            notice_id,
            memoweave_notifications::Category::Memory,
            memoweave_notifications::Title::OrganizingMemory,
            memoweave_notifications::State::Completed,
            Some(memoweave_notifications::Action::OpenImports),
        )
        .unwrap();
    assert_eq!(reopened.notifications.lock().unwrap().snapshot().unread, 0);
}

#[test]
fn round3_proactive_audio_memory_org_reports_people_and_gaps_end_to_end() {
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let dispatch_json = |r: &Arc<DesktopRoot>, payload: serde_json::Value| -> Result<DesktopView, UiError> {
        let req: IpcRequest = serde_json::from_value(payload).expect("valid Round 3 IPC JSON");
        memoweave_desktop::dispatch(r.as_ref(), "main", "http://tauri.localhost", &req)
    };

    // Enable long-term memory first
    let policy0 = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    dispatch_json(
        &root,
        serde_json::json!({
            "schema_version": 1,
            "request_id": RunId::new(),
            "action": {
                "kind": "set_memory_settings",
                "enabled": true,
                "expected_policy": policy0
            }
        }),
    )
    .unwrap();

    // 1. Proactive Audio default = off; enabling persists across cold restart; emergency stop disarms
    let initial_audio = dispatch_json(
        &root,
        serde_json::json!({
            "schema_version": 1,
            "request_id": RunId::new(),
            "action": { "kind": "get_audio_capture_status" }
        }),
    )
    .unwrap();
    assert!(matches!(
        initial_audio,
        DesktopView::AudioCaptureStatus {
            proactive_enabled: false,
            ref proactive_phase,
            ..
        } if proactive_phase == "off"
    ));

    let policy1 = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    let enabled_audio = dispatch_json(
        &root,
        serde_json::json!({
            "schema_version": 1,
            "request_id": RunId::new(),
            "action": {
                "kind": "set_proactive_audio",
                "enabled": true,
                "preferred_label": "麦克风 · ATR USB microphone",
                "expected_policy": policy1
            }
        }),
    )
    .unwrap();
    assert!(matches!(
        enabled_audio,
        DesktopView::AudioCaptureStatus {
            proactive_enabled: true,
            ref preferred_microphone,
            ..
        } if preferred_microphone.as_deref() == Some("麦克风 · ATR USB microphone")
    ));

    // Cold restart preserves proactive_enabled = true & preferred_microphone
    drop(root);
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let after_restart = dispatch_json(
        &root,
        serde_json::json!({
            "schema_version": 1,
            "request_id": RunId::new(),
            "action": { "kind": "get_audio_capture_status" }
        }),
    )
    .unwrap();
    assert!(matches!(
        after_restart,
        DesktopView::AudioCaptureStatus {
            proactive_enabled: true,
            ref preferred_microphone,
            ..
        } if preferred_microphone.as_deref() == Some("麦克风 · ATR USB microphone")
    ));

    // Explicit emergency stop disarms proactive audio persistently
    let _ = dispatch_json(
        &root,
        serde_json::json!({
            "schema_version": 1,
            "request_id": RunId::new(),
            "action": { "kind": "emergency_stop" }
        }),
    )
    .unwrap();
    let mut gc_ver = 0u64;
    for _ in 0..40 {
        let gc = dispatch_json(
            &root,
            serde_json::json!({
                "schema_version": 1,
                "request_id": RunId::new(),
                "action": { "kind": "get_global_control" }
            }),
        )
        .unwrap();
        if let DesktopView::GlobalControl { control } = gc {
            gc_ver = control.version;
            if control.local_confirmed && control.persistence == "saved" {
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = dispatch_json(
        &root,
        serde_json::json!({
            "schema_version": 1,
            "request_id": RunId::new(),
            "action": { "kind": "resume_global_work", "expected_version": gc_ver }
        }),
    )
    .unwrap();
    let after_stop = dispatch_json(
        &root,
        serde_json::json!({
            "schema_version": 1,
            "request_id": RunId::new(),
            "action": { "kind": "get_audio_capture_status" }
        }),
    )
    .unwrap();
    assert!(matches!(
        after_stop,
        DesktopView::AudioCaptureStatus {
            proactive_enabled: false,
            ..
        }
    ));

    // 2 & 3 & 4. Ingest two documents mentioning 林知微 + one live Screen OCR observation (>160 chars)
    let now_mark = now();
    let epochs = root.profile.policy().cache_stamp().unwrap().epochs;
    let seed_sources = SourceStore::new(
        root.profile.storage().module_writer("ING").unwrap(),
        root.profile.storage().read_view(),
        Arc::new(root.profile.blobs().unwrap()),
        Arc::new(|_, _| true),
    );
    let accept_doc = |name: &str, text: &str, kind: SourceKind, occurred: OccurrenceTime| -> SourceRecord {
        let source = SourceRef {
            device_id: root.profile.identity().device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let channel = if kind == SourceKind::Screen {
            Channel::Window
        } else {
            Channel::File
        };
        let resource = Resource {
            channel,
            id: format!("round3-test-{}", source.stream_id),
        };
        let snap = root.profile.policy().snapshot().unwrap();
        let mut grants = snap.grants;
        for permission in [Permission::Memory, Permission::Perception] {
            grants.push(Grant {
                id: GrantId::new(),
                permission,
                resources: std::collections::BTreeSet::from([resource.clone()]),
                purposes: std::collections::BTreeSet::from(["work_memory".into()]),
                use_scope: UseScope::LongTerm,
                external_providers: std::collections::BTreeSet::new(),
                expires_at: None,
                revoked: false,
            });
        }
        let new_epochs = root
            .profile
            .policy()
            .replace_grants(snap.epochs.policy, grants, "round3-test-grant")
            .unwrap();
        let pending = Availability::Unavailable {
            reason: UnavailableReason::Pending,
        };
        let rec = SourceRecord {
            schema_version: 1,
            source: source.clone(),
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            kind,
            resource,
            display_name: name.into(),
            mime_type: "text/plain".into(),
            content_sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
            content_bytes: text.len() as u64,
            time: TemporalContext {
                occurred,
                captured_at: now_mark.clone(),
                received_at: now_mark.clone(),
                recorded_at: now_mark.clone(),
                valid: None,
                monotonic: None,
            },
            provenance: None,
            purpose: ImportPurpose::Background,
            use_scope: UseScope::LongTerm,
            availability: SourceAvailability {
                raw: Availability::Available,
                transcript: pending.clone(),
                excerpt: pending.clone(),
                image: pending,
            },
            processing: ProcessingState::Received,
            lifecycle: SourceLifecycle::Active,
            epochs: new_epochs,
        };
        let publish_fn = |store: &SourceStore| -> Result<SourceRecord, UiError> {
            let saved = store.accept(rec.clone(), text.as_bytes()).unwrap();
            let view = RepresentationView {
                source: saved.source.clone(),
                revision: saved.revision.clone(),
                units: vec![ParsedUnit {
                    unit: DocumentUnit::Text,
                    text: text.into(),
                    audio_range: None,
                }],
                gaps: vec![],
                audio_layout: None,
                image_layout: None,
                extensions: vec![],
            };
            Ok(store
                .publish_representation(&saved.source, &saved.revision, view, false)
                .unwrap())
        };
        let anchor = rec.time.captured_at.utc.timestamp_millis();
        let mut retentions = vec![RetentionRegistration {
            key: text_retention_key(&rec.source),
            owner: "ING".into(),
            class: RetentionClass::WorkText,
            anchor_ms: anchor,
            explicit_until_ms: None,
            sources: vec![rec.source.clone()],
            derived_keys: vec![],
        }];
        if rec.kind == SourceKind::Screen {
            retentions.push(RetentionRegistration {
                key: binary_retention_key(&rec.source),
                owner: "ING".into(),
                class: RetentionClass::OrdinaryFrame,
                anchor_ms: anchor,
                explicit_until_ms: None,
                sources: vec![rec.source.clone()],
                derived_keys: vec![],
            });
        }
        root.profile
            .retention()
            .register_batch(retentions, rec.epochs.clone())
            .unwrap();
        if rec.kind == SourceKind::Screen {
            root.capture_admission
                .with_record(&rec, Arc::new(|| true), || publish_fn(&root.modules.sources))
                .unwrap()
        } else {
            publish_fn(&seed_sources).unwrap()
        }
    };

    let doc1_text = "项目名称：阿波罗三号智能巡检系统\n参会人员：陈明远（系统架构师）、林知微（产品负责人）\n核定总预算：380000 元\n";
    let doc2_text = "项目名称：阿波罗三号智能巡检系统\n参会人员：陈明远、林知微\n本周完成边缘网关稳定性验证。\n";
    let ocr_text = format!(
        "   OCR-CHECK-8842 架构师陈明远审核通过，边缘端双活热备网关离线缓存72小时。{}",
        "详细记录说明用于验证超过160字符时的精准引用对齐机制与报告事件核验完整性。".repeat(4)
    );
    let doc1 = accept_doc(
        "q3-apollo-kickoff-notes.md",
        doc1_text,
        SourceKind::ImportedDocument,
        OccurrenceTime::Unknown {
            reason: UnknownTimeReason::NotProvided,
        },
    );
    let doc2 = accept_doc(
        "fresh-sprint-review-r3.md",
        doc2_text,
        SourceKind::ImportedDocument,
        OccurrenceTime::Unknown {
            reason: UnknownTimeReason::NotProvided,
        },
    );
    let screen = accept_doc(
        "ocr-live-test-8842.txt - Notepad",
        &ocr_text,
        SourceKind::Screen,
        OccurrenceTime::Known {
            at: now_mark.clone(),
        },
    );
    let _ = epochs;

    // FUNC-R3-01: Verify process_local_structured produces matching configuration_revision and transitions job to Completed (1/1)
    let queue = memoweave_memory::import_jobs::ImportMemoryQueue::new(
        root.profile.storage().module_writer("MEM").unwrap(),
        root.profile.storage().read_view(),
        Arc::new(|_, _| true),
    );
    let cur_epochs = root.profile.policy().cache_stamp().unwrap().epochs;
    let batch_id = RunId::new();
    let item_id = RunId::new();
    let job = queue
        .enqueue(
            batch_id,
            item_id,
            doc1.source.clone(),
            doc1.revision.clone(),
            &cur_epochs,
        )
        .unwrap();
    let running = queue
        .transition(
            &job,
            memoweave_memory::import_jobs::MemoryJobUpdate {
                state: memoweave_memory::import_jobs::MemoryJobState::Running,
                binding: Some(memoweave_memory::import_jobs::ImportModelBinding {
                    configuration_revision: 2,
                    identity: "local-structured-extractor-v1".into(),
                }),
                result: None,
                failure: None,
            },
            &cur_epochs,
        )
        .unwrap();
    let org_services = crate::imported_memory::OrganizationServices {
        profile: root.profile.clone(),
        llm: root.llm.clone(),
        sources: root.modules.sources.clone(),
        memory: root.modules.memory.clone(),
        works: root.works.clone(),
        episodes: Some(root.modules.episodes.clone()),
        outcomes: Some(root.modules.outcomes.clone()),
        observation_admission: Some(root.observation_admission.clone()),
        proofs: Some(root.proof.clone()),
    };
    let receipt = org_services
        .process_local_structured(&running, &queue, Arc::new(|| true))
        .unwrap();
    assert_eq!(receipt.model_revision, 2);
    assert!(receipt.complete);
    let completed = queue
        .transition(
            &running,
            memoweave_memory::import_jobs::MemoryJobUpdate {
                state: memoweave_memory::import_jobs::MemoryJobState::Completed,
                binding: None,
                failure: None,
                result: Some(memoweave_memory::import_jobs::MemoryJobResult {
                    model: receipt.model,
                    provider: receipt.provider,
                    configuration_revision: receipt.model_revision,
                    input_chunks: receipt.input_chunks,
                    processed_chunks: receipt.processed_chunks,
                    reused_chunks: receipt.reused_chunks,
                    facts: receipt.facts,
                    entity_mentions: receipt.entity_mentions,
                    conflicts: receipt.conflicts,
                    already_present: receipt.already_present,
                    model_admissions: receipt.model_admissions,
                    complete: receipt.complete,
                    elapsed_ms: receipt.elapsed_ms,
                }),
            },
            &cur_epochs,
        )
        .unwrap();
    assert_eq!(
        completed.state,
        memoweave_memory::import_jobs::MemoryJobState::Completed
    );

    // Also run doc2 through process_local_structured & ingest screen observation into episodes
    let job2 = queue
        .enqueue(
            batch_id,
            RunId::new(),
            doc2.source.clone(),
            doc2.revision.clone(),
            &cur_epochs,
        )
        .unwrap();
    let running2 = queue
        .transition(
            &job2,
            memoweave_memory::import_jobs::MemoryJobUpdate {
                state: memoweave_memory::import_jobs::MemoryJobState::Running,
                binding: Some(memoweave_memory::import_jobs::ImportModelBinding {
                    configuration_revision: 1,
                    identity: "local-structured-extractor-v1".into(),
                }),
                result: None,
                failure: None,
            },
            &cur_epochs,
        )
        .unwrap();
    let _ = org_services
        .process_local_structured(&running2, &queue, Arc::new(|| true))
        .unwrap();
    let _ = root
        .observation_admission
        .ingest_observation(
            &root.modules.episodes,
            memoweave_understanding::episodes::ObservationInput {
                operation_id: JobId::new(),
                producer_item: "round3-screen-ocr".into(),
                evidence: EvidenceRef {
                    source: screen.source.clone(),
                    source_revision: screen.revision.clone(),
                    locator: EvidenceLocator::Text {
                        unit: DocumentUnit::Text,
                        start_char: 0,
                        end_char: ocr_text.chars().count() as u32,
                    },
                },
                origin: memoweave_understanding::ObservationOrigin::VisibleState,
                lane: "native-observation:0".into(),
                topic: None,
                possible_thread_ids: vec![],
                use_scope: UseScope::LongTerm,
                processing_epochs: cur_epochs.clone(),
            },
            Arc::new(|| true),
        )
        .unwrap();

    // FUNC-R3-03: Searching 林知微 returns ONE deduplicated candidate with preserved identity 产品负责人 and both docs linked
    let people_view = dispatch_json(
        &root,
        serde_json::json!({
            "schema_version": 1,
            "request_id": RunId::new(),
            "action": {
                "kind": "list_people",
                "event": null,
                "after": null,
                "query": "林知微"
            }
        }),
    )
    .unwrap();
    let DesktopView::PersonDirectory { items, .. } = people_view else {
        panic!("expected PersonDirectory");
    };
    assert_eq!(items.len(), 1, "expected 1 deduplicated 林知微, got {items:?}");
    assert_eq!(items[0].identity.as_deref(), Some("产品负责人"));
    assert!(
        items[0].links.iter().any(|l| l.label.contains("q3-apollo-kickoff-notes.md"))
            && items[0].links.iter().any(|l| l.label.contains("fresh-sprint-review-r3.md")),
        "expected both docs linked to unified 林知微, got {:?}",
        items[0].links
    );

    // FUNC-R3-02: Scoped Work Report has > 0 readable records and ZERO raw English enum leaks across UI, .md, and .docx
    let today = now_mark
        .utc
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .format("%Y-%m-%d")
        .to_string();
    let rpt_policy = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    let report_view = dispatch_json(
        &root,
        serde_json::json!({
            "schema_version": 1,
            "request_id": RunId::new(),
            "action": {
                "kind": "create_scoped_work_report",
                "start": today,
                "end": today,
                "project": null,
                "expected_policy": rpt_policy
            }
        }),
    )
    .unwrap();
    let DesktopView::WorkReport { report } = report_view else {
        panic!("expected WorkReport");
    };
    let rendered_ui_text = serde_json::to_string(&report.blocks).unwrap();
    assert!(
        !rendered_ui_text.contains("本期间可读事实记录：0条记录"),
        "report should count real records (>0), got: {rendered_ui_text}"
    );
    assert!(
        rendered_ui_text.contains("OCR-CHECK-8842") && rendered_ui_text.contains("q3-apollo-kickoff-notes.md"),
        "report should include live OCR and imported docs, got: {rendered_ui_text}"
    );
    for forbidden in [
        "captured_event_currently_unavailable",
        "unknown_original_occurrence",
        "period_capture_unverified",
        "occurrence_interval_overlaps_period",
        "不可变事件ID",
        "报告期间",
    ] {
        assert!(
            !rendered_ui_text.contains(forbidden),
            "report UI leaked forbidden token {forbidden}: {rendered_ui_text}"
        );
    }
    // Export to Markdown & DOCX bytes and verify >0 records and zero raw tokens
    let rpt_id = report.body.entity_id;
    let loaded = root
        .modules
        .reports
        .load(
            rpt_id,
            &UseScope::LongTerm,
            &root.profile.policy().cache_stamp().unwrap().epochs,
        )
        .unwrap();
    let md_bytes = memoweave_reporting::render_version(
        loaded.current(),
        memoweave_reporting::ReportOutputFormat::Markdown,
    )
    .unwrap()
    .bytes;
    let md = String::from_utf8(md_bytes).unwrap();
    let docx_bytes = memoweave_reporting::render_version(
        loaded.current(),
        memoweave_reporting::ReportOutputFormat::Docx,
    )
    .unwrap()
    .bytes;
    let docx_text = memoweave_reporting::readback_docx(&docx_bytes)
        .unwrap()
        .paragraphs
        .into_iter()
        .map(|p| p.text)
        .collect::<Vec<_>>()
        .join("\n");
    for (label, text) in [("md", &md), ("docx", &docx_text)] {
        assert!(
            text.contains("本期间可读事实记录：3条记录"),
            "{label} expected 3 deduplicated records (2 docs + 1 OCR), got: {text}"
        );
        assert!(
            text.contains("OCR-CHECK-8842") || text.contains("OCR\\-CHECK\\-8842"),
            "{label} missing live OCR: {text}"
        );
        for forbidden in [
            "captured_event_currently_unavailable",
            "captured\\_event\\_currently\\_unavailable",
            "unknown_original_occurrence",
            "period_capture_unverified",
            "不可变事件ID",
        ] {
            assert!(
                !text.contains(forbidden),
                "{label} leaked forbidden token {forbidden}: {text}"
            );
        }
    }

    // Cold restart verifies persisted SavedProofRegistry reported proofs stay readable!
    drop(org_services);
    drop(queue);
    drop(seed_sources);
    drop(root);
    let reopened = DesktopRoot::open(dir.path(), None).unwrap();
    let reread = dispatch_json(
        &reopened,
        serde_json::json!({
            "schema_version": 1,
            "request_id": RunId::new(),
            "action": { "kind": "read_work_report", "report": rpt_id }
        }),
    )
    .unwrap();
    assert!(matches!(reread, DesktopView::WorkReport { .. }));

    // FUNC-R3-06: QuickSearch exposes semantic_available cleanly
    let qs = dispatch_json(
        &reopened,
        serde_json::json!({
            "schema_version": 1,
            "request_id": RunId::new(),
            "action": { "kind": "quick_search", "query": "阿波罗", "limit": 10 }
        }),
    )
    .unwrap();
    let qs_json = serde_json::to_value(&qs).unwrap();
    assert!(qs_json["results"].get("semantic_available").is_some());
}

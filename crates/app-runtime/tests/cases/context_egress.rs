//! Real repositories and opaque RET handles. Byte metering below is explicitly
//! a conservative contract fixture; the ignored live case uses the real meter.
use super::*;
use memoweave_app_runtime::chat::*;
use memoweave_app_runtime::codex_dispatch::*;
use memoweave_desktop::{ChatMessage, DesktopView};
use memoweave_lifecycle::{LifecycleError, temporary_scope::*};
use memoweave_model_gateway::*;
use memoweave_model_gateway::{budget::*, egress::*};
use memoweave_policy::*;
use memoweave_retrieval::{cache::ContextHandle, context_builder::*, fulltext::*, hybrid::*, *};
use memoweave_understanding::context::*;
use std::sync::Mutex;

struct CleanupPort {
    owner: &'static str,
    action: Box<dyn Fn(RunId) -> bool + Send + Sync>,
}
impl TemporaryParticipant for CleanupPort {
    fn module_id(&self) -> &'static str {
        self.owner
    }
    fn end_run(&self, run: RunId) -> Result<bool, LifecycleError> {
        Ok((self.action)(run))
    }
}
fn temporary(s: &Setup, h: &ContextHarness) -> Arc<TemporaryScopeRegistry> {
    let sources = s.sources.clone();
    let builder = h.builder.clone();
    Arc::new(
        TemporaryScopeRegistry::new(
            s.db.module_writer("LIF").unwrap(),
            s.db.read_view(),
            BootId::new(),
            epochs(),
            Arc::new(|| now().utc.timestamp_millis()),
            vec![
                Arc::new(CleanupPort {
                    owner: "ING",
                    action: Box::new(move |run| sources.end_run(run).is_ok()),
                }),
                Arc::new(CleanupPort {
                    owner: "RET",
                    action: Box::new(move |run| builder.end_run(run).is_ok()),
                }),
            ],
        )
        .unwrap(),
    )
}
fn chat_config(
    h: &ContextHarness,
    registry: Arc<TemporaryScopeRegistry>,
    counter: Arc<dyn TextTokenCounter>,
) -> ChatConfig {
    let state = h.state.clone();
    let active = h.active.clone();
    let project = h.rule.command.scope.project();
    let open = registry.clone();
    let close = registry.clone();
    let deny = registry.clone();
    ChatConfig {
        authority: Arc::new(move || ChatAuthority {
            context: state.lock().unwrap().clone(),
            allowed: active.load(Ordering::SeqCst),
            retrieval_scope: Some(UseScope::LongTerm),
            project,
            foreground: None,
        }),
        begin_run: Arc::new(move |_| {
            open.open(vec!["ING".into(), "RET".into()], &|| true)
                .map_err(|_| memoweave_desktop::error("run_failed", "临时范围无法建立。"))
        }),
        end_run: Arc::new(move |run| {
            if close.close(run).is_ok_and(|r| r.complete) {
                Ok(())
            } else {
                Err(memoweave_desktop::error("cleanup_pending", "清理待完成。"))
            }
        }),
        invalidate_run: Arc::new(move |run| {
            deny.invalidate(run)
                .map_err(|_| memoweave_desktop::error("cleanup_pending", "清理待完成。"))
        }),
        run_live: Arc::new(move |run| registry.allows(run)),
        admit_source: Arc::new(|_| Ok(())),
        resolve_inputs: Arc::new(|_, ids, _| {
            if ids.is_empty() {
                Ok(vec![])
            } else {
                Err(memoweave_desktop::error(
                    "inputs_unavailable",
                    "附件未配置。",
                ))
            }
        }),
        work_registry: None,
        device: DeviceId::new(),
        question_resource: Resource {
            channel: Channel::TextInput,
            id: "root-context-question".into(),
        },
        counter,
        semantic_provider: Arc::new(|_, _, _| Ok(None)),
        default_workspace: std::env::temp_dir(),
        workspace_state: Arc::new(Mutex::new((
            memoweave_desktop::CodexExecutionMode::ReadOnly,
            None,
        ))),
        on_stream: None,
    }
}
fn wait_message(chat: &RootChatService, id: RunId) -> ChatMessage {
    let started = std::time::Instant::now();
    loop {
        let DesktopView::ChatMessage { message } = chat.read(id).unwrap() else {
            panic!("wrong chat view")
        };
        if !matches!(message.state.as_str(), "retrieving" | "answering") {
            return message;
        }
        assert!(started.elapsed().as_secs() < 180, "question did not finish");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

pub(crate) struct PublicChatFixture {
    pub chat: Arc<RootChatService>,
    pub registry: Arc<TemporaryScopeRegistry>,
    pub ledger: Arc<BudgetLedger>,
    pub active: Arc<AtomicBool>,
}
/// Explicit evaluation composition; fixture semantic truth/permissions/time,
/// real local vocabulary, SQLCipher, LIF scopes, gateway and installed Codex.
pub(crate) fn public_chat_fixture(s: &Setup, folder: &std::path::Path) -> PublicChatFixture {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("artifacts/execution/backend-probe.json")).unwrap(),
    )
    .unwrap();
    let probe: BackendProbe =
        serde_json::from_value(report["cases"][0]["result"]["probe"].clone()).unwrap();
    probe.validate().unwrap();
    let transport = CodexTransport::new(
        CodexBridge::new(CodexBridgeConfig {
            python: root.join(".venv/Scripts/python.exe"),
            bridge: root.join("workers/execution/bridge.py"),
            backend: probe.backend.unwrap(),
            configuration_sha256: report["cases"][0]["result"]["evidence"]["configuration_sha256"]
                .as_str()
                .unwrap()
                .into(),
            timeout: std::time::Duration::from_secs(180),
        })
        .unwrap(),
    );
    let cfg = std::fs::read_to_string(root.join(".venv/pyvenv.cfg")).unwrap();
    let python =
        std::path::PathBuf::from(cfg.lines().find_map(|l| l.strip_prefix("home = ")).unwrap())
            .join("python.exe");
    let counter = Arc::new(
        LocalTokenCounter::new(
            Arc::new(LocalProvider::open(token_meter_config(&root, python)).unwrap()),
            Arc::new(AtomicBool::new(false)),
            Arc::new(|_| true),
        )
        .unwrap(),
    );
    let h = context(s, &ByteBoundCounter);
    let second_project = EntityId::new();
    s.registrar
        .services
        .memory
        .create_entity(
            memoweave_memory::Entity {
                id: second_project,
                kind: memoweave_memory::EntityKind::Project,
                name: "公开规则的仿真灯塔项目乙".into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            epochs(),
        )
        .unwrap();
    let mut second_rule = h.rule.command.clone();
    second_rule.operation = RunId::new();
    second_rule.scope = memoweave_memory::MeaningScope::Scoped {
        project: Some(second_project),
        organization: None,
        person: None,
        audience: None,
    };
    second_rule.value = memoweave_memory::RuleValue::Term {
        expression: "收口".into(),
        meaning: "打包送审资料，不表示已验收".into(),
    };
    let proof = input(
        s,
        &second_rule.confirmation().unwrap(),
        UseScope::LongTerm,
        "root-context-term-proof",
    );
    s.registrar
        .services
        .memory
        .write_rule(second_rule, proof)
        .unwrap();
    let call = transport
        .context_call(
            h.run,
            JobId::new(),
            ContextPurpose::ReadOnlyQuestion,
            h.builder.clone(),
            h.handle.clone(),
            s.sources.clone(),
        )
        .unwrap();
    let (_, ledger, gateway) =
        gateway_for_scope(s, folder, &transport, &call, None, UseScope::LongTerm);
    drop(call);
    let registry = temporary(s, &h);
    let chat = RootChatService::new(
        s.sources.clone(),
        h.builder.clone(),
        transport,
        Arc::new(gateway),
        chat_config(&h, registry.clone(), counter),
    )
    .unwrap();
    PublicChatFixture {
        chat,
        registry,
        ledger,
        active: h.active,
    }
}

#[test]
#[ignore = "Actual installed Codex question via asynchronous desktop service and real temporary lifecycle"]
fn actual_codex_async_question_is_read_only_and_source_scope_revocation_clears_answer() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), false);
    let fixture = public_chat_fixture(&s, dir.path());
    let before = business_counts(&s);
    let id = RunId::new();
    let start = std::time::Instant::now();
    fixture
        .chat
        .send(id, "灯塔项目里收口是什么意思？请解释，不执行工作。", &[])
        .unwrap();
    let admission_ms = start.elapsed().as_secs_f64() * 1000.;
    assert!(admission_ms < 500.);
    let message = wait_message(&fixture.chat, id);
    assert_eq!(
        message.state, "answered",
        "actual service result: {}",
        message.detail
    );
    let answer = serde_json::to_string(&message.answer).unwrap();
    assert!(answer.contains("差异") && answer.contains("提交"));
    assert!(
        message
            .citations
            .iter()
            .any(|c| c.id.starts_with('S') && c.text.contains("收口"))
    );
    assert_eq!(before, business_counts(&s));
    let rows =
        s.db.read_view()
            .query(|c| {
                c.query_map("SELECT body_json FROM lif_temporary_runs", [], |r| {
                    r.get::<_, String>(0)
                })
            })
            .unwrap();
    let run: TemporaryRun = serde_json::from_str(&rows[0]).unwrap();
    assert!(fixture.registry.allows(run.run));
    fixture.active.store(false, Ordering::SeqCst);
    assert!(fixture.chat.read(id).is_err());
    assert!(!fixture.registry.allows(run.run));
    assert!(fixture.registry.close(run.run).unwrap().complete);
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let record = serde_json::json!({"actual_codex":true,"actual_local_vocabulary":true,"actual_async_root_chat":true,"actual_lif_ing_ret_cleanup":true,
        "admission_ms":admission_ms,"elapsed_ms":start.elapsed().as_millis(),"answer":message.answer,"citations":message.citations,
        "business_rows_unchanged":true,"source_scope_revoke_clears_answer":true,"spent_tokens":fixture.ledger.balance("public-context-eval").unwrap().spent,
        "limits":"Public fictional project term and explicit fixture authority/clock; real services, not production Root readiness or answer-quality corpus completion"});
    std::fs::write(
        root.join("artifacts/execution/async-chat-question.json"),
        serde_json::to_vec_pretty(&record).unwrap(),
    )
    .unwrap();
    println!(
        "CHAT_ACTUAL_CODEX async_service=true admission_ms={admission_ms:.3} no_event_refs=true read_only_business_rows_unchanged=true actual_lif_ing_ret_cleanup=true revoke_clears_answer=true"
    );
}

struct ByteBoundCounter;
impl TextTokenCounter for ByteBoundCounter {
    fn count(&self, text: &str, _: ModelJobPermit) -> Result<TokenCount, InferenceError> {
        Ok(TokenCount {
            tokens: text.len() as u32,
            utf8_bytes: text.len() as u32,
            tokenizer_identity: "contract-conservative-utf8-byte-bound-not-vocabulary-meter".into(),
            text_sha256: format!("{:x}", Sha256::digest(text)),
        })
    }
}
fn epochs() -> Epochs {
    Epochs {
        policy: 1,
        deletion: 1,
    }
}
fn input(s: &Setup, text: &str, scope: UseScope, resource_id: &str) -> EvidenceRef {
    let parent_scope = s
        .sources
        .lifecycle_identity(&s.parent.source)
        .unwrap()
        .use_scope;
    let mut record = s.sources.current(&s.parent.source, &parent_scope).unwrap();
    record.source = SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 1,
    };
    record.revision = RevisionRef {
        entity_id: EntityId::new(),
        revision_id: RevisionId::new(),
        number: 1,
    };
    record.resource = Resource {
        channel: Channel::TextInput,
        id: resource_id.into(),
    };
    record.display_name = if resource_id.contains("term") {
        "用户确认术语定义"
    } else {
        "显式公开问题"
    }
    .into();
    record.content_bytes = text.len() as u64;
    record.content_sha256 = format!("{:x}", Sha256::digest(text));
    record.use_scope = scope.clone();
    record.purpose = if matches!(scope, UseScope::RunOnly { .. }) {
        ImportPurpose::ThisRun
    } else {
        ImportPurpose::Background
    };
    let record = s.sources.accept(record, text.as_bytes()).unwrap();
    let record = s
        .sources
        .publish_representation(
            &record.source,
            &record.revision,
            RepresentationView {
                source: record.source.clone(),
                revision: record.revision.clone(),
                units: vec![ParsedUnit {
                    unit: DocumentUnit::UserStatement,
                    text: text.into(),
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
    EvidenceRef {
        source: record.source,
        source_revision: record.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::UserStatement,
            start_char: 0,
            end_char: text.chars().count() as u32,
        },
    }
}
struct ContextHarness {
    builder: Arc<ContextBuilder>,
    handle: ContextHandle,
    run: RunId,
    rule: memoweave_memory::ScopedRuleView,
    rule_proof: EvidenceRef,
    active: Arc<AtomicBool>,
    state: Arc<Mutex<ContextState>>,
}
fn context(s: &Setup, counter: &dyn TextTokenCounter) -> ContextHarness {
    context_for_question(s, counter, "灯塔项目里收口是什么意思？请解释，不执行工作。")
}
fn context_for_question(s: &Setup, counter: &dyn TextTokenCounter, text: &str) -> ContextHarness {
    context_with_dependencies(s, counter, text, &[])
}
fn context_with_dependencies(
    s: &Setup,
    counter: &dyn TextTokenCounter,
    text: &str,
    dependencies: &[EvidenceRef],
) -> ContextHarness {
    use memoweave_ingestion::{canonical_links::CanonicalLinks, duplicates::DuplicateDetector};
    use memoweave_memory::*;
    let project = EntityId::new();
    s.registrar
        .services
        .memory
        .create_entity(
            Entity {
                id: project,
                kind: EntityKind::Project,
                name: "公开规则的仿真灯塔项目".into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            epochs(),
        )
        .unwrap();
    let command = RuleWrite {
        operation: RunId::new(),
        expected_revision: None,
        update: RuleUpdate::Set,
        scope: MeaningScope::Scoped {
            project: Some(project),
            organization: None,
            person: None,
            audience: None,
        },
        value: RuleValue::Term {
            expression: "收口".into(),
            meaning: "核对所有差异，不表示已提交".into(),
        },
        intent: LearningIntent::RememberDefinition,
        enabled: true,
        valid: BusinessValidity::Known {
            from: now(),
            until: None,
        },
        known_at: now(),
        use_scope: UseScope::LongTerm,
        epochs: epochs(),
    };
    let rule_proof = input(
        s,
        &command.confirmation().unwrap(),
        UseScope::LongTerm,
        "root-context-term-proof",
    );
    let rule = s
        .registrar
        .services
        .memory
        .write_rule(command, rule_proof.clone())
        .unwrap();
    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    let mut question = input(s, text, scope.clone(), "root-context-question");
    if !dependencies.is_empty() {
        let mut view = s.sources.view(&question.source, &scope).unwrap();
        view.extensions.push(RepresentationExtension {
            namespace: "OPS.scoped_upstream_contract".into(),
            schema_version: 1,
            artifact: TextArtifact::Excerpt,
            payload: serde_json::json!({"kind":"upstream_dependency_control"}),
            dependencies: dependencies.to_vec(),
        });
        let changed = s
            .sources
            .publish_representation(&question.source, &question.source_revision, view, false)
            .unwrap();
        question.source_revision = changed.revision;
    }
    let canonical = Arc::new(CanonicalLinks::new(
        s.db.module_writer("ING").unwrap(),
        s.db.read_view(),
        s.sources.clone(),
        DuplicateDetector::new(s.sources.clone(), Arc::new(|_| true)),
        Arc::new(|_| true),
    ));
    let tasks = Arc::new(memoweave_tasks::TaskRepository::new(
        s.db.module_writer("TSK").unwrap(),
        s.db.read_view(),
        s.sources.clone(),
        s.registrar.services.memory.clone(),
        canonical,
        Arc::new(|_| true),
    ));
    let lexical = Arc::new(FulltextIndex::new(
        s.db.module_writer("RET").unwrap(),
        s.db.read_view(),
        s.sources.clone(),
        s.registrar.services.memory.clone(),
        Arc::new(|_| true),
        Arc::new(|_| true),
    ));
    let active = Arc::new(AtomicBool::new(true));
    let gate = active.clone();
    let hybrid = Arc::new(HybridSearch::new(
        s.sources.clone(),
        s.registrar.services.memory.clone(),
        tasks,
        s.registrar.services.outcomes.clone(),
        lexical,
        None,
        Arc::new(move |_| gate.load(Ordering::SeqCst)),
    ));
    let state = Arc::new(Mutex::new(ContextState {
        epochs: epochs(),
        foreground_generation: 1,
        memory_seq: s.db.memory_seq().unwrap(),
        now: now(),
    }));
    let boot = BootId::new();
    let tracker = Arc::new(ContextTracker::new(
        s.sources.clone(),
        s.registrar.services.memory.clone(),
        Arc::new(move || ContextInstant {
            boot,
            monotonic_ms: 1,
            wall: now(),
        }),
        Arc::new(|_| true),
        Arc::new(|_| true),
    ));
    let stamp = state.clone();
    let read = s.db.read_view();
    let gate = active.clone();
    let builder = Arc::new(ContextBuilder::new(
        s.sources.clone(),
        s.registrar.services.memory.clone(),
        hybrid,
        tracker,
        Arc::new(move || {
            let mut current = stamp.lock().unwrap().clone();
            current.memory_seq = read
                .query(|c| {
                    c.query_row(
                        "SELECT memory_seq FROM sto_commit_state WHERE singleton=1",
                        [],
                        |r| r.get::<_, i64>(0),
                    )
                })
                .unwrap() as u64;
            current
        }),
        Arc::new(move |_| gate.load(Ordering::SeqCst)),
    ));
    let outcome = builder
        .build(
            BuildRequest {
                selected_inputs: vec![],
                query: HybridQuery {
                    operation_use_scope: None,
                    input_use_scope: None,
                    lexical: FulltextQuery {
                        query: QuerySpec {
                            schema_version: 1,
                            query_id: RunId::new(),
                            revision: 1,
                            text: text.into(),
                            event_refs: vec![],
                            project_hint: Some(project),
                            period: None,
                            known_at: None,
                            use_scope: UseScope::LongTerm,
                        },
                        processing_epochs: epochs(),
                        limit: 20,
                    },
                    valid_at: now(),
                    known_at: now(),
                    task_ids: vec![],
                    object_ids: vec![],
                    work_events: vec![],
                    relation_hops: 1,
                    query_source: None,
                    ephemeral_query: false,
                },
                question: question.clone(),
                question_scope: scope.clone(),
                operation_scope: scope,
                current_context: None,
                rule_context: RuleContext::default(),
                token_budget: 12000,
            },
            counter,
            None,
        )
        .unwrap();
    let BuildOutcome::Ready(handle) = outcome else {
        panic!("actual context did not become ready")
    };
    ContextHarness {
        builder,
        handle,
        run,
        rule,
        rule_proof,
        active,
        state,
    }
}
fn fixture_transport() -> Arc<CodexTransport> {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    CodexTransport::new(
        CodexBridge::new(CodexBridgeConfig {
            python: root.join(".venv/Scripts/python.exe"),
            bridge: root.join("workers/execution/bridge.py"),
            backend: descriptor(),
            configuration_sha256: "a".repeat(64),
            timeout: std::time::Duration::from_secs(30),
        })
        .unwrap(),
    )
}

fn gateway(
    s: &Setup,
    path: &std::path::Path,
    transport: &Arc<CodexTransport>,
    call: &ContextModelCall,
    excluded_cloud_resource: Option<&Resource>,
) -> (Arc<PolicyService>, Arc<BudgetLedger>, EgressGateway) {
    gateway_for_scope(
        s,
        path,
        transport,
        call,
        excluded_cloud_resource,
        call.request().scope.clone(),
    )
}
fn gateway_for_scope(
    s: &Setup,
    path: &std::path::Path,
    transport: &Arc<CodexTransport>,
    call: &ContextModelCall,
    excluded_cloud_resource: Option<&Resource>,
    grant_scope: UseScope,
) -> (Arc<PolicyService>, Arc<BudgetLedger>, EgressGateway) {
    use std::collections::BTreeSet;
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([103; 16]), [105; 32]);
    let policy = Arc::new(
        PolicyService::open(
            s.db.module_writer("POL").unwrap(),
            s.db.read_view(),
            key.protected_document(path.join("context-policy.aead"), "POL-intents")
                .unwrap(),
        )
        .unwrap(),
    );
    let agent = Resource {
        channel: Channel::Agent,
        id: "installed-codex-readonly-question".into(),
    };
    let mut resources = call
        .request()
        .sources
        .iter()
        .map(|f| f.resource.clone())
        .collect::<BTreeSet<_>>();
    resources.insert(agent.clone());
    if let Some(resource) = excluded_cloud_resource {
        resources.insert(resource.clone());
    }
    let grants = [Permission::Memory, Permission::Execution, Permission::Cloud]
        .into_iter()
        .map(|permission| {
            let mut allowed = resources.clone();
            if permission == Permission::Cloud
                && let Some(resource) = excluded_cloud_resource
            {
                allowed.remove(resource);
            }
            Grant {
                id: GrantId::new(),
                permission,
                resources: allowed,
                purposes: BTreeSet::from([call.request().purpose.clone()]),
                use_scope: grant_scope.clone(),
                external_providers: BTreeSet::from(["openai".into()]),
                expires_at: None,
                revoked: false,
            }
        })
        .collect();
    let epoch = policy.cache_stamp().unwrap().epochs.policy;
    policy
        .replace_grants(
            epoch,
            grants,
            "explicit-public-fictional-readonly-context-evaluation",
        )
        .unwrap();
    let ledger = Arc::new(BudgetLedger::new(
        s.db.module_writer("MDL").unwrap(),
        s.db.read_view(),
    ));
    ledger
        .configure(
            "public-context-eval",
            BudgetUnit::Tokens,
            100000,
            policy.cache_stamp().unwrap().epochs,
        )
        .unwrap();
    let gateway = EgressGateway::new(
        policy.clone(),
        ledger.clone(),
        transport.verifier(s.sources.clone()),
        EgressConfig {
            enabled: true,
            provider_id: "openai".into(),
            agent_resource: agent,
            account_id: "public-context-eval".into(),
            price: Price {
                version: "token-admission-no-monetary-price-claim-v1".into(),
                unit: BudgetUnit::Tokens,
                input_micro_per_million: None,
                output_micro_per_million: None,
            },
            protocol_token_reserve: 8192,
            instruction_templates: BTreeMap::from([(
                call.request().purpose.clone(),
                call.request().instructions.clone(),
            )]),
        },
        transport.clone(),
    )
    .unwrap();
    (policy, ledger, gateway)
}

#[test]
fn full_context_requires_cloud_permission_for_every_dependency_and_live_epoch() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), false);
    let h = context(&s, &ByteBoundCounter);
    let transport = fixture_transport();
    let call = transport
        .context_call(
            h.run,
            JobId::new(),
            ContextPurpose::ReadOnlyQuestion,
            h.builder.clone(),
            h.handle.clone(),
            s.sources.clone(),
        )
        .unwrap();
    let rule_resource = s
        .sources
        .current(&h.rule_proof.source, &UseScope::LongTerm)
        .unwrap()
        .resource;
    let (policy, ledger, gateway) =
        gateway(&s, dir.path(), &transport, &call, Some(&rule_resource));
    assert!(matches!(
        gateway.prepare(call.request().clone()),
        Err(EgressError::Revoked)
    ));
    assert_eq!(ledger.balance("public-context-eval").unwrap().spent, 0);
    // Omitting the dependency cannot hide its denied cloud permission: the
    // complete frame-set digest is rechecked by the actual transport.
    let mut incomplete = call.request().clone();
    incomplete.sources.retain(|f| f.resource != rule_resource);
    let prepared = gateway.prepare(incomplete).unwrap();
    assert!(matches!(
        gateway.send(prepared, &AtomicBool::new(false)),
        Err(EgressError::Revoked)
    ));
    let balance = ledger.balance("public-context-eval").unwrap();
    assert_eq!((balance.spent, balance.reserved), (0, 0));
    assert_eq!(
        transport.driver_invocations(),
        0,
        "omitted dependency reached the local driver"
    );
    let at = policy.cache_stamp().unwrap().epochs.policy;
    policy
        .replace_grants(at, vec![], "evaluation-revoke")
        .unwrap();
    assert!(matches!(
        gateway.prepare(call.request().clone()),
        Err(EgressError::Revoked)
    ));
    h.state.lock().unwrap().epochs.policy += 1;
    assert!(h.builder.check(&h.handle).is_err());
    println!(
        "CONTEXT_GATEWAY denied_dependency=true omitted_dependency_not_sent=true no_spend=true epoch_invalidates=true"
    );
}

#[test]
fn derived_question_cannot_hide_an_upstream_source_without_cloud_permission() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), false);
    let upstream = input(
        &s,
        "公开编写的上游控制材料：预算825100.80元尚未核对，允许本地读取但未授权外发。",
        UseScope::LongTerm,
        "root-upstream-no-cloud",
    );
    let resource = s
        .sources
        .current(&upstream.source, &UseScope::LongTerm)
        .unwrap()
        .resource;
    let h = context_with_dependencies(
        &s,
        &ByteBoundCounter,
        "灯塔项目预算825100.80元尚未核对；请解释收口核对步骤。",
        std::slice::from_ref(&upstream),
    );
    let transport = fixture_transport();
    let call = transport
        .context_call(
            h.run,
            JobId::new(),
            ContextPurpose::ReadOnlyQuestion,
            h.builder.clone(),
            h.handle.clone(),
            s.sources.clone(),
        )
        .unwrap();
    let (_, ledger, gateway) = gateway(&s, dir.path(), &transport, &call, Some(&resource));
    let verify = transport.verifier(s.sources.clone());
    assert!(
        call.request().sources.iter().all(|f| verify(
            f,
            &call.request().scope,
            &call.request().purpose
        )),
        "input closure failed local source verification"
    );
    assert!(
        matches!(
            gateway.prepare(call.request().clone()),
            Err(EgressError::Revoked)
        ),
        "derived question bypassed upstream cloud permission"
    );
    assert_eq!(transport.driver_invocations(), 0);
    assert_eq!(ledger.balance("public-context-eval").unwrap().spent, 0);
    assert!(
        call.request()
            .sources
            .iter()
            .any(|frame| frame.source == upstream.source)
    );
}

#[test]
fn clarification_dependency_closure_keeps_upstream_scope_and_legacy_dispatch_refuses_derived_input()
{
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), false);
    let h = context(&s, &ByteBoundCounter);
    let scope = h.builder.materialize(&h.handle).unwrap().use_scope;
    let original = input(
        &s,
        "编写的上游日期依据，未授权云端处理。",
        UseScope::LongTerm,
        "clarification-original-no-cloud",
    );
    let mut answer = input(
        &s,
        "日期为2026-11-18，尚未提交。",
        scope.clone(),
        "clarification-derived-answer",
    );
    let mut view = s.sources.view(&answer.source, &scope).unwrap();
    view.extensions.push(RepresentationExtension {
        namespace: "OPS.answer_dependency_contract".into(),
        schema_version: 1,
        artifact: TextArtifact::Excerpt,
        payload: serde_json::json!({"kind":"authored_dependency_control"}),
        dependencies: vec![original.clone()],
    });
    let updated = s
        .sources
        .publish_representation(&answer.source, &answer.source_revision, view, false)
        .unwrap();
    answer.source_revision = updated.revision;
    let handle = h
        .builder
        .supplement_clarification(
            &h.handle,
            &[memoweave_retrieval::cache::ContextInput {
                reference: answer.clone(),
                stored_scope: scope,
            }],
            &ByteBoundCounter,
        )
        .unwrap();
    let transport = fixture_transport();
    let call = transport
        .context_call(
            h.run,
            JobId::new(),
            ContextPurpose::Preparation,
            h.builder.clone(),
            handle.clone(),
            s.sources.clone(),
        )
        .unwrap();
    let resource = s
        .sources
        .current(&original.source, &UseScope::LongTerm)
        .unwrap()
        .resource;
    let (_, ledger, gateway) = gateway(&s, dir.path(), &transport, &call, Some(&resource));
    assert!(matches!(
        gateway.prepare(call.request().clone()),
        Err(EgressError::Revoked)
    ));
    drop(call);
    let mut request = request();
    request.run = h.run;
    request.context = h.builder.materialize(&handle).unwrap();
    request.context.evidence.retain(|e| e.reference == answer);
    request.scope.use_scope = request.context.use_scope.clone();
    request.scope.epochs = request.context.epochs.clone();
    let legacy = preparation_dispatcher(Arc::new(gateway), transport.clone(), s.sources.clone());
    assert!(
        matches!(legacy(&request,&[],&AtomicBool::new(false),&||true),DispatchOutcome::NotSent(code) if code=="preparation_full_context_required")
    );
    assert_eq!(transport.driver_invocations(), 0);
    assert_eq!(ledger.balance("public-context-eval").unwrap().spent, 0);
}

#[test]
fn clarification_supplement_retains_memory_advances_same_query_and_invalidates_old_handle() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), false);
    let h = context(&s, &ByteBoundCounter);
    let before = h.builder.materialize(&h.handle).unwrap();
    let alien = input(
        &s,
        "另一次会话的回答",
        UseScope::RunOnly {
            run_id: RunId::new(),
        },
        "alien-answer",
    );
    assert!(
        h.builder
            .supplement_clarification(
                &h.handle,
                &[memoweave_retrieval::cache::ContextInput {
                    reference: alien,
                    stored_scope: before.use_scope.clone()
                }],
                &ByteBoundCounter
            )
            .is_err()
    );
    assert!(h.builder.check(&h.handle).is_ok());
    let answer = input(
        &s,
        "本次准备使用2026-11-18，尚未提交。",
        before.use_scope.clone(),
        "prepared-date-answer",
    );
    let next = h
        .builder
        .supplement_clarification(
            &h.handle,
            &[memoweave_retrieval::cache::ContextInput {
                reference: answer.clone(),
                stored_scope: before.use_scope.clone(),
            }],
            &ByteBoundCounter,
        )
        .unwrap();
    let after = h.builder.materialize(&next).unwrap();
    assert_eq!(after.query_id, before.query_id);
    assert_eq!(after.query_revision, before.query_revision + 1);
    assert_ne!(after.package_id, before.package_id);
    assert_eq!(after.goal, before.goal);
    assert_eq!(after.project, before.project);
    assert_eq!(after.expires_at, before.expires_at);
    assert_eq!(
        serde_json::to_value(&after.facts).unwrap(),
        serde_json::to_value(&before.facts).unwrap()
    );
    assert!(after.evidence.iter().any(|e| e.reference == answer));
    assert!(h.builder.check(&h.handle).is_err());
    let current = s.sources.current(&answer.source, &after.use_scope).unwrap();
    let mut changed = s.sources.view(&answer.source, &after.use_scope).unwrap();
    changed.units[0].text = "日期更正为2026-11-19。".into();
    s.sources
        .publish_representation(&answer.source, &current.revision, changed, false)
        .unwrap();
    assert!(
        h.builder.check(&next).is_err(),
        "old answer revision remained usable"
    );
}

fn preparation_request(h: &ContextHarness) -> ExecutionRequest {
    let mut request = request();
    request.run = h.run;
    request.context = h.builder.materialize(&h.handle).unwrap();
    request.scope.use_scope = request.context.use_scope.clone();
    request.scope.epochs = request.context.epochs.clone();
    request.scope.expires_at = request.context.expires_at.clone();
    request
}

#[test]
fn root_clarification_binds_actual_user_proof_and_registers_all_new_output_dependencies() {
    use memoweave_app_runtime::preparation_context::*;
    let dir = tempfile::tempdir().unwrap();
    let mut s = Setup::new(dir.path(), false);
    let h = context_for_question(
        &s,
        &ByteBoundCounter,
        "准备灯塔收口核对清单，金额1200.50元尚未核对，必须写明核对日期。",
    );
    let question = h.builder.question_input(&h.handle).unwrap().reference;
    let contexts = RootPreparationContexts::new(
        h.builder.clone(),
        s.sources.clone(),
        Arc::new(ByteBoundCounter),
    );
    contexts.install(h.run, h.handle.clone()).unwrap();
    let events = Arc::new(Mutex::new(Vec::<BackendEvent>::new()));
    let sink = events.clone();
    let gate = contexts.clone();
    let response = contexts.clone();
    s.request = preparation_request(&h);
    s.runtime=ExecutionRuntime::new(BackendProbe{schema_version:1,status:ProbeStatus::Ready,backend:Some(descriptor()),gap_codes:vec![],fixture_artifact_sha256:Some("a".repeat(64))},s.db.module_writer("EXE").unwrap(),s.db.read_view(),Arc::new(move |r,a|gate.allows_request(r,a)),Arc::new(move |a,r|response.permits_response(a,r)),Arc::new(now),Arc::new(|r,answers,_,_|{
        if answers.is_empty(){return DispatchOutcome::Clarification("核对日期是哪一天？".into());}
        assert_eq!(r.context.query_revision,2);assert!(!r.context.facts.is_empty());
        assert!(r.context.evidence.iter().any(|e|e.exact_text.as_ref().is_some_and(|t|t.contains("2026-11-18"))));
        DispatchOutcome::Draft(BackendDraft{input_package:r.context.package_id,uncertainty:vec![],ast:ReportAst{schema_version:1,title:"合同控制输入：收口核对清单".into(),blocks:vec![ReportBlock::Paragraph{text:"收口应核对所有差异，金额1200.50元尚未核对，核对日期2026-11-18；草稿尚未交付。".into(),sources:vec!["question".into(),"rule".into(),"answer".into()]}],source_index:vec![SourceLabel{id:"question".into(),label:"用户目标".into()},SourceLabel{id:"rule".into(),label:"范围内已确认术语".into()},SourceLabel{id:"answer".into(),label:"本次澄清日期".into()}]}})
    }),Arc::new(move |e|sink.lock().unwrap().push(e))).unwrap();
    s.runtime.prepare(s.request.clone()).unwrap();
    assert_eq!(
        s.runtime.start(h.run).unwrap().status,
        RunStatus::AwaitingClarification
    );
    let binding = events
        .lock()
        .unwrap()
        .iter()
        .find_map(|e| {
            if let BackendEvent::ClarificationNeeded { binding, .. } = e {
                Some(binding.clone())
            } else {
                None
            }
        })
        .unwrap();
    let wrong = input(
        &s,
        "2026-11-18",
        s.request.scope.use_scope.clone(),
        "unbound-answer",
    );
    assert!(contexts.accept_answer(&s.runtime, &binding, wrong).is_err());
    assert_eq!(
        s.runtime.inspect(h.run).unwrap().status,
        RunStatus::AwaitingClarification
    );
    let proof = input(
        &s,
        &preparation_answer_text(&binding, "核对日期是2026-11-18，尚未提交。").unwrap(),
        s.request.scope.use_scope.clone(),
        "bound-preparation-answer",
    );
    let resumed = contexts
        .accept_answer(&s.runtime, &binding, proof.clone())
        .unwrap();
    assert_eq!(resumed.run, h.run);
    assert_eq!(resumed.status, RunStatus::Prepared);
    assert_eq!(
        contexts
            .accept_answer(&s.runtime, &binding, proof.clone())
            .unwrap()
            .context_package,
        resumed.context_package
    );
    assert_eq!(s.runtime.start(h.run).unwrap().status, RunStatus::Running);
    let state = contexts.binding(
        &ExecutionRequest {
            context: {
                let mut p = s.request.context.clone();
                p.package_id = resumed.context_package;
                p.query_revision = 2;
                p
            },
            ..s.request.clone()
        },
        std::slice::from_ref(&proof.source),
    );
    assert!(state.is_err(), "forged package missing answer accepted");
    let draft = s.runtime.collect(h.run).unwrap();
    assert_eq!(draft.input_package, resumed.context_package);
    let snapshot = contexts.current_context(h.run).unwrap();
    let bindings = BTreeMap::from([
        (
            "question".into(),
            snapshot
                .evidence
                .iter()
                .position(|e| e.reference == question)
                .unwrap(),
        ),
        (
            "rule".into(),
            snapshot
                .evidence
                .iter()
                .position(|e| e.reference == h.rule_proof)
                .unwrap(),
        ),
        (
            "answer".into(),
            snapshot
                .evidence
                .iter()
                .position(|e| e.reference == proof)
                .unwrap(),
        ),
    ]);
    let actions = [
        (OutputFormat::Markdown, RunId::new()),
        (OutputFormat::Docx, RunId::new()),
    ];
    let result = deliver_preparation(
        &s.runtime,
        &s.artifacts,
        &s.root,
        &s.registrar,
        HandoffPlan {
            run: h.run,
            actions: &actions,
            citation_bindings: &bindings,
            task: PreparationTask::Unlinked,
        },
        &|| true,
    )
    .unwrap();
    assert_eq!(result.registered.len(), 2);
    assert!(!result.externally_delivered);
    let source = &result.registered[0].source;
    assert!(s.sources.raw_bytes(source, &snapshot.use_scope).is_ok());
    let mut availability = s
        .sources
        .current(&proof.source, &snapshot.use_scope)
        .unwrap()
        .availability;
    availability.excerpt = Availability::Unavailable {
        reason: UnavailableReason::PermissionDenied,
    };
    s.sources
        .set_availability(&proof.source, availability)
        .unwrap();
    assert!(s.sources.view(source, &snapshot.use_scope).is_err());
    assert!(s.sources.raw_bytes(source, &snapshot.use_scope).is_err());
    assert!(s.runtime.collect(h.run).is_err());
    println!(
        "ROOT_CLARIFICATION actual_ing_ret_exe=true authored_two_turn_dispatch=true same_run=true facts_retained=true answer_dependency_bound=true files=2 withdrawn_answer_blocks_managed_raw=true"
    );
}
fn full_dispatch(
    s: &Setup,
    h: &ContextHarness,
    path: &std::path::Path,
    transport: Arc<CodexTransport>,
    excluded: Option<&Resource>,
) -> (DraftDispatcher, Arc<BudgetLedger>) {
    let call = transport
        .context_call(
            h.run,
            JobId::new(),
            ContextPurpose::Preparation,
            h.builder.clone(),
            h.handle.clone(),
            s.sources.clone(),
        )
        .unwrap();
    let (_, ledger, gateway) = gateway(s, path, &transport, &call, excluded);
    drop(call);
    let builder = h.builder.clone();
    let handle = h.handle.clone();
    (
        context_preparation_dispatcher(
            Arc::new(gateway),
            transport,
            s.sources.clone(),
            Arc::new(move |_, _| {
                Ok(PreparationContextBinding {
                    builder: builder.clone(),
                    handle: handle.clone(),
                })
            }),
        ),
        ledger,
    )
}

#[test]
fn full_preparation_rejects_tampered_memory_unbound_answers_and_revoked_dependencies_before_driver()
{
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), false);
    let h = context(&s, &ByteBoundCounter);
    let request = preparation_request(&h);
    let transport = fixture_transport();
    let rule_resource = s
        .sources
        .current(&h.rule_proof.source, &UseScope::LongTerm)
        .unwrap()
        .resource;
    let (dispatch, ledger) =
        full_dispatch(&s, &h, dir.path(), transport.clone(), Some(&rule_resource));
    let cancel = AtomicBool::new(false);
    let mut altered = request.clone();
    altered.context.goal.push_str(" altered");
    assert!(matches!(
        dispatch(&altered, &[], &cancel, &|| true),
        DispatchOutcome::NotSent(_)
    ));
    altered = request.clone();
    altered.context.facts.clear();
    assert!(matches!(
        dispatch(&altered, &[], &cancel, &|| true),
        DispatchOutcome::NotSent(_)
    ));
    assert!(matches!(
        dispatch(
            &request,
            std::slice::from_ref(&s.parent.source),
            &cancel,
            &|| true
        ),
        DispatchOutcome::NotSent(_)
    ));
    assert!(matches!(
        dispatch(&request, &[], &cancel, &|| true),
        DispatchOutcome::NotSent(_)
    ));
    assert!(matches!(
        dispatch(&request, &[], &cancel, &|| false),
        DispatchOutcome::NotSent(_)
    ));
    assert_eq!(transport.driver_invocations(), 0);
    assert_eq!(ledger.balance("public-context-eval").unwrap().spent, 0);
    h.active.store(false, Ordering::SeqCst);
    assert!(matches!(
        dispatch(&request, &[], &cancel, &|| true),
        DispatchOutcome::NotSent(_)
    ));
}

#[test]
#[ignore = "Actual configured Codex + local vocabulary + real file readback; public fictional preparation only"]
fn actual_full_context_preparation_renders_files_and_registers_scoped_saved_work() {
    actual_preparation(false, false);
}
#[test]
#[ignore = "Actual two Codex turns + local vocabulary + bound user date + native file readback; public fiction only"]
fn actual_full_context_preparation_clarifies_once_and_resumes_same_run() {
    actual_preparation(true, false);
}
#[test]
#[ignore = "Actual Codex with fully authorized transitive input + local vocabulary + native files; public fiction only"]
fn actual_full_context_preparation_with_authorized_upstream_keeps_original_amount() {
    actual_preparation(false, true);
}
fn actual_preparation(clarify: bool, derived: bool) {
    use memoweave_app_runtime::preparation_context::*;
    let dir = tempfile::tempdir().unwrap();
    let mut s = Setup::new(dir.path(), false);
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("artifacts/execution/backend-probe.json")).unwrap(),
    )
    .unwrap();
    let probe: BackendProbe =
        serde_json::from_value(report["cases"][0]["result"]["probe"].clone()).unwrap();
    probe.validate().unwrap();
    let transport = CodexTransport::new(
        CodexBridge::new(CodexBridgeConfig {
            python: root.join(".venv/Scripts/python.exe"),
            bridge: root.join("workers/execution/bridge.py"),
            backend: probe.backend.clone().unwrap(),
            configuration_sha256: report["cases"][0]["result"]["evidence"]["configuration_sha256"]
                .as_str()
                .unwrap()
                .into(),
            timeout: std::time::Duration::from_secs(180),
        })
        .unwrap(),
    );
    let cfg = std::fs::read_to_string(root.join(".venv/pyvenv.cfg")).unwrap();
    let python =
        std::path::PathBuf::from(cfg.lines().find_map(|l| l.strip_prefix("home = ")).unwrap())
            .join("python.exe");
    let counter = LocalTokenCounter::new(
        Arc::new(LocalProvider::open(token_meter_config(&root, python)).unwrap()),
        Arc::new(AtomicBool::new(false)),
        Arc::new(|_| true),
    )
    .unwrap();
    let counter = Arc::new(counter);
    let goal = if derived {
        "请把灯塔项目的收口核对步骤准备成简短工作草稿。金额只在上游依据里，请原样保留；只准备、不发送、不宣称完成。"
    } else if clarify {
        "请为灯塔项目收口准备一份核对工作清单。金额1200.50元尚未核对；清单必须写明唯一的核对日期，目前未确定。缺日期时只询问核对日期，保留已有背景，不发送、不宣称完成。"
    } else {
        "请把灯塔项目的收口步骤准备成简短工作草稿。金额1200.50元尚未核对；只准备，不发送、不宣称完成。"
    };
    let upstream = if derived {
        vec![input(
            &s,
            "公开编写的派生准备控制：核对金额为825100.80元，尚未核对，尚未提交或验收。",
            UseScope::LongTerm,
            "root-public-authorized-upstream",
        )]
    } else {
        vec![]
    };
    let h = context_with_dependencies(&s, &*counter, goal, &upstream);
    let call = transport
        .context_call(
            h.run,
            JobId::new(),
            ContextPurpose::Preparation,
            h.builder.clone(),
            h.handle.clone(),
            s.sources.clone(),
        )
        .unwrap();
    let (policy, ledger, gateway) = gateway(&s, dir.path(), &transport, &call, None);
    drop(call);
    let contexts = RootPreparationContexts::new(h.builder.clone(), s.sources.clone(), counter);
    contexts.install(h.run, h.handle.clone()).unwrap();
    let binder = contexts.clone();
    let dispatch = context_preparation_dispatcher(
        Arc::new(gateway),
        transport.clone(),
        s.sources.clone(),
        Arc::new(move |r, a| binder.binding(r, a)),
    );
    let gate = contexts.clone();
    let response = contexts.clone();
    let stamp = policy.cache_stamp().unwrap();
    let events = Arc::new(Mutex::new(Vec::<BackendEvent>::new()));
    let sink = events.clone();
    s.request = preparation_request(&h);
    s.request.output_stem = "公开仿真灯塔收口准备".into();
    s.runtime = ExecutionRuntime::new(
        probe,
        s.db.module_writer("EXE").unwrap(),
        s.db.read_view(),
        Arc::new(move |r, a| gate.allows_request(r, a) && policy.cache_is_current(&stamp)),
        Arc::new(move |a, r| response.permits_response(a, r)),
        Arc::new(now),
        dispatch,
        Arc::new(move |event| sink.lock().unwrap().push(event)),
    )
    .unwrap();
    s.runtime.prepare(s.request.clone()).unwrap();
    let at = std::time::Instant::now();
    let state = s.runtime.start(h.run).unwrap();
    let mut answers = vec![];
    let mut asked = None;
    if clarify {
        assert_eq!(
            state.status,
            RunStatus::AwaitingClarification,
            "{:?}",
            state.gaps
        );
        let (binding, question) = events
            .lock()
            .unwrap()
            .iter()
            .find_map(|e| {
                if let BackendEvent::ClarificationNeeded {
                    binding, question, ..
                } = e
                {
                    Some((binding.clone(), question.clone()))
                } else {
                    None
                }
            })
            .unwrap();
        assert!(
            question.contains("日期") || question.contains("哪天") || question.contains("哪一天"),
            "{question}"
        );
        let proof = input(
            &s,
            &preparation_answer_text(&binding, "核对日期是2026-11-18，只准备草稿，不提交。")
                .unwrap(),
            s.request.scope.use_scope.clone(),
            "root-context-question",
        );
        let resumed = contexts
            .accept_answer(&s.runtime, &binding, proof.clone())
            .unwrap();
        assert_eq!(resumed.run, h.run);
        answers.push(proof.source);
        s.request.context = contexts.current_context(h.run).unwrap();
        assert_eq!(s.request.context.query_revision, 2);
        assert!(!s.request.context.facts.is_empty());
        asked = Some(question);
        let completed = s.runtime.start(h.run).unwrap();
        assert_eq!(completed.status, RunStatus::Running, "{:?}", completed.gaps);
    } else {
        assert_eq!(state.status, RunStatus::Running, "{:?}", state.gaps);
    }
    let binding = contexts.binding(&s.request, &answers).unwrap();
    let call = transport
        .context_call(
            h.run,
            JobId::new(),
            ContextPurpose::Preparation,
            binding.builder,
            binding.handle,
            s.sources.clone(),
        )
        .unwrap();
    let package = contexts.current_context(h.run).unwrap();
    let bindings = call
        .request()
        .sources
        .iter()
        .filter(|f| f.artifact_id != "C1")
        .map(|f| {
            (
                f.artifact_id.clone(),
                package
                    .evidence
                    .iter()
                    .position(|e| {
                        e.reference.source == f.source && e.reference.source_revision == f.revision
                    })
                    .expect("frame has no package evidence"),
            )
        })
        .collect::<BTreeMap<_, _>>();
    drop(call);
    let draft = s.runtime.collect(h.run).unwrap();
    let text = serde_json::to_string(&draft.ast).unwrap();
    if clarify {
        assert!(text.contains("2026-11-18"), "date not retained: {text}");
    }
    assert!(
        text.contains(if derived { "825100.80" } else { "1200.50" })
            && text.contains("差异")
            && (text.contains("未") || text.contains("尚")),
        "{text}"
    );
    assert!(
        draft.ast.source_index.iter().any(|s| s.id.starts_with('S')),
        "memory not cited: {text}"
    );
    let actions = [
        (OutputFormat::Markdown, RunId::new()),
        (OutputFormat::Docx, RunId::new()),
    ];
    let result = deliver_preparation(
        &s.runtime,
        &s.artifacts,
        &s.root,
        &s.registrar,
        HandoffPlan {
            run: h.run,
            actions: &actions,
            citation_bindings: &bindings,
            task: PreparationTask::Unlinked,
        },
        &|| true,
    )
    .unwrap();
    assert_eq!(result.verified_files.len(), 2);
    assert_eq!(result.registered.len(), 2);
    assert!(result.registration_pending.is_empty());
    assert!(!result.externally_delivered);
    for output in &result.registered {
        let event = s
            .registrar
            .services
            .outcomes
            .event(
                output.saved_work_event,
                &s.request.scope.use_scope,
                &s.request.scope.epochs,
            )
            .unwrap();
        assert_eq!(event.event.stage, WorkStage::SavedCopy);
        assert_eq!(event.event.contribution, Contribution::AgentAssisted);
    }
    assert!(ledger.balance("public-context-eval").unwrap().spent > 0);
    assert_eq!(transport.driver_invocations(), if clarify { 2 } else { 1 });
    let out = root
        .join(".local/full-context-preparation")
        .join(if derived {
            "derived"
        } else if clarify {
            "clarified"
        } else {
            "one-turn"
        });
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("actual.json"),serde_json::to_vec_pretty(&serde_json::json!({"actual_codex":true,"actual_local_token_meter":true,"actual_ret_context":true,"authored_clock_and_permissions":true,"upstream_inputs":upstream,"input_count":package.evidence.len(),"clarification_question":asked,"same_run":h.run,"query_revision":package.query_revision,"model_ast":draft.ast,"file_receipts":result.verified_files,"registered":result.registered,"elapsed_seconds":at.elapsed().as_secs_f64(),"externally_delivered":false})).unwrap()).unwrap();
    for file in &result.verified_files {
        std::fs::copy(
            dir.path().join("output").join(&file.leaf_name),
            out.join(&file.leaf_name),
        )
        .unwrap();
    }
    println!(
        "FULL_CONTEXT_PREPARATION actual_codex=true local_meter=true files=2 saved_work_events=2 actual_memory_meaning=true externally_delivered=false clarified={} elapsed_ms={}",
        clarify,
        at.elapsed().as_millis()
    );
}

#[test]
fn confirmed_rule_revision_invalidates_an_already_bound_context() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), false);
    let h = context(&s, &ByteBoundCounter);
    let transport = fixture_transport();
    let call = transport
        .context_call(
            h.run,
            JobId::new(),
            ContextPurpose::ReadOnlyQuestion,
            h.builder.clone(),
            h.handle.clone(),
            s.sources.clone(),
        )
        .unwrap();
    let mut correction = h.rule.command.clone();
    correction.operation = RunId::new();
    correction.update = memoweave_memory::RuleUpdate::Correct;
    correction.known_at.utc += chrono::Duration::seconds(1);
    correction.expected_revision = Some(h.rule.fact.claim.revision.clone());
    correction.value = memoweave_memory::RuleValue::Term {
        expression: "收口".into(),
        meaning: "完成差异复核，尚未提交".into(),
    };
    let proof = input(
        &s,
        &correction.confirmation().unwrap(),
        UseScope::LongTerm,
        "root-context-revised-term",
    );
    s.registrar
        .services
        .memory
        .write_rule(correction, proof)
        .unwrap();
    assert!(h.builder.check(&h.handle).is_err());
    assert!(matches!(
        transport.send_checked(call.request(), &|| true),
        TransportOutcome::NotSent
    ));
    assert_eq!(
        transport.driver_invocations(),
        0,
        "stale rule reached the local driver"
    );
    println!("CONTEXT_CHANGED_RULE old_context_not_sent=true actual_mem_revision=true");
}

fn business_counts(s: &Setup) -> Vec<(String, i64)> {
    s.db.read_view().query(|c| {
        let names = c.query_map("SELECT name FROM sqlite_master WHERE type='table' AND (name LIKE 'ing_%' OR name LIKE 'mem_%' OR name LIKE 'ret_%' OR name LIKE 'tsk_%' OR name LIKE 'exe_%' OR name LIKE 'und_%') ORDER BY name", [], |r| r.get::<_, String>(0))?;
        names.into_iter().map(|name| { let n = c.query_row(&format!("SELECT COUNT(*) FROM {name}"), [], |r| r.get::<_, i64>(0))?; Ok((name,n)) }).collect()
    }).unwrap()
}
fn wait_adjustable(chat: &RootChatService, id: RunId) -> ChatMessage {
    let started = std::time::Instant::now();
    loop {
        let message = wait_message(chat, id);
        if message.can_adjust {
            return message;
        }
        assert!(started.elapsed().as_secs() < 3);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}
#[test]
fn changing_question_scope_reuses_one_message_and_run_without_rewriting_work_history() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), false);
    let delivered = s
        .deliver(&[
            (OutputFormat::Markdown, RunId::new()),
            (OutputFormat::Docx, RunId::new()),
        ])
        .unwrap();
    let event = delivered.registered[0].saved_work_event;
    let original = s
        .registrar
        .services
        .outcomes
        .event(event, &UseScope::LongTerm, &epochs())
        .unwrap()
        .current_token();
    let h = context(&s, &ByteBoundCounter);
    let transport = fixture_transport();
    let call = transport
        .context_call(
            h.run,
            JobId::new(),
            ContextPurpose::ReadOnlyQuestion,
            h.builder.clone(),
            h.handle.clone(),
            s.sources.clone(),
        )
        .unwrap();
    let (_, ledger, gateway) = gateway(&s, dir.path(), &transport, &call, None);
    drop(call);
    let registry = temporary(&s, &h);
    let mut config = chat_config(&h, registry.clone(), Arc::new(ByteBoundCounter));
    let auth = config.authority.clone();
    config.authority = Arc::new(move || {
        let mut state = auth();
        state.project = None;
        state
    });
    let chat = RootChatService::new(
        s.sources.clone(),
        h.builder.clone(),
        transport.clone(),
        Arc::new(gateway),
        config,
    )
    .unwrap();
    let id = RunId::new();
    let before = business_counts(&s);
    let question = "这个工作下一步如何准备？";
    chat.send(id, question, &[]).unwrap();
    let initial = wait_adjustable(&chat, id);
    assert_eq!(initial.state, "clarification");
    assert_eq!(initial.query_revision, 1);
    assert!(chat.requery(id, 1, Some(EntityId::new())).is_err());
    chat.requery(id, 1, h.rule.command.scope.project()).unwrap();
    assert!(
        chat.requery(id, 1, None).is_err(),
        "old scope edit was reused"
    );
    let selected = wait_adjustable(&chat, id);
    assert_eq!(selected.id, id);
    assert_eq!(selected.query_revision, 2);
    assert_eq!(selected.scope_label, "公开规则的仿真灯塔项目");
    // This contract deliberately does not grant the new run cloud access.
    assert_eq!(selected.state, "failed");
    assert_eq!(transport.driver_invocations(), 0);
    chat.requery(id, 2, None).unwrap();
    let general = wait_adjustable(&chat, id);
    assert_eq!(general.id, id);
    assert_eq!(general.query_revision, 3);
    assert_eq!(general.state, "clarification");
    assert!(
        general.scope_label.starts_with("已连接本机工作记忆")
            || general.scope_label.starts_with("已关联工作记忆")
            || general.scope_label.starts_with("问题与获准长期背景"),
        "unexpected general scope_label: {}",
        general.scope_label
    );
    chat.send(id, question, &[]).unwrap();
    assert_eq!(wait_adjustable(&chat, id).query_revision, 3);
    assert_eq!(before, business_counts(&s));
    assert_eq!(
        s.registrar
            .services
            .outcomes
            .event(event, &UseScope::LongTerm, &epochs())
            .unwrap()
            .current_token(),
        original
    );
    let count =
        s.db.read_view()
            .query(|c| {
                c.query_row("SELECT count(*) FROM lif_temporary_runs", [], |r| {
                    r.get::<_, i64>(0)
                })
            })
            .unwrap();
    assert_eq!(count, 1);
    assert_eq!(ledger.balance("public-context-eval").unwrap().spent, 0);
    chat.close(id).unwrap();
    println!(
        "CHAT_SCOPE same_message=true same_r1_run=true query_revisions=3 invalid_project_and_old_revision_denied=true original_event_unchanged=true sql_business_rows_unchanged=true driver_invocations=0"
    );
}
#[test]
fn chat_without_event_refs_clarifies_and_retries_do_not_create_business_records() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), false);
    let h = context(&s, &ByteBoundCounter);
    let transport = fixture_transport();
    let call = transport
        .context_call(
            h.run,
            JobId::new(),
            ContextPurpose::ReadOnlyQuestion,
            h.builder.clone(),
            h.handle.clone(),
            s.sources.clone(),
        )
        .unwrap();
    let (_, ledger, gateway) = gateway(&s, dir.path(), &transport, &call, None);
    drop(call);
    let registry = temporary(&s, &h);
    let mut config = chat_config(&h, registry.clone(), Arc::new(ByteBoundCounter));
    let auth = config.authority.clone();
    config.authority = Arc::new(move || {
        let mut state = auth();
        state.project = None;
        state
    });
    let chat = RootChatService::new(
        s.sources.clone(),
        h.builder.clone(),
        transport,
        Arc::new(gateway),
        config,
    )
    .unwrap();
    let before = business_counts(&s);
    let id = RunId::new();
    chat.send(id, "这个工作下一步如何准备？", &[]).unwrap();
    let message = wait_message(&chat, id);
    assert_eq!(message.state, "clarification");
    assert!(message.detail.contains("名称") || message.detail.contains("项目"));
    assert!(message.answer.is_none());
    for _ in 0..10 {
        chat.send(id, "这个工作下一步如何准备？", &[]).unwrap();
    }
    assert!(chat.send(id, "另一问题", &[]).is_err());
    assert_eq!(business_counts(&s), before);
    assert_eq!(ledger.balance("public-context-eval").unwrap().spent, 0);
    let run_json =
        s.db.read_view()
            .query(|c| {
                c.query_map("SELECT body_json FROM lif_temporary_runs", [], |r| {
                    r.get::<_, String>(0)
                })
            })
            .unwrap();
    assert_eq!(run_json.len(), 1);
    assert!(!run_json[0].contains("这个工作"));
    let run: TemporaryRun = serde_json::from_str(&run_json[0]).unwrap();
    h.state.lock().unwrap().now.utc += chrono::Duration::minutes(31);
    assert_eq!(
        chat.sweep().unwrap(),
        1,
        "expired headless question was not cleaned"
    );
    assert!(!registry.allows(run.run));
    assert!(chat.read(id).is_err());
    assert!(registry.close(run.run).unwrap().complete);
    println!(
        "CHAT_READONLY actual_async_service=true no_event_refs=true decisive_clarification=true ten_retries_one_run=true sql_business_rows_unchanged=true expired_scope_swept=true r1_scope_closed=true model_calls=0"
    );
}

struct BlockedCounter {
    entered: AtomicBool,
    release: AtomicBool,
}
impl TextTokenCounter for BlockedCounter {
    fn count(&self, text: &str, permit: ModelJobPermit) -> Result<TokenCount, InferenceError> {
        self.entered.store(true, Ordering::SeqCst);
        let start = std::time::Instant::now();
        while !self.release.load(Ordering::SeqCst) && start.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        ByteBoundCounter.count(text, permit)
    }
}
#[test]
fn stopping_chat_denies_scope_before_worker_join_and_does_not_block_status_reads() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), false);
    let h = context(&s, &ByteBoundCounter);
    let transport = fixture_transport();
    let call = transport
        .context_call(
            h.run,
            JobId::new(),
            ContextPurpose::ReadOnlyQuestion,
            h.builder.clone(),
            h.handle.clone(),
            s.sources.clone(),
        )
        .unwrap();
    let (_, ledger, gateway) = gateway(&s, dir.path(), &transport, &call, None);
    drop(call);
    let registry = temporary(&s, &h);
    let counter = Arc::new(BlockedCounter {
        entered: AtomicBool::new(false),
        release: AtomicBool::new(false),
    });
    let owned = memoweave_app_runtime::work_registry::RootWorkRegistry::new(4).unwrap();
    let mut config = chat_config(&h, registry.clone(), counter.clone());
    config.work_registry = Some(owned.clone());
    let chat = RootChatService::new(
        s.sources.clone(),
        h.builder.clone(),
        transport,
        Arc::new(gateway),
        config,
    )
    .unwrap();
    let before = business_counts(&s);
    let id = RunId::new();
    let start = std::time::Instant::now();
    chat.send(id, "收口是什么意思？", &[]).unwrap();
    assert!(start.elapsed().as_millis() < 500, "async admission blocked");
    while !counter.entered.load(Ordering::SeqCst) {
        assert!(start.elapsed().as_secs() < 3);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(owned.active_count().unwrap(), 1);
    let mut latencies = vec![];
    for _ in 0..1000 {
        let now = std::time::Instant::now();
        chat.read(id).unwrap();
        latencies.push(now.elapsed().as_nanos() as u64);
    }
    latencies.sort_unstable();
    assert!(latencies[949] < 20_000_000);
    let run: TemporaryRun = serde_json::from_str(
        &s.db
            .read_view()
            .query(|c| {
                c.query_row("SELECT body_json FROM lif_temporary_runs", [], |r| {
                    r.get::<_, String>(0)
                })
            })
            .unwrap(),
    )
    .unwrap();
    let DesktopView::ChatClosed {
        cleanup_pending, ..
    } = chat.close(id).unwrap()
    else {
        panic!()
    };
    assert!(cleanup_pending);
    assert!(
        !registry.allows(run.run),
        "scope stayed active while worker was stopping"
    );
    assert!(chat.read(id).is_err());
    assert!(matches!(
        owned.close_run_and_wait(run.run, std::time::Duration::ZERO),
        Err(memoweave_app_runtime::work_registry::WorkError::Pending)
    ));
    counter.release.store(true, Ordering::SeqCst);
    let wait = std::time::Instant::now();
    loop {
        if let DesktopView::ChatClosed {
            cleanup_pending: false,
            ..
        } = chat.close(id).unwrap()
        {
            break;
        }
        assert!(wait.elapsed().as_secs() < 5);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(registry.close(run.run).unwrap().complete);
    assert_eq!(owned.active_count().unwrap(), 0);
    assert_eq!(before, business_counts(&s));
    assert_eq!(ledger.balance("public-context-eval").unwrap().spent, 0);
    println!(
        "CHAT_CANCEL actual_lif_gate=true deny_before_join=true cleanup_after_worker=true actual_status_reads=1000 status_p95_ns={} sql_business_rows_unchanged=true model_calls=0 counter=blocked_contract_fixture",
        latencies[949]
    );
}

#[test]
#[ignore = "Actual installed Codex plus local AppContainer vocabulary; only public fictional inputs"]
fn actual_codex_answers_scoped_term_through_gateway_without_task_or_artifact_write() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), false);
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("artifacts/execution/backend-probe.json")).unwrap(),
    )
    .unwrap();
    let probe: BackendProbe =
        serde_json::from_value(report["cases"][0]["result"]["probe"].clone()).unwrap();
    probe.validate().unwrap();
    let transport = CodexTransport::new(
        CodexBridge::new(CodexBridgeConfig {
            python: root.join(".venv/Scripts/python.exe"),
            bridge: root.join("workers/execution/bridge.py"),
            backend: probe.backend.unwrap(),
            configuration_sha256: report["cases"][0]["result"]["evidence"]["configuration_sha256"]
                .as_str()
                .unwrap()
                .into(),
            timeout: std::time::Duration::from_secs(180),
        })
        .unwrap(),
    );
    let cfg = std::fs::read_to_string(root.join(".venv/pyvenv.cfg")).unwrap();
    let python =
        std::path::PathBuf::from(cfg.lines().find_map(|l| l.strip_prefix("home = ")).unwrap())
            .join("python.exe");
    let counter = LocalTokenCounter::new(
        Arc::new(LocalProvider::open(token_meter_config(&root, python)).unwrap()),
        Arc::new(AtomicBool::new(false)),
        Arc::new(|_| true),
    )
    .unwrap();
    let h = context(&s, &counter);
    let call = transport
        .context_call(
            h.run,
            JobId::new(),
            ContextPurpose::ReadOnlyQuestion,
            h.builder.clone(),
            h.handle.clone(),
            s.sources.clone(),
        )
        .unwrap();
    let (_, ledger, gateway) = gateway(&s, dir.path(), &transport, &call, None);
    let business_state = || {
        s.db.read_view().query(|c| {
        let tables = c.query_map("SELECT name FROM sqlite_master WHERE type='table' AND (name LIKE 'tsk_%' OR name LIKE 'exe_%' OR name LIKE 'und_%') ORDER BY name", [], |r| r.get::<_, String>(0))?;
        tables.into_iter().map(|name| {
            let count = c.query_row(&format!("SELECT COUNT(*) FROM {name}"), [], |r| r.get::<_, i64>(0))?;
            Ok((name, count))
        }).collect::<Result<Vec<_>, _>>()
    }).unwrap()
    };
    let before = business_state();
    let started = std::time::Instant::now();
    let answer = call.send(&gateway, &AtomicBool::new(false)).unwrap();
    let ContextModelReply::Answer(ref draft) = answer.reply else {
        panic!("expected actual scoped term answer")
    };
    let json = serde_json::to_value(&draft.ast).unwrap();
    let text = serde_json::to_string(&draft.ast).unwrap();
    assert!(
        text.contains("差异") && text.contains("提交"),
        "actual answer: {text}"
    );
    assert!(!draft.ast.source_index.is_empty());
    assert_eq!(
        before,
        business_state(),
        "read-only question changed task/execution/outcome rows"
    );
    let balance = ledger.balance("public-context-eval").unwrap();
    assert!(balance.spent > 0 && balance.reserved == 0);
    let output = serde_json::json!({"schema_version":1,"actual_codex":true,"actual_local_vocabulary":true,
        "tokenizer_scope":"pinned-Qwen-vocabulary-not-Codex-tokenizer", "actual_policy_budget_gateway":true,
        "actual_scoped_memory":true,"task_execution_outcome_row_counts_unchanged":true,"answer":json,
        "elapsed_ms":started.elapsed().as_millis(),"quoted_units":answer.quoted_units,"usage_estimated":answer.usage_estimated,
        "spent_tokens":balance.spent,"scope":"public fictional term fixture; no captured user work; no claim of production Root readiness or answer-quality corpus completion"});
    std::fs::write(
        root.join("artifacts/execution/context-question.json"),
        serde_json::to_vec_pretty(&output).unwrap(),
    )
    .unwrap();
    println!(
        "CONTEXT_ACTUAL_CODEX actual_local_meter=true actual_scoped_term=true read_only_business_rows_unchanged=true elapsed_ms={}",
        started.elapsed().as_millis()
    );
}

#[test]
fn full_context_frames_include_scoped_facts_and_narrowed_sources_but_omission_and_old_context_cannot_send()
 {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), false);
    let h = context(&s, &ByteBoundCounter);
    let transport = fixture_transport();
    let operation = JobId::new();
    let call = transport
        .context_call(
            h.run,
            operation,
            ContextPurpose::ReadOnlyQuestion,
            h.builder.clone(),
            h.handle.clone(),
            s.sources.clone(),
        )
        .unwrap();
    let request = call.request();
    assert!(matches!(request.scope, UseScope::RunOnly { .. }));
    assert!(request.sources.iter().any(|f| f.artifact_id == "Q1"));
    let meta = request
        .sources
        .iter()
        .find(|f| f.artifact_id == "C1")
        .unwrap();
    assert!(meta.text.contains("核对所有差异") && meta.text.contains("scoped_rule"));
    assert!(
        request
            .sources
            .iter()
            .any(|f| f.source == h.rule_proof.source)
    );
    let verifier = transport.verifier(s.sources.clone());
    assert!(
        request
            .sources
            .iter()
            .all(|f| verifier(f, &request.scope, "work_question"))
    );
    let mut omitted = request.clone();
    omitted
        .sources
        .retain(|f| f.artifact_id == "Q1" || f.artifact_id == "C1");
    assert!(omitted.sources.len() < request.sources.len());
    assert!(matches!(
        transport.send_checked(&omitted, &|| true),
        TransportOutcome::NotSent
    ));
    let mut tampered = request.clone();
    tampered.sources[0].text.push_str(" altered");
    assert!(!verifier(
        &tampered.sources[0],
        &tampered.scope,
        "work_question"
    ));
    assert!(matches!(
        transport.send_checked(&tampered, &|| true),
        TransportOutcome::NotSent
    ));
    let mut other_operation = request.clone();
    other_operation.operation_id = JobId::new();
    assert!(matches!(
        transport.send_checked(&other_operation, &|| true),
        TransportOutcome::NotSent
    ));
    let mut reduced_budget = request.clone();
    reduced_budget.max_output_tokens = 1;
    assert!(matches!(
        transport.send_checked(&reduced_budget, &|| true),
        TransportOutcome::NotSent
    ));
    h.active.store(false, Ordering::SeqCst);
    assert!(!verifier(meta, &request.scope, "work_question"));
    assert!(matches!(
        transport.send_checked(request, &|| true),
        TransportOutcome::NotSent
    ));
    assert!(
        transport
            .context_call(
                RunId::new(),
                JobId::new(),
                ContextPurpose::ReadOnlyQuestion,
                h.builder.clone(),
                h.handle.clone(),
                s.sources.clone()
            )
            .is_err()
    );
    drop(call);
    assert_eq!(
        transport.driver_invocations(),
        0,
        "rejections reached the local driver"
    );
    println!(
        "CONTEXT_EGRESS actual_ret_mem_ing=true includes_scoped_metadata=true long_term_to_r1_narrowing=true omitted_provenance_not_sent=true stale_context_not_sent=true codec_fixture=conservative_bytes_no_model_quality_claim"
    );
}

#[test]
fn unconsented_retrieved_source_is_excluded_without_poisoning_consented_documents() {
    use memoweave_ingestion::{canonical_links::CanonicalLinks, duplicates::DuplicateDetector};
    use memoweave_memory::RuleContext;

    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), false);
    let consented = input(
        &s,
        "星海三期核心预算说明：项目总预算628.5万元，交付风险需提前评审。",
        UseScope::LongTerm,
        "root-consented-xinghai-doc",
    );
    let unconsented = input(
        &s,
        "星海三期本地未授权语音片段：这条本地记录未开启外部模型外发授权。",
        UseScope::LongTerm,
        "root-unconsented-local-only",
    );
    let consented_resource = s
        .sources
        .current(&consented.source, &UseScope::LongTerm)
        .unwrap()
        .resource;
    let unconsented_resource = s
        .sources
        .current(&unconsented.source, &UseScope::LongTerm)
        .unwrap()
        .resource;

    let lexical = Arc::new(FulltextIndex::new(
        s.db.module_writer("RET").unwrap(),
        s.db.read_view(),
        s.sources.clone(),
        s.registrar.services.memory.clone(),
        Arc::new(|_| true),
        Arc::new(|_| true),
    ));
    for (idx, reference) in [consented.clone(), unconsented.clone()]
        .into_iter()
        .enumerate()
    {
        lexical
            .upsert(IndexRequest {
                operation: RunId::new(),
                document_key: format!("doc-{idx}"),
                reference,
                project: None,
                catalog_ids: vec![],
                use_scope: UseScope::LongTerm,
                processing_epochs: epochs(),
            })
            .unwrap();
    }

    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    let question_text = "星海三期核心预算是什么？";
    let question = input(&s, question_text, scope.clone(), "root-context-question");
    let canonical = Arc::new(CanonicalLinks::new(
        s.db.module_writer("ING").unwrap(),
        s.db.read_view(),
        s.sources.clone(),
        DuplicateDetector::new(s.sources.clone(), Arc::new(|_| true)),
        Arc::new(|_| true),
    ));
    let tasks = Arc::new(memoweave_tasks::TaskRepository::new(
        s.db.module_writer("TSK").unwrap(),
        s.db.read_view(),
        s.sources.clone(),
        s.registrar.services.memory.clone(),
        canonical,
        Arc::new(|_| true),
    ));
    let hybrid = Arc::new(HybridSearch::new(
        s.sources.clone(),
        s.registrar.services.memory.clone(),
        tasks,
        s.registrar.services.outcomes.clone(),
        lexical,
        None,
        Arc::new(|_| true),
    ));
    let boot = BootId::new();
    let tracker = Arc::new(ContextTracker::new(
        s.sources.clone(),
        s.registrar.services.memory.clone(),
        Arc::new(move || ContextInstant {
            boot,
            monotonic_ms: 1,
            wall: now(),
        }),
        Arc::new(|_| true),
        Arc::new(|_| true),
    ));
    let read = s.db.read_view();
    let builder = Arc::new(ContextBuilder::new(
        s.sources.clone(),
        s.registrar.services.memory.clone(),
        hybrid,
        tracker,
        Arc::new(move || ContextState {
            epochs: epochs(),
            foreground_generation: 1,
            memory_seq: read
                .query(|c| {
                    c.query_row(
                        "SELECT memory_seq FROM sto_commit_state WHERE singleton=1",
                        [],
                        |r| r.get::<_, i64>(0),
                    )
                })
                .unwrap() as u64,
            now: now(),
        }),
        Arc::new(|_| true),
    ));

    let make_req = || BuildRequest {
        selected_inputs: vec![],
        query: HybridQuery {
            operation_use_scope: None,
            input_use_scope: None,
            lexical: FulltextQuery {
                query: QuerySpec {
                    schema_version: 1,
                    query_id: RunId::new(),
                    revision: 1,
                    text: question_text.into(),
                    event_refs: vec![],
                    project_hint: None,
                    period: None,
                    known_at: None,
                    use_scope: UseScope::LongTerm,
                },
                processing_epochs: epochs(),
                limit: 20,
            },
            valid_at: now(),
            known_at: now(),
            task_ids: vec![],
            object_ids: vec![],
            work_events: vec![],
            relation_hops: 1,
            query_source: None,
            ephemeral_query: false,
        },
        question: question.clone(),
        question_scope: scope.clone(),
        operation_scope: scope.clone(),
        current_context: None,
        rule_context: RuleContext::default(),
        token_budget: 12000,
    };

    // Unfiltered build pulls in BOTH consented and unconsented matching sources,
    // which causes EgressGateway::prepare to reject the whole request.
    let BuildOutcome::Ready(unfiltered_handle) =
        builder.build(make_req(), &ByteBoundCounter, None).unwrap()
    else {
        panic!("expected ready unfiltered package")
    };
    let transport = fixture_transport();
    let unfiltered_call = transport
        .context_call(
            run,
            JobId::new(),
            ContextPurpose::ReadOnlyQuestion,
            builder.clone(),
            unfiltered_handle,
            s.sources.clone(),
        )
        .unwrap();
    assert!(
        unfiltered_call
            .request()
            .sources
            .iter()
            .any(|f| f.resource == consented_resource)
    );
    assert!(
        unfiltered_call
            .request()
            .sources
            .iter()
            .any(|f| f.resource == unconsented_resource)
    );
    let (_, _, gw) = gateway(
        &s,
        dir.path(),
        &transport,
        &unfiltered_call,
        Some(&unconsented_resource),
    );
    assert!(matches!(
        gw.prepare(unfiltered_call.request().clone()),
        Err(EgressError::Revoked)
    ));
    drop(unfiltered_call);

    // Filtered build (matching RootChatService::work_inner) excludes ONLY the
    // unconsented source while preserving the consented 星海三期 document, so
    // EgressGateway::prepare succeeds cleanly!
    let op_scope = scope.clone();
    let BuildOutcome::Ready(filtered_handle) = builder
        .build_with_source_filter(
            make_req(),
            &ByteBoundCounter,
            None,
            Some(&|record| gw.permits_resource(&record.resource, &op_scope, "work_question")),
        )
        .unwrap()
    else {
        panic!("expected ready filtered package")
    };
    let filtered_call = transport
        .context_call(
            run,
            JobId::new(),
            ContextPurpose::ReadOnlyQuestion,
            builder.clone(),
            filtered_handle,
            s.sources.clone(),
        )
        .unwrap();
    assert!(
        filtered_call
            .request()
            .sources
            .iter()
            .any(|f| f.resource == consented_resource),
        "consented document must remain in context"
    );
    assert!(
        !filtered_call
            .request()
            .sources
            .iter()
            .any(|f| f.resource == unconsented_resource),
        "unconsented source must be excluded from context"
    );
    assert!(
        gw.prepare(filtered_call.request().clone()).is_ok(),
        "EgressGateway::prepare must succeed once unconsented candidate is excluded"
    );
}

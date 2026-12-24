//! Actual Root, native parser, RET and Core tool broker; no fake source resolver.
use super::*;
use crate::native_import::SelectedImport;
use memoweave_agent_host::{ToolBroker, ToolError};
use memoweave_ingestion::importers::ImportWorkerClient;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Instant;

fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
}
fn policy(root: &DesktopRoot) -> u64 {
    root.profile.policy().cache_stamp().unwrap().epochs.policy
}
struct Setup {
    root: Arc<DesktopRoot>,
    workspace: PathBuf,
    _temp: tempfile::TempDir,
    session: RunId,
    source: SourceRef,
    revision: RevisionRef,
    broker: Arc<ToolBroker>,
    clock: Instant,
    expected: String,
    import_ms: f64,
}
impl Setup {
    fn open(large: bool) -> Self {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let public =
            workspace.join("data/public/raw/microsoft-PowerToys/doc/specs/FancyZones-DCR.md");
        let raw = std::fs::read(&public).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(&raw)),
            "a28a1abe3cda24c6a1fe75b000561d5f32081aa6cd445f1286b11d486a1b2af3"
        );
        let temp = tempfile::tempdir().unwrap();
        let mut expected = format!(
            "originalscope 原文分页控制 😀 文本证据\n\n{}\n",
            String::from_utf8(raw).unwrap()
        );
        if large {
            expected
                .push_str(&"明确编写的性能扩展：Unicode 😀，不代表真实业务事实。\n".repeat(30000));
        } else {
            expected.push_str(
                &"Explicit pagination padding, not public business evidence.\n".repeat(55),
            );
        }
        expected.push_str(
            "\nAUTHORED TAIL CONTROL: budget 739.25 CNY. 未确认的测试金额，不是用户真实预算。\n",
        );
        let input = temp.path().join("controlled-public.md");
        std::fs::write(&input, &expected).unwrap();
        let parser = Arc::new(
            ImportWorkerClient::open(
                &workspace,
                std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap().into(),
            )
            .unwrap(),
        );
        let root =
            DesktopRoot::open_with_import_runtime(&temp.path().join("profile"), None, Some(parser))
                .unwrap();
        root.configure_pi_connection_runtime(
            &workspace,
            &workspace.join(".tools/agent-node/node.exe"),
        )
        .unwrap();
        let DesktopView::LlmSettings { settings, .. } =
            ask(&root, DesktopAction::GetLlmSettings {}).unwrap()
        else {
            panic!("settings")
        };
        let DesktopView::LlmSettings { settings, .. } = ask(
            &root,
            DesktopAction::SaveLlmSettings { expected_revision: settings.revision, choice: memoweave_model_gateway::llm_settings::LlmChoice { provider: memoweave_model_gateway::llm_settings::LlmProvider::OpenaiCompatible, endpoint: std::env::var("MEMOWEAVE_TEST_LLM_ENDPOINT").unwrap_or_else(|_| "https://qianfan.baidubce.com/v2".into()), model: std::env::var("MEMOWEAVE_TEST_LLM_MODEL").unwrap_or_else(|_| "qianfan-code-latest".into()), route: memoweave_model_gateway::llm_settings::LlmRoute::ExternalHttps, ..Default::default() }, credential: memoweave_model_gateway::llm_settings::CredentialChange::Replace { secret: std::env::var("MEMOWEAVE_TEST_LLM_API_KEY").unwrap_or_else(|_| "explicit-test-api-key".into()) }, secrets: None },
        )
        .unwrap() else {
            panic!("settings")
        };
        assert_eq!(settings.choice.as_ref().unwrap().model, "gpt-6.1-sol");
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: policy(&root),
            },
        )
        .unwrap();
        let selected = root
            .stage_selected_import(SelectedImport::open(&input).unwrap())
            .unwrap();
        let import_started = Instant::now();
        let DesktopView::ImportAdopted { adoption } = ask(
            &root,
            DesktopAction::AdoptImportFile {
                id: selected.id,
                purpose: ImportUse::Background,
                expected_policy: policy(&root),
            },
        )
        .unwrap() else {
            panic!("adoption")
        };
        assert!(adoption.units > 0);
        let import_ms = import_started.elapsed().as_secs_f64() * 1000.0;
        ask(
            &root,
            DesktopAction::SetBuiltinMemoryConsent {
                enabled: true,
                expected_policy: policy(&root),
                expected_model_revision: settings.revision,
            },
        )
        .unwrap();
        let DesktopView::BuiltinSession { session } =
            ask(&root, DesktopAction::OpenBuiltinSession {}).unwrap()
        else {
            panic!("session")
        };
        let broker = root.pi.broker_for_test(session.id).unwrap();
        Self {
            root,
            workspace,
            _temp: temp,
            session: session.id,
            source: adoption.source,
            revision: adoption.revision,
            broker,
            clock: Instant::now(),
            expected,
            import_ms,
        }
    }
    fn tick(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64
    }
    fn call(&self, name: &str, args: Value) -> Result<Value, ToolError> {
        let p = self
            .broker
            .prepare(self.session, RunId::new(), name, args, self.tick())?;
        assert!(!p.needs_approval);
        self.broker
            .execute(self.session, p.ticket, self.tick(), &|| false)
    }
    fn search(&self) -> (Value, String) {
        let hits = self
            .call("memory_search", json!({"query":"originalscope"}))
            .unwrap();
        assert!(!hits["hits"].as_array().unwrap().is_empty());
        assert!(!hits.to_string().contains("739.25"));
        let token = hits["hits"][0]["source_token"]
            .as_str()
            .unwrap()
            .to_string();
        (hits, token)
    }
    fn page(&self, token: &str, unit: u64, start: u64, max: u64) -> Result<Value, ToolError> {
        self.call(
            "read_memory_source",
            json!({"source_token":token,"unit_index":unit,"start_char":start,"max_chars":max}),
        )
    }
    fn record(&self, name: &str, value: Value) {
        let out = self.workspace.join("artifacts/agent/original-reader");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join(name), serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    }
}

#[test]
#[ignore = "actual default Root/local AppContainer parser/RET/current Codex metadata; no inference"]
fn actual_original_source_paging_and_scope_failures() {
    let setup = Setup::open(false);
    let (hits, token) = setup.search();
    assert_eq!(
        setup
            .page(&RunId::new().to_string(), 0, 0, 100)
            .unwrap_err(),
        ToolError::Denied
    );
    for bad in [
        json!({"source_token":token,"unit_index":0,"start_char":0,"max_chars":4097}),
        json!({"source_token":token,"unit_index":0,"start_char":0,"max_chars":10,"path":"C:/unselected"}),
    ] {
        assert_eq!(
            setup.call("read_memory_source", bad).unwrap_err(),
            ToolError::Invalid
        );
    }
    let DesktopView::BuiltinSession { session: other } =
        ask(&setup.root, DesktopAction::OpenBuiltinSession {}).unwrap()
    else {
        panic!("session")
    };
    let foreign = setup.root.pi.broker_for_test(other.id).unwrap();
    assert!(
        foreign
            .prepare(
                other.id,
                RunId::new(),
                "read_memory_source",
                json!({"source_token":token,"unit_index":0,"start_char":0,"max_chars":100}),
                0
            )
            .is_err()
    );
    ask(
        &setup.root,
        DesktopAction::CloseBuiltinSession { session: other.id },
    )
    .unwrap();
    let mut cursor = (0, 0);
    let mut text = String::new();
    let mut pages = vec![];
    let mut ids = std::collections::BTreeSet::new();
    loop {
        let page = setup
            .page(
                &token,
                cursor.0,
                cursor.1,
                if pages.is_empty() { 37 } else { 4096 },
            )
            .unwrap();
        for slice in page["slices"].as_array().unwrap() {
            let reference: EvidenceRef =
                serde_json::from_value(slice["reference"].clone()).unwrap();
            let quote = slice["quote"].as_str().unwrap();
            assert_eq!(
                setup
                    .root
                    .modules
                    .sources
                    .resolve(&reference, &UseScope::LongTerm)
                    .unwrap()
                    .exact_text
                    .as_deref(),
                Some(quote)
            );
            assert!(ids.insert(crate::pi_originals::citation_id(&reference)));
            text.push_str(quote);
        }
        let next = page["next"].clone();
        pages.push(page);
        if next.is_null() {
            break;
        }
        cursor = (
            next["unit_index"].as_u64().unwrap(),
            next["start_char"].as_u64().unwrap(),
        );
        assert!(pages.len() < 30);
    }
    assert!(text.contains("739.25"));
    assert!(text.contains('😀'));
    assert!(text.contains("FancyZones"));
    assert!(pages.len() > 2);
    let view = setup
        .root
        .modules
        .sources
        .view(&setup.source, &UseScope::LongTerm)
        .unwrap();
    assert_eq!(
        text,
        view.units
            .iter()
            .map(|u| u.text.as_str())
            .collect::<String>()
    );
    let mut costs = vec![];
    for _ in 0..30 {
        let t = Instant::now();
        setup.page(&token, 0, 0, 4096).unwrap();
        costs.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    costs.sort_by(f64::total_cmp);
    let mut corrected = view;
    corrected.units[0]
        .text
        .push_str("\nExplicit authored revision control.\n");
    assert!(
        setup
            .root
            .modules
            .sources
            .publish_representation(&setup.source, &setup.revision, corrected.clone(), false)
            .is_err()
    );
    // Explicit native fixture producer, not a production permission bypass.
    // Reads, retrieval and tool authority continue through the actual Root.
    let revision_control = SourceStore::new(
        setup.root.profile.storage().module_writer("ING").unwrap(),
        setup.root.profile.storage().read_view(),
        Arc::new(setup.root.profile.blobs().unwrap()),
        Arc::new(|_, _| true),
    );
    revision_control
        .publish_representation(&setup.source, &setup.revision, corrected, false)
        .unwrap();
    assert!(setup.page(&token, 0, 0, 10).is_err());
    let withdrawal = Setup::open(false);
    let (_, new_token) = withdrawal.search();
    let DesktopView::LlmSettings { settings, .. } =
        ask(&withdrawal.root, DesktopAction::GetLlmSettings {}).unwrap()
    else {
        panic!("settings")
    };
    ask(
        &withdrawal.root,
        DesktopAction::SetBuiltinMemoryConsent {
            enabled: false,
            expected_policy: policy(&withdrawal.root),
            expected_model_revision: settings.revision,
        },
    )
    .unwrap();
    assert!(withdrawal.page(&new_token, 0, 0, 100).is_err());
    setup.record("native.json",json!({"actual_default_root":true,"actual_local_parser_and_RET":true,"actual_model_requests":0,"revision_mutation_is_explicit_native_fixture_producer":true,"default_unbound_publish_denied":true,"public_source_sha256":"a28a1abe3cda24c6a1fe75b000561d5f32081aa6cd445f1286b11d486a1b2af3","authored_prefix_padding_and_tail":true,"hits":hits,"pages":pages,"literal_tail_verified":true,"unicode_and_locator_roundtrip":true,"forged_extra_path_foreign_revision_and_withdrawal_denied":true,"distinct_citation_ids":ids.len(),"read_samples":30,"read_p50_ms":costs[14],"read_p95_ms":costs[28],"complete":true}));
}

#[test]
#[ignore = "actual default Root/local parser/RET, authored large Unicode performance expansion; no inference"]
fn actual_large_original_reader_performance() {
    let setup = Setup::open(true);
    let (_, token) = setup.search();
    let view = setup
        .root
        .modules
        .sources
        .view(&setup.source, &UseScope::LongTerm)
        .unwrap();
    let parsed_chars = view
        .units
        .iter()
        .map(|u| u.text.chars().count())
        .sum::<usize>();
    assert!(parsed_chars > 100000);
    let mut times = vec![];
    assert_eq!(view.units.len(), 1, "single-unit performance input");
    let positions = [0, parsed_chars / 2, parsed_chars.saturating_sub(4096)];
    for sample in 0..30 {
        let at = Instant::now();
        let start = positions[sample % positions.len()];
        let p = setup.page(&token, 0, start as u64, 4096).unwrap();
        let page_ms = at.elapsed().as_secs_f64() * 1000.0;
        let literal = view.units[0]
            .text
            .chars()
            .skip(start)
            .take(4096)
            .collect::<String>();
        assert_eq!(p["slices"][0]["quote"].as_str(), Some(literal.as_str()));
        if sample % positions.len() == 2 {
            assert!(p["next"].is_null());
            assert!(literal.contains("739.25"));
        }
        times.push(page_ms);
    }
    times.sort_by(f64::total_cmp);
    setup.record("large-performance.json",json!({"actual_default_root":true,"actual_local_parser_and_RET":true,"actual_model_requests":0,"authored_performance_expansion_of_public_work_document":true,"input_bytes":setup.expected.len(),"parsed_chars":parsed_chars,"source_units":view.units.len(),"gaps":view.gaps,"page_chars":4096,"samples":30,"sample_positions":positions,"samples_per_position":10,"literal_tail_verified":true,"native_import_ms":setup.import_ms,"p50_ms":times[14],"p95_ms":times[28],"max_ms":times[29],"full_view_decoded_per_page":true,"complete":true}));
}

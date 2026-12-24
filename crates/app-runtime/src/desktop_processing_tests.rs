//! Actual Root, public import, actual configured Sol, and a bounded native hold.
use super::*;
use crate::native_batch::FrozenBatch;
use memoweave_ingestion::{
    batch_jobs::BatchItemState,
    importers::{ImportProgress, ImportWorkerClient},
};
use serde_json::json;
use std::{
    sync::{
        Condvar,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Instant,
};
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
fn view(root: &DesktopRoot, id: RunId) -> BuiltinSession {
    let DesktopView::BuiltinSession { session } =
        ask(root, DesktopAction::GetBuiltinSession { session: id }).unwrap()
    else {
        panic!("session")
    };
    session
}
fn until<T>(mut f: impl FnMut() -> Option<T>) -> T {
    let at = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(
            at.elapsed() < Duration::from_secs(150),
            "bounded real processing test"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}
struct Release(Arc<(Mutex<bool>, Condvar)>);
impl Release {
    fn release(&self) {
        *self.0.0.lock().unwrap() = true;
        self.0.1.notify_all();
    }
}
impl Drop for Release {
    fn drop(&mut self) {
        self.release();
    }
}
fn offered(root: &DesktopRoot, id: RunId) -> BuiltinRelatedProcessing {
    until(|| {
        let s = view(root, id);
        if !s.busy {
            panic!("request ended before processing choice: {:?}", s.turns)
        }
        s.related_processing
            .filter(|p| p.phase == "choose")
            .map(|p| *p)
    })
}
fn question(root: &DesktopRoot, id: RunId, text: &str) {
    ask(
        root,
        DesktopAction::SendBuiltinMessage {
            session: id,
            text: text.into(),
        },
    )
    .unwrap();
}
#[test]
#[ignore = "real default Root/AppContainer parser held before publication, actual gpt-6.1-sol, real 65-second native wait; no natural-latency claim"]
fn actual_processing_choices_wait_continue_cancel_and_scope() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let public = workspace.join("data/public/raw/microsoft-PowerToys/doc/specs/FancyZones-DCR.md");
    let mut text = std::fs::read_to_string(&public).unwrap();
    text.push_str(&"Explicitly authored pagination control; not business evidence.\n".repeat(95));
    text.push_str("\nAUTHORED TAIL CONTROL: 849.36 CNY. 未确认的软件验证数据，不是实际预算。\n");
    let input = temp.path().join("FancyZones布局需求.md");
    std::fs::write(&input, text).unwrap();
    let signal = Arc::new((Mutex::new(false), Condvar::new()));
    let release = Release(signal.clone());
    let held = signal.clone();
    let sent = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let monitor = Arc::new(move |progress| {
        if sent.swap(true, Ordering::AcqRel) {
            return;
        }
        let ImportProgress::WorkerReady {
            broker_pid,
            worker_pid,
        } = progress;
        tx.send((broker_pid, worker_pid)).unwrap();
        let (lock, changed) = &*held;
        let mut done = lock.lock().unwrap();
        let at = Instant::now();
        while !*done && at.elapsed() < Duration::from_secs(240) {
            done = changed
                .wait_timeout(done, Duration::from_millis(200))
                .unwrap()
                .0;
        }
    });
    let parser = Arc::new(
        ImportWorkerClient::open(
            &workspace,
            std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap().into(),
        )
        .unwrap(),
    );
    let root = DesktopRoot::open_with_import_monitor(
        &temp.path().join("profile"),
        None,
        Some(parser),
        monitor,
    )
    .unwrap();
    root.configure_pi_connection_runtime(&workspace, &workspace.join(".tools/agent-node/node.exe"))
        .unwrap();
    let DesktopView::LlmSettings { settings, .. } =
        ask(&root, DesktopAction::GetLlmSettings {}).unwrap()
    else {
        panic!("llm")
    };
    let DesktopView::LlmSettings { settings, .. } = ask(
        &root,
        DesktopAction::SaveLlmSettings { expected_revision: settings.revision, choice: memoweave_model_gateway::llm_settings::LlmChoice { provider: memoweave_model_gateway::llm_settings::LlmProvider::OpenaiCompatible, endpoint: std::env::var("MEMOWEAVE_TEST_LLM_ENDPOINT").unwrap_or_else(|_| "https://qianfan.baidubce.com/v2".into()), model: std::env::var("MEMOWEAVE_TEST_LLM_MODEL").unwrap_or_else(|_| "qianfan-code-latest".into()), route: memoweave_model_gateway::llm_settings::LlmRoute::ExternalHttps, ..Default::default() }, credential: memoweave_model_gateway::llm_settings::CredentialChange::Replace { secret: std::env::var("MEMOWEAVE_TEST_LLM_API_KEY").unwrap_or_else(|_| "explicit-test-api-key".into()) }, secrets: None },
    )
    .unwrap() else {
        panic!("codex")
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
    ask(
        &root,
        DesktopAction::SetBuiltinMemoryConsent {
            enabled: true,
            expected_policy: policy(&root),
            expected_model_revision: settings.revision,
        },
    )
    .unwrap();
    let mut inputs = vec![input];
    for n in 0..32 {
        let load = temp.path().join(format!("load_{n:02}.md"));
        std::fs::write(
            &load,
            format!("Explicit software-test load {n}; not business facts.\n"),
        )
        .unwrap();
        inputs.push(load);
    }
    let frozen = root
        .stage_selected_batch(FrozenBatch::from_files(&inputs).unwrap())
        .unwrap();
    let DesktopView::ImportBatchProgress { batch } = ask(
        &root,
        DesktopAction::AdoptImportBatch {
            batch: frozen.id,
            purpose: ImportUse::Background,
            expected_policy: policy(&root),
        },
    )
    .unwrap() else {
        panic!("batch")
    };
    let pids = rx.recv_timeout(Duration::from_secs(20)).unwrap();
    assert!(pids.0 > 0 && pids.1 > 0);
    let DesktopView::BuiltinSession { session } =
        ask(&root, DesktopAction::OpenBuiltinSession {}).unwrap()
    else {
        panic!("session")
    };
    let id = session.id;
    let prompt = "请核对正在导入的窗口分区工具需求说明末尾的验证金额。必须读取真实原文，未读取到时清楚说明缺口，不要猜测。标注为未确认的软件验证数据。";
    question(&root, id, prompt);
    let first = offered(&root, id);
    assert!(!first.relation_uncertain);
    assert_eq!(first.items.len(), 1);
    assert!(
        first.incomplete,
        "candidate cap must be visible, after authorization"
    );
    assert!(first.items[0].label.contains("FancyZones"));
    assert!(!root.pi.main_process_for_test(id).unwrap());
    assert!(
        ask(
            &root,
            DesktopAction::ChooseRelatedProcessing {
                session: id,
                ticket: RunId::new(),
                decision: ProcessingDecision::Wait
            }
        )
        .is_err()
    );
    let DesktopView::BuiltinSession { session: other } =
        ask(&root, DesktopAction::OpenBuiltinSession {}).unwrap()
    else {
        panic!("other")
    };
    assert!(
        ask(
            &root,
            DesktopAction::ChooseRelatedProcessing {
                session: other.id,
                ticket: first.ticket,
                decision: ProcessingDecision::Wait
            }
        )
        .is_err()
    );
    ask(
        &root,
        DesktopAction::CloseBuiltinSession { session: other.id },
    )
    .unwrap();
    ask(
        &root,
        DesktopAction::ChooseRelatedProcessing {
            session: id,
            ticket: first.ticket,
            decision: ProcessingDecision::ContinueCurrent,
        },
    )
    .unwrap();
    let continued = until(|| {
        let s = view(&root, id);
        (!s.busy).then_some(s)
    });
    let turn = continued.turns.last().unwrap();
    assert_eq!(turn.state, "completed");
    assert!(!turn.answer.contains("849.36"));
    assert!(
        !turn
            .answer
            .as_bytes()
            .windows(4)
            .any(|w| w[0].is_ascii_digit()
                && w[1] == b'.'
                && w[2].is_ascii_digit()
                && w[3].is_ascii_digit()),
        "unread money must not be guessed: {}",
        turn.answer
    );
    assert!(turn.citations.is_empty());
    assert!(!root.imports.batch(batch.id).unwrap().cancelled);
    question(&root, id, prompt);
    let second = offered(&root, id);
    assert!(!second.relation_uncertain);
    ask(
        &root,
        DesktopAction::ChooseRelatedProcessing {
            session: id,
            ticket: second.ticket,
            decision: ProcessingDecision::CancelRequest,
        },
    )
    .unwrap();
    let cancelled = until(|| {
        let s = view(&root, id);
        (!s.busy).then_some(s)
    });
    assert_eq!(cancelled.turns.last().unwrap().state, "cancelled");
    assert!(!root.imports.batch(batch.id).unwrap().cancelled);
    question(&root, id, prompt);
    let third = offered(&root, id);
    assert!(!third.relation_uncertain);
    ask(
        &root,
        DesktopAction::ChooseRelatedProcessing {
            session: id,
            ticket: third.ticket,
            decision: ProcessingDecision::Wait,
        },
    )
    .unwrap();
    let mut ordinary_checked = false;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(65) {
        let s = view(&root, id);
        assert!(s.busy);
        assert_eq!(s.related_processing.unwrap().phase, "waiting");
        assert!(!root.pi.main_process_for_test(id).unwrap());
        assert_eq!(
            root.imports.batch(batch.id).unwrap().items[0].state,
            BatchItemState::Running
        );
        if !ordinary_checked {
            let DesktopView::BuiltinSession { session: ordinary } =
                ask(&root, DesktopAction::OpenBuiltinSession {}).unwrap()
            else {
                panic!("ordinary")
            };
            question(
                &root,
                ordinary.id,
                "请用一句话解释水循环，不需要查询个人资料。",
            );
            let answer = until(|| {
                let s = view(&root, ordinary.id);
                assert!(
                    s.related_processing.is_none(),
                    "general chat must not wait for unrelated imports"
                );
                (!s.busy).then_some(s)
            });
            assert_eq!(answer.turns.last().unwrap().state, "completed");
            assert!(!root.pi.processing_disclosure_for_test(ordinary.id).unwrap());
            ask(
                &root,
                DesktopAction::CloseBuiltinSession {
                    session: ordinary.id,
                },
            )
            .unwrap();
            ordinary_checked = true;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    let actual_wait_ms = start.elapsed().as_secs_f64() * 1000.;
    release.release();
    let answered = until(|| {
        let s = view(&root, id);
        (!s.busy).then_some(s)
    });
    let turn = answered.turns.last().unwrap();
    assert_eq!(turn.state, "completed", "{:?}", turn);
    assert!(turn.answer.contains("849.36"));
    assert!(turn.citations.iter().any(|c| c.text.contains("849.36")));
    assert_eq!(
        root.imports.batch(batch.id).unwrap().items[0].state,
        BatchItemState::Parsed
    );
    root.delete_source(&batch.items[0].source).unwrap();
    let hidden = view(&root, id);
    assert!(hidden.turns.is_empty());
    assert!(hidden.related_processing.is_none());
    assert!(hidden.context_cleared);
    let report = json!({"actual_default_root":true,"actual_appcontainer_parser":true,"configured_model":"gpt-6.1-sol","native_worker_ready_pids_observed":pids,"controlled_native_hold_not_a_natural_latency_benchmark":true,"continue_turn":continued.turns.last(),"cancel_turn":cancelled.turns.last(),"wait_turn":turn,"actual_native_wait_ms":actual_wait_ms,"main_process_absent_during_wait":true,"ordinary_chat_without_processing_metadata_disclosure":ordinary_checked,"deleting_source_clears_old_metadata_and_answer":true,"background_import_not_cancelled_by_question_cancel":true,"forged_and_foreign_tickets_denied":true,"MVP_complete":false});
    std::fs::create_dir_all(workspace.join("artifacts/uiw")).unwrap();
    std::fs::write(
        workspace.join("artifacts/uiw/processing-core.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
}

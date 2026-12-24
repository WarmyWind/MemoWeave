//! A real active parser holds the native serial lease; selection survives retry.
use super::*;
use crate::{native_batch::FrozenBatch, native_import::SelectedImport};
use memoweave_ingestion::importers::{ImportProgress, ImportWorkerClient};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::{
    Condvar,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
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
fn until<T>(mut f: impl FnMut() -> Option<T>) -> T {
    let at = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(at.elapsed() < Duration::from_secs(40));
        std::thread::sleep(Duration::from_millis(50))
    }
}
struct Release(Arc<(Mutex<bool>, Condvar)>);
impl Release {
    fn open(&self) {
        *self.0.0.lock().unwrap() = true;
        self.0.1.notify_all();
    }
}
impl Drop for Release {
    fn drop(&mut self) {
        self.open();
    }
}

#[test]
#[ignore = "Actual Root/parser/native frozen selection and current Codex configuration, no model inference; real contention not a simulated busy reply"]
fn actual_busy_document_retry_keeps_same_selection_consent_and_original_bytes() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let public = std::fs::read(
        workspace.join("data/public/raw/microsoft-PowerToys/doc/specs/FancyZones-DCR.md"),
    )
    .unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(&public)),
        "a28a1abe3cda24c6a1fe75b000561d5f32081aa6cd445f1286b11d486a1b2af3"
    );
    let held = Arc::new((Mutex::new(false), Condvar::new()));
    let release = Release(held.clone());
    let once = AtomicBool::new(false);
    let (tx, rx) = mpsc::channel();
    let monitor = Arc::new(
        move |ImportProgress::WorkerReady {
                  broker_pid,
                  worker_pid,
              }| {
            if once.swap(true, Ordering::AcqRel) {
                return;
            }
            tx.send((broker_pid, worker_pid)).unwrap();
            let (start, changed) = (&held.0, &held.1);
            let mut done = start.lock().unwrap();
            while !*done {
                let result = changed.wait_timeout(done, Duration::from_secs(30)).unwrap();
                done = result.0;
                if result.1.timed_out() {
                    break;
                }
            }
        },
    );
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
        panic!("settings")
    };
    ask(
        &root,
        DesktopAction::SaveLlmSettings { expected_revision: settings.revision, choice: memoweave_model_gateway::llm_settings::LlmChoice { provider: memoweave_model_gateway::llm_settings::LlmProvider::OpenaiCompatible, endpoint: std::env::var("MEMOWEAVE_TEST_LLM_ENDPOINT").unwrap_or_else(|_| "https://qianfan.baidubce.com/v2".into()), model: std::env::var("MEMOWEAVE_TEST_LLM_MODEL").unwrap_or_else(|_| "qianfan-code-latest".into()), route: memoweave_model_gateway::llm_settings::LlmRoute::ExternalHttps, ..Default::default() }, credential: memoweave_model_gateway::llm_settings::CredentialChange::Replace { secret: std::env::var("MEMOWEAVE_TEST_LLM_API_KEY").unwrap_or_else(|_| "explicit-test-api-key".into()) }, secrets: None },
    )
    .unwrap();
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    let load = temp.path().join("background.md");
    std::fs::write(&load, &public).unwrap();
    let batch = root
        .stage_selected_batch(FrozenBatch::from_files(&[load]).unwrap())
        .unwrap();
    ask(
        &root,
        DesktopAction::AdoptImportBatch {
            batch: batch.id,
            purpose: ImportUse::Background,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    let worker = rx.recv_timeout(Duration::from_secs(20)).unwrap();
    let file = temp.path().join("same-selected-input.md");
    let expected = b"Actual frozen-selection retry control, not business evidence: 731.25.\n";
    std::fs::write(&file, expected).unwrap();
    let chosen = root
        .stage_selected_import(SelectedImport::open(&file).unwrap())
        .unwrap();
    let DesktopView::BuiltinSession { session } =
        ask(&root, DesktopAction::OpenBuiltinSession {}).unwrap()
    else {
        panic!("session")
    };
    let DesktopView::BuiltinDocumentSelected {
        policy_revision,
        model_revision,
        requires_external_consent,
        ..
    } = root
        .pi
        .register_document_for_test(session.id, chosen.clone())
        .unwrap()
    else {
        panic!("native selection")
    };
    assert!(requires_external_consent);
    let action = || DesktopAction::AdoptBuiltinDocument {
        session: session.id,
        id: chosen.id,
        expected_policy: policy_revision,
        expected_model_revision: model_revision,
        allow_external: true,
    };
    let busy = ask(&root, action()).unwrap_err();
    assert_eq!(busy.code, "import_busy");
    assert!(
        root.pi
            .session_documents_for_test(session.id)
            .unwrap()
            .is_empty()
    );
    std::fs::write(
        &file,
        "changed on disk after selection, must not replace consented bytes",
    )
    .unwrap();
    release.open();
    let result = until(|| match ask(&root, action()) {
        Ok(v) => Some(v),
        Err(e) if e.code == "import_busy" => None,
        other => panic!("same-ID document retry: {other:?}"),
    });
    let DesktopView::BuiltinSession { session: adopted } = result else {
        panic!("adopt")
    };
    assert_eq!(adopted.documents.len(), 1);
    assert_eq!(adopted.documents[0].id, chosen.id);
    let journal = root.imports.batch(chosen.id).unwrap();
    assert_eq!(journal.items.len(), 1);
    let actual = root
        .modules
        .sources
        .display_raw_bytes(&journal.items[0].source, &UseScope::LongTerm)
        .unwrap();
    assert_eq!(actual, expected);
    assert!(
        ask(&root, action()).is_err(),
        "a consumed selection cannot be replayed"
    );
    let out = workspace.join("artifacts/related-content");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("actual-busy-retry.json"),serde_json::to_vec_pretty(&json!({"actual_default_Root":true,"actual_AppContainer_parser_held":true,"owned_worker":worker,"initial_error":busy.code,"same_selection_id":chosen.id,"same_policy_and_model_consent":true,"original_frozen_sha256":format!("{:x}",Sha256::digest(expected)),"changed_source_file_did_not_replace_frozen_bytes":true,"replay_denied":true,"actual_model_inference_calls":0,"MVP_complete":false})).unwrap()).unwrap();
}

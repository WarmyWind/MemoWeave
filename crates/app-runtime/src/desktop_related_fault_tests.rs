//! Actual AppContainer jobs, owned-process suspension, native 180s deadline and Sol.
use super::*;
use crate::native_batch::FrozenBatch;
use memoweave_ingestion::{
    EvidenceLocator, EvidenceRef,
    batch_jobs::BatchItemState,
    importers::{ImportProgress, ImportWorkerClient},
};
use memoweave_retrieval::related_content::{
    ProcessingEvidence, ProcessingKey, ProcessingState, RelatedContentReader,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    ffi::c_void,
    sync::{
        atomic::{AtomicU8, Ordering},
        mpsc,
    },
    time::Instant,
};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn QueryFullProcessImageNameW(
        handle: *mut c_void,
        flags: u32,
        name: *mut u16,
        len: *mut u32,
    ) -> i32;
}
#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtSuspendProcess(handle: *mut c_void) -> i32;
}
fn suspend_owned_import_worker(pid: u32) {
    // The PID comes only from the trusted host's live WorkerReady transfer.
    // Open the exact live object, verify Python, suspend it and close our handle;
    // the existing native parser owner must terminate it on cancel/deadline.
    unsafe {
        let handle = OpenProcess(0x0800 | 0x1000, 0, pid);
        assert!(!handle.is_null());
        let mut name = [0u16; 32768];
        let mut len = name.len() as u32;
        let inspected = QueryFullProcessImageNameW(handle, 0, name.as_mut_ptr(), &mut len) != 0;
        let python = inspected
            && String::from_utf16_lossy(&name[..len as usize])
                .to_ascii_lowercase()
                .ends_with("python.exe");
        if !python {
            CloseHandle(handle);
            panic!("trusted importer did not identify the owned Python worker")
        }
        let status = NtSuspendProcess(handle);
        CloseHandle(handle);
        assert_eq!(status, 0);
    }
}
fn call(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
}
fn policy(root: &DesktopRoot) -> u64 {
    root.profile.policy().cache_stamp().unwrap().epochs.policy
}
fn until<T>(mut f: impl FnMut() -> Option<T>, seconds: u64) -> T {
    let at = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(at.elapsed() < Duration::from_secs(seconds));
        std::thread::sleep(Duration::from_millis(50))
    }
}
fn view(root: &DesktopRoot, id: RunId) -> BuiltinSession {
    until(
        || match call(root, DesktopAction::GetBuiltinSession { session: id }) {
            Ok(DesktopView::BuiltinSession { session }) => Some(session),
            Err(e) if e.code == "builtin_context_changed" => None,
            other => panic!("session: {other:?}"),
        },
        10,
    )
}
fn session(root: &DesktopRoot) -> RunId {
    let DesktopView::BuiltinSession { session } =
        call(root, DesktopAction::OpenBuiltinSession {}).unwrap()
    else {
        panic!("open")
    };
    session.id
}
fn send(root: &DesktopRoot, id: RunId, text: &str) -> BuiltinSession {
    call(
        root,
        DesktopAction::SendBuiltinMessage {
            session: id,
            text: text.into(),
        },
    )
    .unwrap();
    until(
        || {
            let s = view(root, id);
            (!s.busy).then_some(s)
        },
        160,
    )
}
struct Cleanup {
    root: Arc<DesktopRoot>,
    batches: Vec<RunId>,
}
impl Cleanup {
    fn admit(&mut self, file: &Path) -> RunId {
        let selected = self
            .root
            .stage_selected_batch(FrozenBatch::from_files(&[file.to_path_buf()]).unwrap())
            .unwrap();
        until(||match call(&self.root,DesktopAction::AdoptImportBatch{batch:selected.id,purpose:ImportUse::Background,expected_policy:policy(&self.root)}){Ok(_)=>Some(()),Err(e)if e.code=="import_busy"=>None,other=>panic!("native batch admission: {other:?}")},10);
        self.batches.push(selected.id);
        selected.id
    }
    fn terminal(&self, batch: RunId) -> memoweave_ingestion::batch_jobs::ImportBatch {
        until(
            || {
                let b = self.root.imports.batch(batch).unwrap();
                b.items
                    .iter()
                    .all(|i| {
                        !matches!(
                            i.state,
                            BatchItemState::AwaitingBytes
                                | BatchItemState::Queued
                                | BatchItemState::Running
                        )
                    })
                    .then_some(b)
            },
            240,
        )
    }
}
impl Drop for Cleanup {
    fn drop(&mut self) {
        for batch in &self.batches {
            if self.root.imports.batch(*batch).is_ok_and(|b| {
                b.items.iter().any(|i| {
                    matches!(
                        i.state,
                        BatchItemState::AwaitingBytes
                            | BatchItemState::Queued
                            | BatchItemState::Running
                    )
                })
            }) {
                let _ = call(
                    &self.root,
                    DesktopAction::CancelImportBatch { batch: *batch },
                );
            }
        }
        self.root.pi.invalidate();
    }
}

#[test]
#[ignore = "Real configured gpt-6.1-sol, actual local parser jobs and 180-second native deadline; owned workers are genuinely suspended, not fake-clock performance"]
fn actual_related_failed_cancelled_timeout_jobs_allow_existing_data_without_waiting() {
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
    let suspend = Arc::new(AtomicU8::new(0));
    let mode = suspend.clone();
    let (tx, rx) = mpsc::channel();
    let monitor = Arc::new(
        move |ImportProgress::WorkerReady {
                  broker_pid,
                  worker_pid,
              }| {
            let phase = mode.swap(0, Ordering::AcqRel);
            if phase != 0 {
                suspend_owned_import_worker(worker_pid);
                tx.send((phase, broker_pid, worker_pid)).unwrap();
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
        call(&root, DesktopAction::GetLlmSettings {}).unwrap()
    else {
        panic!("settings")
    };
    let DesktopView::LlmSettings { settings, .. } = call(
        &root,
        DesktopAction::SaveLlmSettings { expected_revision: settings.revision, choice: memoweave_model_gateway::llm_settings::LlmChoice { provider: memoweave_model_gateway::llm_settings::LlmProvider::OpenaiCompatible, endpoint: std::env::var("MEMOWEAVE_TEST_LLM_ENDPOINT").unwrap_or_else(|_| "https://qianfan.baidubce.com/v2".into()), model: std::env::var("MEMOWEAVE_TEST_LLM_MODEL").unwrap_or_else(|_| "qianfan-code-latest".into()), route: memoweave_model_gateway::llm_settings::LlmRoute::ExternalHttps, ..Default::default() }, credential: memoweave_model_gateway::llm_settings::CredentialChange::Replace { secret: std::env::var("MEMOWEAVE_TEST_LLM_API_KEY").unwrap_or_else(|_| "explicit-test-api-key".into()) }, secrets: None },
    )
    .unwrap() else {
        panic!("login")
    };
    assert_eq!(settings.choice.as_ref().unwrap().model, "gpt-6.1-sol");
    call(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    call(
        &root,
        DesktopAction::SetBuiltinMemoryConsent {
            enabled: true,
            expected_policy: policy(&root),
            expected_model_revision: settings.revision,
        },
    )
    .unwrap();
    let mut cleanup = Cleanup {
        root: root.clone(),
        batches: vec![],
    };
    let ready = temp.path().join("FancyZones-已完成说明.md");
    let mut ready_bytes = public.clone();
    ready_bytes
        .extend_from_slice(b"\nREADY SOFTWARE TEST CONTROL: 625.37 CNY; not a real budget.\n");
    std::fs::write(&ready, ready_bytes).unwrap();
    let ready_batch = cleanup.admit(&ready);
    let ready_record = cleanup.terminal(ready_batch);
    assert_eq!(ready_record.items[0].state, BatchItemState::Parsed);
    let cancel = temp.path().join("FancyZones-已取消说明.md");
    let timeout = temp.path().join("FancyZones-超时说明.md");
    for file in [&cancel, &timeout] {
        let mut bytes = public.repeat(32);
        bytes.extend_from_slice(b"\nUNREAD SOFTWARE TEST CONTROL: 888.73; not a real budget.\n");
        std::fs::write(file, bytes).unwrap();
    }
    suspend.store(1, Ordering::Release);
    let cancel_batch = cleanup.admit(&cancel);
    let cancelled_pid = rx.recv_timeout(Duration::from_secs(30)).unwrap();
    assert_eq!(cancelled_pid.0, 1);
    call(
        &root,
        DesktopAction::CancelImportBatch {
            batch: cancel_batch,
        },
    )
    .unwrap();
    let cancelled = cleanup.terminal(cancel_batch);
    assert_eq!(cancelled.items[0].state, BatchItemState::Cancelled);
    suspend.store(2, Ordering::Release);
    let deadline = Instant::now();
    let timeout_batch = cleanup.admit(&timeout);
    let timeout_pid = rx.recv_timeout(Duration::from_secs(30)).unwrap();
    assert_eq!(timeout_pid.0, 2);
    let row = root.imports.batch(timeout_batch).unwrap();
    assert_eq!(row.items[0].state, BatchItemState::Running);
    let ready_source = &ready_record.items[0].source;
    let source = root
        .modules
        .sources
        .view(ready_source, &UseScope::LongTerm)
        .unwrap();
    let unit = &source.units[0];
    let from = unit.text.find("READY SOFTWARE TEST CONTROL").unwrap();
    let evidence = EvidenceRef {
        source: ready_source.clone(),
        source_revision: source.revision.clone(),
        locator: EvidenceLocator::Text {
            unit: unit.unit.clone(),
            start_char: unit.text[..from].chars().count() as u32,
            end_char: unit.text.chars().count() as u32,
        },
    };
    let query = memoweave_retrieval::QuerySpec {
        schema_version: 1,
        query_id: RunId::new(),
        revision: 1,
        text: "核对本次 FancyZones 资料".into(),
        event_refs: vec![],
        project_hint: None,
        period: None,
        known_at: None,
        use_scope: UseScope::LongTerm,
    };
    let reader = RelatedContentReader::new(
        root.modules.sources.clone(),
        root.modules.memory.clone(),
        root.modules.tasks.clone(),
    );
    let states = vec![
        ProcessingEvidence {
            key: ProcessingKey {
                batch: ready_batch,
                item: ready_record.items[0].id,
            },
            source: ready_source.clone(),
            source_revision: Some(source.revision),
            state: ProcessingState::Completed,
            phase: "reading".into(),
        },
        ProcessingEvidence {
            key: ProcessingKey {
                batch: timeout_batch,
                item: row.items[0].id,
            },
            source: row.items[0].source.clone(),
            source_revision: None,
            state: ProcessingState::from_native(row.items[0].state, false, false, None).0,
            phase: "reading".into(),
        },
    ];
    let mixed = reader
        .snapshot(&query, &[evidence], &[], &states, false)
        .unwrap();
    assert_eq!(mixed.ready.len(), 1);
    assert_eq!(mixed.processing.len(), 1);
    assert!(!mixed.automatic_wait);
    let ordinary_id = session(&root);
    let ordinary = send(
        &root,
        ordinary_id,
        "不读取个人资料，也不核对后台文件，只回复：普通会话无需等待。",
    );
    assert_eq!(ordinary.turns.last().unwrap().state, "completed");
    assert!(ordinary.turns.last().unwrap().answer.contains("无需等待"));
    assert!(ordinary.related_processing.is_none());
    let timed_out = cleanup.terminal(timeout_batch);
    let actual_deadline_ms = deadline.elapsed().as_secs_f64() * 1000.;
    assert!(actual_deadline_ms >= 170000.);
    assert_eq!(timed_out.items[0].state, BatchItemState::Failed);
    let bad = temp.path().join("FancyZones-损坏说明.pdf");
    std::fs::write(
        &bad,
        b"%PDF-1.7\nNot a valid public test document. UNREAD CONTROL 888.73\n%%EOF",
    )
    .unwrap();
    let bad_batch = cleanup.admit(&bad);
    let failed = cleanup.terminal(bad_batch);
    assert_eq!(failed.items[0].state, BatchItemState::Failed);
    let work_id = session(&root);
    let answered = send(
        &root,
        work_id,
        "请只读核对当前导入的 FancyZones-已完成说明.md、FancyZones-已取消说明.md、FancyZones-超时说明.md 和 FancyZones-损坏说明.pdf。给出成功读取说明末尾的软件测试控制值及真实引用；其余逐份说明实际处理缺口，未读到就明确不能核对，不能猜测金额。不保存文件、不操作应用。",
    );
    let turn = answered.turns.last().unwrap();
    assert_eq!(turn.state, "completed", "{turn:?}");
    assert!(turn.answer.contains("625.37"));
    assert!(!turn.answer.contains("888.73"));
    assert!(!turn.citations.is_empty());
    assert!(answered.artifacts.is_empty());
    let related = answered.related_processing.as_ref().unwrap();
    assert_eq!(related.phase, "continuing");
    assert!(!related.gaps.is_empty());
    assert_eq!(related.items.len(), 3);
    assert!(related.items.iter().all(|i| !i.ready && !i.can_wait));
    let out = workspace.join("artifacts/related-content");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("actual-faults.json"),serde_json::to_vec_pretty(&json!({"actual_default_Root":true,"actual_AppContainer_jobs":true,"actual_configured_model":"gpt-6.1-sol","worker_suspension_is_owned_OS_fault_not_a_natural_performance_run":true,"suspended_workers":[cancelled_pid,timeout_pid],"actual_native_deadline_ms":actual_deadline_ms,"mixed_ready_running_snapshot":mixed,"cancelled_batch":cancelled,"timed_out_batch":timed_out,"failed_batch":failed,"ordinary_turn":ordinary.turns.last(),"work_turn":turn,"related":related,"exports_created":0,"MVP_complete":false})).unwrap()).unwrap();
}

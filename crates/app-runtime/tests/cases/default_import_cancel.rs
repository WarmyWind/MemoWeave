use super::*;
use memoweave_ingestion::{SourceRecord, importers::*};
use std::{
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
};
pub(super) struct Observed(isize);
#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
    fn WaitForSingleObject(handle: isize, millis: u32) -> u32;
    fn CloseHandle(handle: isize) -> i32;
}
impl Observed {
    pub(super) fn open(pid: u32) -> Self {
        let h = unsafe { OpenProcess(0x00100000, 0, pid) };
        assert_ne!(h, 0);
        Self(h)
    }
    pub(super) fn exited(&self) -> bool {
        unsafe { WaitForSingleObject(self.0, 0) == 0 }
    }
}
impl Drop for Observed {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
#[test]
#[ignore = "actual default Root, DPAPI, SQLCipher and Imports processes"]
fn default_memory_revocation_and_explicit_stop_wait_for_actual_native_parser_without_publishing_late_text()
 {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let client = Arc::new(ImportWorkerClient::open(&workspace, python).unwrap());
    let inventory: serde_json::Value = serde_json::from_slice(
        &std::fs::read(workspace.join("evals/fixtures/public/inventory-all.json")).unwrap(),
    )
    .unwrap();
    let doc = inventory["assets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["kind"] == "document" && a["relative_path"].as_str().unwrap().ends_with(".md"))
        .unwrap();
    let input = workspace
        .join("data/public/raw")
        .join(doc["relative_path"].as_str().unwrap());
    let mut rows = vec![];
    for revoke in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let (ready, rx) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let wait = Mutex::new(wait);
        let root = DesktopRoot::open_with_import_monitor(
            temp.path(),
            None,
            Some(client.clone()),
            Arc::new(move |p| {
                ready.send(p).unwrap();
                wait.lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap();
            }),
        )
        .unwrap();
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: revision(&root),
            },
        )
        .unwrap();
        let file = SelectedImport::open(&input).unwrap();
        assert_eq!(file.sha256(), doc["sha256"].as_str().unwrap());
        let selected = root.stage_selected_import(file).unwrap();
        let owner = root.clone();
        let expected_policy = revision(&root);
        let worker = std::thread::spawn(move || {
            ask(
                &owner,
                DesktopAction::AdoptImportFile {
                    id: selected.id,
                    purpose: ImportUse::Background,
                    expected_policy,
                },
            )
        });
        let ImportProgress::WorkerReady {
            broker_pid,
            worker_pid,
        } = rx.recv_timeout(Duration::from_secs(30)).unwrap();
        let broker = Observed::open(broker_pid);
        let parser = Observed::open(worker_pid);
        assert!(!parser.exited());
        assert_eq!(root.work_registry().active_count().unwrap(), 1);
        let start = Instant::now();
        if revoke {
            let DesktopView::MemorySettings { settings } = ask(
                &root,
                DesktopAction::SetMemorySettings {
                    enabled: false,
                    expected_policy: revision(&root),
                },
            )
            .unwrap() else {
                panic!("wrong view")
            };
            assert!(!settings.enabled);
            assert!(settings.cleanup_pending);
            assert!(
                !root
                    .profile()
                    .memory_allowed(memoweave_policy::Stage::QueryDisplay)
            );
        } else {
            ask(&root, DesktopAction::CancelImportFile { id: selected.id }).unwrap();
        }
        release.send(()).unwrap();
        assert!(worker.join().unwrap().is_err());
        let stopped_ms = start.elapsed().as_secs_f64() * 1000.0;
        assert!(broker.exited());
        assert!(parser.exited());
        assert_eq!(root.work_registry().active_count().unwrap(), 0);
        let DesktopView::Notifications { snapshot } =
            ask(&root, DesktopAction::GetNotifications {}).unwrap()
        else {
            panic!("wrong view")
        };
        let notice = snapshot
            .items
            .iter()
            .find(|n| n.task == selected.id)
            .unwrap();
        assert_eq!(notice.state, memoweave_notifications::State::Cancelled);
        let record = root
            .profile()
            .storage()
            .read_view()
            .query(|c| {
                c.query_row("SELECT current_json FROM ing_sources", [], |r| {
                    r.get::<_, String>(0)
                })
            })
            .unwrap();
        let record: SourceRecord = serde_json::from_str(&record).unwrap();
        assert_eq!(record.revision.number, 1);
        let state = root
            .profile()
            .storage()
            .read_view()
            .query(|c| c.query_row("SELECT state FROM sto_jobs", [], |r| r.get::<_, String>(0)))
            .unwrap();
        assert_eq!(state, "cancelled");
        assert!(root.delete_source(&record.source).unwrap().local_complete);
        rows.push(serde_json::json!({"action":if revoke{"memory_revoke"}else{"explicit_stop"},"worker_was_ready":true,"broker_and_worker_exited_at_join":true,"source_revisions":1,"job_state":state,"notice":notice,"stop_and_join_ms":stopped_ms,"selected_source_deleted_after_join":true}));
    }
    let result = serde_json::json!({"kind":"actual-default-root-native-import-cancellation","rows":rows,"limits":"Permission change includes intentional 500 ms pending wait while trusted observer blocks progress. It is not a normal worker cancellation latency SLA."});
    std::fs::write(
        workspace.join("artifacts/import/desktop-import-cancel.json"),
        serde_json::to_vec_pretty(&result).unwrap(),
    )
    .unwrap();
    println!("DEFAULT_IMPORT_CANCEL {}", result);
}

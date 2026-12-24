//! Real parser cancellation and waited process handles, not PID-based kills.
use super::*;
use memoweave_app_runtime::work_registry::*;
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};
#[cfg(windows)]
struct ObservedProcess(isize);
#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
    fn WaitForSingleObject(handle: isize, millis: u32) -> u32;
    fn CloseHandle(handle: isize) -> i32;
    fn GetCurrentProcess() -> isize;
    fn GetProcessHandleCount(process: isize, count: *mut u32) -> i32;
}
#[cfg(windows)]
impl ObservedProcess {
    fn open(pid: u32) -> Self {
        let h = unsafe { OpenProcess(0x00100000, 0, pid) };
        assert_ne!(h, 0, "observe own ready process");
        Self(h)
    }
    fn exited(&self) -> bool {
        unsafe { WaitForSingleObject(self.0, 0) == 0 }
    }
}
#[cfg(windows)]
impl Drop for ObservedProcess {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}
#[test]
#[cfg(windows)]
#[ignore = "independent SQLCipher profile handle control, no native parser"]
fn storage_profile_handle_control_without_native_imports() {
    let mut before = 0;
    assert_ne!(
        unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut before) },
        0
    );
    for _ in 0..20 {
        let setup = Setup::new();
        let source = setup.source(
            b"controlled storage profile",
            SourceKind::ImportedDocument,
            "text/markdown",
        );
        let lease = setup.lease(&source, 2, "controlled-parser-identity");
        setup.jobs.cancel(lease.job_id).unwrap();
        setup.jobs.acknowledge_cancel(&lease).unwrap();
    }
    let mut after = 0;
    assert_ne!(
        unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut after) },
        0
    );
    println!(
        "ROOT_PROFILE_HANDLE_CONTROL {}",
        serde_json::json!({"profiles":20,"own_handles_before":before,"own_handles_after":after,"native_parser_processes":0,"authored_inputs":true})
    );
}
#[test]
#[cfg(windows)]
#[ignore = "actual pinned AppContainer parser and public work document"]
fn actual_registered_import_is_cancelled_and_both_owned_processes_exit_before_join_ack() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let client = Arc::new(ImportWorkerClient::open(&root, python).unwrap());
    let inventory: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("evals/fixtures/public/inventory-all.json")).unwrap(),
    )
    .unwrap();
    let doc = inventory["assets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["kind"] == "document")
        .unwrap();
    let bytes = std::fs::read(
        root.join("data/public/raw")
            .join(doc["relative_path"].as_str().unwrap()),
    )
    .unwrap();
    assert_eq!(format!("{:x}", Sha256::digest(&bytes)), doc["sha256"]);
    let registry = RootWorkRegistry::new(4).unwrap();
    let setup = Setup::new();
    let mut reports = vec![];
    let mut handles_before = 0;
    assert_ne!(
        unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut handles_before) },
        0
    );
    for round in 0..20 {
        let bytes = bytes.clone();
        let client = client.clone();
        let source = setup.source(&bytes, SourceKind::ImportedDocument, "text/markdown");
        let lease = setup.lease(&source, 2, client.identity());
        let parser_identity = client.identity().to_string();
        let job_id = lease.job_id;
        let work = registry.clone();
        let sources = setup.sources.clone();
        let jobs = setup.jobs.clone();
        let clock = setup.clock.clone();
        let policy = setup.policy.clone();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            work.execute(UseScope::LongTerm, Arc::new(|| true), |permit| {
                let live = permit.clone();
                let job = bind_import_job(
                    sources.clone(),
                    jobs.clone(),
                    lease.clone(),
                    UseScope::LongTerm,
                    Arc::new(move |i| {
                        live.is_live()
                            && i.processing_epochs.policy == policy.load(Ordering::Acquire)
                    }),
                    Arc::new(move || clock.load(Ordering::Acquire)),
                    client.identity(),
                )
                .unwrap();
                let result = job.parse_monitored(
                    &client,
                    &bytes,
                    ImportFormat::Markdown,
                    permit.cancellation(),
                    &|progress| {
                        let ImportProgress::WorkerReady {
                            broker_pid,
                            worker_pid,
                        } = progress;
                        ready_tx
                            .send((
                                ObservedProcess::open(broker_pid),
                                ObservedProcess::open(worker_pid),
                            ))
                            .unwrap();
                        release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                    },
                );
                if let Ok(parsed) = result {
                    job.publish(&sources, &parsed).unwrap();
                }
                jobs.acknowledge_cancel(&lease).unwrap();
            })
        });
        let (broker, native) = ready_rx.recv_timeout(Duration::from_secs(30)).unwrap();
        let start = Instant::now();
        assert_eq!(
            registry.cancel_all_and_wait(Duration::ZERO),
            Err(WorkError::Pending)
        );
        assert_eq!(registry.active_count().unwrap(), 1);
        setup.jobs.cancel(job_id).unwrap();
        release_tx.send(()).unwrap();
        registry
            .cancel_all_and_wait(Duration::from_secs(2))
            .unwrap();
        assert_eq!(worker.join().unwrap(), Err(WorkError::Cancelled));
        assert!(broker.exited());
        assert!(native.exited());
        assert_eq!(registry.active_count().unwrap(), 0);
        assert_eq!(
            setup
                .sources
                .current(&source.source, &UseScope::LongTerm)
                .unwrap()
                .revision,
            source.revision
        );
        assert_eq!(
            setup.jobs.inspect(job_id).unwrap().state,
            JobState::Cancelled
        );
        let report = serde_json::json!({"actual_appcontainer_parser":true,"public_document_sha256":source.content_sha256,"parser_identity":parser_identity,"cancel_and_wait_ms":start.elapsed().as_secs_f64()*1000.,"initial_ack_pending":true,"broker_process_handle_signaled":true,"worker_process_handle_signaled":true,"durable_job_cancel_ack":true,"new_source_revision":false,"live_policy_fixture":true});
        reports.push(report);
        println!("ROOT_OWNED_IMPORT_ROUND {round}");
    }
    let mut handles_after = 0;
    assert_ne!(
        unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut handles_after) },
        0
    );
    assert!(
        handles_after <= handles_before + 8,
        "bounded own handles: before={handles_before} after={handles_after}"
    );
    let mut timings = reports
        .iter()
        .map(|r| r["cancel_and_wait_ms"].as_f64().unwrap())
        .collect::<Vec<_>>();
    timings.sort_by(f64::total_cmp);
    let report = serde_json::json!({"rounds":reports,"round_count":20,"cancel_and_wait_p50_ms":timings[9],"cancel_and_wait_p95_ms":timings[18],"own_handles_before":handles_before,"own_handles_after":handles_after,"fixture_authority":true,"real_native_children":true});
    std::fs::create_dir_all(root.join("artifacts/root")).unwrap();
    std::fs::write(
        root.join("artifacts/root/owned-import-cancel.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    println!("ROOT_OWNED_IMPORT {report}");
}

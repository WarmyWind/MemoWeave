use memoweave_domain::*;
use memoweave_job_runtime::*;
use memoweave_storage::*;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};

fn database(path: &std::path::Path) -> Storage {
    let mut registry = MigrationRegistry::default();
    registry
        .register(memoweave_job_runtime::migration())
        .unwrap();
    Storage::open(path, DatabaseKey::from_bytes([4; 32]), &registry).unwrap()
}
fn runtime(db: &Storage, max: u32) -> JobRuntime {
    JobRuntime::new(db.module_writer("STO").unwrap(), db.read_view(), max, 1000).unwrap()
}
fn spec() -> JobSpec {
    JobSpec {
        schema_version: 1,
        kind: "asr".into(),
        source: SourceRef {
            device_id: DeviceId::new(),
            stream_id: StreamId::new(),
            sequence: 1,
        },
        input_revision: RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        },
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        model_identity: "pinned-local-model".into(),
        scope_fingerprint: "a".repeat(64),
        input_hash: "b".repeat(64),
        max_retries: 3,
        retry_mode: RetryMode::TransientSafe,
    }
}
#[test]
fn exact_claim_preserves_other_producers_pending_jobs_and_global_capacity() {
    let tmp = tempfile::tempdir().unwrap();
    let db = database(&tmp.path().join("main.db"));
    let audio = runtime(&db, 2);
    let screen = runtime(&db, 2);
    let a = audio.enqueue(spec(), Priority::Background, 0).unwrap();
    let mut request = spec();
    request.kind = "screen".into();
    let b = screen
        .enqueue(request.clone(), Priority::Background, 0)
        .unwrap();
    assert!(
        screen
            .claim_job(JobId::new(), 0, |_| false)
            .unwrap()
            .is_none()
    );
    assert_eq!(audio.inspect(a).unwrap().state, JobState::Pending);
    let s = screen
        .claim_job(b, 0, |s| s.kind == "screen")
        .unwrap()
        .unwrap();
    assert_eq!(audio.inspect(a).unwrap().state, JobState::Pending);
    let a = audio.claim_job(a, 0, |s| s.kind == "asr").unwrap().unwrap();
    request.source.sequence += 1;
    let c = screen.enqueue(request, Priority::Interactive, 0).unwrap();
    assert!(screen.claim_job(c, 0, |_| true).unwrap().is_none());
    assert_eq!(screen.inspect(c).unwrap().state, JobState::Pending);
    screen
        .complete(&s, json!("actual-screen-owner"), 10, |_| true)
        .unwrap();
    assert!(screen.claim_job(c, 10, |_| false).unwrap().is_none());
    assert_eq!(screen.inspect(c).unwrap().state, JobState::Cancelled);
    assert!(audio.permits(&a, 10, |_| true).unwrap());
    audio
        .complete(&a, json!("actual-audio-owner"), 10, |_| true)
        .unwrap();
}
#[test]
fn read_only_admission_verifies_persisted_spec_boot_cancellation_and_actual_renewed_deadline() {
    let tmp = tempfile::tempdir().unwrap();
    let db = database(&tmp.path().join("main.db"));
    let jobs = runtime(&db, 1);
    jobs.enqueue(spec(), Priority::Interactive, 0).unwrap();
    let lease = jobs.claim(0, |_| true).unwrap().unwrap();
    let seq = db.memory_seq().unwrap();
    assert!(jobs.permits(&lease, 10, |_| true).unwrap());
    assert_eq!(db.memory_seq().unwrap(), seq);
    let mut forged = lease.clone();
    forged.spec.epochs.policy += 1;
    assert!(!jobs.permits(&forged, 10, |_| true).unwrap());
    assert!(
        jobs.complete(&forged, json!("forged refresh"), 10, |_| true)
            .is_err()
    );
    assert!(jobs.renew(&forged, 10, |_| true).is_err());
    assert!(jobs.fail(&forged, "forged_attempt", true, 10).is_err());
    assert_eq!(jobs.inspect(lease.job_id).unwrap().state, JobState::Leased);
    assert!(jobs.inspect(lease.job_id).unwrap().result.is_none());
    forged = lease.clone();
    forged.spec.model_identity.push_str("changed");
    assert!(!jobs.permits(&forged, 10, |_| true).unwrap());
    forged = lease.clone();
    forged.token = RunId::new();
    assert!(!jobs.permits(&forged, 10, |_| true).unwrap());
    assert!(!jobs.permits(&lease, 10, |_| false).unwrap());
    assert!(!jobs.permits(&lease, 1000, |_| true).unwrap());
    assert!(!runtime(&db, 1).permits(&lease, 10, |_| true).unwrap());
    jobs.renew(&lease, 500, |_| true).unwrap();
    assert!(jobs.permits(&lease, 1100, |_| true).unwrap());
    jobs.cancel(lease.job_id).unwrap();
    assert!(!jobs.permits(&lease, 600, |_| true).unwrap());
}

#[test]
#[ignore = "isolated SQLCipher lease read measurement; explicit invocation"]
fn actual_read_only_lease_admission_performance() {
    let tmp = tempfile::tempdir().unwrap();
    let db = database(&tmp.path().join("main.db"));
    let jobs = runtime(&db, 1);
    jobs.enqueue(spec(), Priority::Interactive, 0).unwrap();
    let lease = jobs.claim(0, |_| true).unwrap().unwrap();
    let seq = db.memory_seq().unwrap();
    let mut samples = Vec::new();
    for _ in 0..2000 {
        let at = std::time::Instant::now();
        assert!(jobs.permits(&lease, 10, |_| true).unwrap());
        samples.push(at.elapsed().as_secs_f64() * 1000.0);
    }
    let mut invalid = lease.clone();
    invalid.spec.epochs.policy += 1;
    for _ in 0..200 {
        assert!(!jobs.permits(&invalid, 10, |_| true).unwrap());
    }
    samples.sort_by(f64::total_cmp);
    assert_eq!(db.memory_seq().unwrap(), seq);
    println!(
        "LEASE_ADMISSION_PERF {}",
        json!({"actual_sqlcipher":true,"dataset":"one actual live job repeated; not many-job or full Root throughput","positive_samples":2000,"forged_spec_rejections":200,"p50_ms":samples[999],"p95_ms":samples[1899],"p99_ms":samples[1979],"writes_during_admission":false,"build":"debug","model_called":false})
    );
}
#[test]
fn logical_input_dedup_priority_and_parallel_limit_are_persistent() {
    let tmp = tempfile::tempdir().unwrap();
    let db = database(&tmp.path().join("main.db"));
    let jobs = runtime(&db, 2);
    let input = spec();
    let original = jobs
        .enqueue(input.clone(), Priority::Background, 0)
        .unwrap();
    let mut refreshed = input.clone();
    refreshed.epochs.policy = 2;
    assert_eq!(
        original,
        jobs.enqueue(refreshed, Priority::Background, 1).unwrap()
    );
    for _ in 0..100 {
        jobs.enqueue(spec(), Priority::Background, 0).unwrap();
    }
    let urgent = jobs.enqueue(spec(), Priority::Realtime, 10).unwrap();
    let interactive = jobs.enqueue(spec(), Priority::Interactive, 10).unwrap();
    let first = jobs.claim(10, |_| true).unwrap().unwrap();
    assert_eq!(first.job_id, urgent);
    let second = jobs.claim(10, |_| true).unwrap().unwrap();
    assert_eq!(second.job_id, interactive);
    assert!(jobs.claim(10, |_| true).unwrap().is_none());
    jobs.complete(&first, json!({"output":"valid"}), 20, |_| true)
        .unwrap();
    assert_eq!(jobs.inspect(urgent).unwrap().state, JobState::Succeeded);
    assert!(jobs.claim(20, |_| true).unwrap().is_some());
    assert_eq!(jobs.oldest_unprocessed_age_ms(100).unwrap(), 100);
}

#[test]
fn old_worker_and_cancelled_worker_cannot_commit_after_recovery() {
    let tmp = tempfile::tempdir().unwrap();
    let db = database(&tmp.path().join("main.db"));
    let jobs = runtime(&db, 1);
    let id = jobs.enqueue(spec(), Priority::Realtime, 0).unwrap();
    let old = jobs.claim(0, |_| true).unwrap().unwrap();
    assert_eq!(jobs.recover(1001).unwrap(), 1);
    let new = jobs.claim(1001, |_| true).unwrap().unwrap();
    assert_ne!(old.token, new.token);
    assert!(matches!(
        jobs.complete(&old, json!("late"), 1002, |_| true),
        Err(JobError::StaleLease)
    ));
    jobs.cancel(id).unwrap();
    assert_eq!(jobs.inspect(id).unwrap().state, JobState::CancelRequested);
    assert!(
        jobs.complete(&new, json!("cancelled late"), 1003, |_| true)
            .is_err()
    );
    jobs.acknowledge_cancel(&new).unwrap();
    assert_eq!(jobs.inspect(id).unwrap().state, JobState::Cancelled);
    assert!(jobs.inspect(id).unwrap().result.is_none());
    let id = jobs.enqueue(spec(), Priority::Realtime, 1004).unwrap();
    let old = jobs.claim(1004, |_| true).unwrap().unwrap();
    drop(jobs);
    let fresh = runtime(&db, 1);
    assert_eq!(fresh.recover(1005).unwrap(), 1);
    assert!(
        fresh
            .complete(&old, json!("previous boot"), 1005, |_| true)
            .is_err()
    );
    assert_eq!(fresh.inspect(id).unwrap().state, JobState::RetryWait);
}

#[test]
fn virtual_time_enforces_retry_budget_backoff_and_permanent_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let db = database(&tmp.path().join("main.db"));
    let jobs = runtime(&db, 1);
    let id = jobs.enqueue(spec(), Priority::Realtime, 0).unwrap();
    let mut now = 0;
    for attempt in 1..=4 {
        let lease = jobs.claim(now, |_| true).unwrap().unwrap();
        assert_eq!(lease.attempt, attempt);
        jobs.fail(&lease, "temporary", true, now).unwrap();
        if attempt < 4 {
            let next = jobs.inspect(id).unwrap().next_attempt_ms;
            assert!(next > now);
            assert!(jobs.claim(next - 1, |_| true).unwrap().is_none());
            now = next;
        }
    }
    assert_eq!(jobs.inspect(id).unwrap().state, JobState::Failed);
    assert_eq!(jobs.inspect(id).unwrap().attempts, 4);
    let mut no_retry = spec();
    no_retry.retry_mode = RetryMode::Never;
    let id = jobs.enqueue(no_retry, Priority::Realtime, now).unwrap();
    let lease = jobs.claim(now, |_| true).unwrap().unwrap();
    jobs.fail(&lease, "result_unknown", true, now).unwrap();
    assert_eq!(jobs.inspect(id).unwrap().state, JobState::Failed);
    let id = jobs.enqueue(spec(), Priority::Realtime, now).unwrap();
    let lease = jobs.claim(now, |_| true).unwrap().unwrap();
    jobs.fail(&lease, "bad_codec", false, now).unwrap();
    assert_eq!(jobs.inspect(id).unwrap().state, JobState::Failed);
}

#[test]
fn eligibility_is_rechecked_at_claim_and_result_commit() {
    let tmp = tempfile::tempdir().unwrap();
    let db = database(&tmp.path().join("main.db"));
    let jobs = runtime(&db, 1);
    let id = jobs.enqueue(spec(), Priority::Realtime, 0).unwrap();
    assert!(jobs.claim(0, |_| false).unwrap().is_none());
    assert_eq!(jobs.inspect(id).unwrap().state, JobState::Cancelled);
    let id = jobs.enqueue(spec(), Priority::Realtime, 0).unwrap();
    let lease = jobs.claim(0, |_| true).unwrap().unwrap();
    let calls = AtomicUsize::new(0);
    assert!(
        jobs.complete(&lease, json!("discard"), 1, |_| calls
            .fetch_add(1, Ordering::SeqCst)
            < 2)
            .is_err()
    );
    assert_eq!(jobs.inspect(id).unwrap().state, JobState::Cancelled);
    assert!(jobs.inspect(id).unwrap().result.is_none());
}

#[test]
fn blocked_data_worker_does_not_block_the_independent_control_lane() {
    use std::sync::{Arc, Condvar, Mutex, mpsc};
    use std::time::{Duration, Instant};
    let tmp = tempfile::tempdir().unwrap();
    let db = database(&tmp.path().join("main.db"));
    let jobs = runtime(&db, 1);
    for _ in 0..100 {
        jobs.enqueue(spec(), Priority::Background, 0).unwrap();
    }
    let held = jobs.claim(0, |_| true).unwrap().unwrap();
    let blocker = Arc::new((Mutex::new(false), Condvar::new()));
    let b = blocker.clone();
    let data = std::thread::spawn(move || {
        let (lock, signal) = &*b;
        let mut released = lock.lock().unwrap();
        while !*released {
            released = signal.wait(released).unwrap();
        }
    });
    let (send, receive) = mpsc::channel::<u32>();
    let (acks, replies) = mpsc::channel();
    let control = std::thread::spawn(move || {
        for version in receive {
            acks.send(version).unwrap();
        }
    });
    let mut latency = vec![];
    for version in 0..100 {
        let start = Instant::now();
        send.send(version).unwrap();
        assert_eq!(
            replies.recv_timeout(Duration::from_millis(500)).unwrap(),
            version
        );
        latency.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    latency.sort_by(f64::total_cmp);
    assert!(latency[94] < 500.0);
    println!(
        "queued_background=100 blocked_leases=1 control_p95_ms={}",
        latency[94]
    );
    // A queue cancellation stays requested until the adapter confirms physical cancellation.
    jobs.cancel(held.job_id).unwrap();
    assert_eq!(
        jobs.inspect(held.job_id).unwrap().state,
        JobState::CancelRequested
    );
    {
        let (lock, signal) = &*blocker;
        *lock.lock().unwrap() = true;
        signal.notify_all();
    }
    data.join().unwrap();
    jobs.acknowledge_cancel(&held).unwrap();
    drop(send);
    control.join().unwrap();
}

#[test]
fn lease_process_child() {
    let Ok(path) = std::env::var("MEMOWEAVE_LEASE_CHILD") else {
        return;
    };
    let db = database(std::path::Path::new(&path));
    let jobs = runtime(&db, 1);
    let lease = jobs.claim(0, |_| true).unwrap().unwrap();
    std::fs::write(
        std::env::var("MEMOWEAVE_LEASE_RECORD").unwrap(),
        serde_json::to_vec(&lease).unwrap(),
    )
    .unwrap();
    std::process::exit(74);
}

#[test]
fn a_real_lease_holder_process_can_die_without_duplicate_effects() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("main.db");
    let record = tmp.path().join("lease.json");
    let db = database(&path);
    let jobs = runtime(&db, 1);
    let id = jobs.enqueue(spec(), Priority::Realtime, 0).unwrap();
    drop(jobs);
    drop(db);
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "lease_process_child"])
        .env("MEMOWEAVE_LEASE_CHILD", &path)
        .env("MEMOWEAVE_LEASE_RECORD", &record)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(74));
    let old: Lease = serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    let db = database(&path);
    let jobs = runtime(&db, 1);
    assert_eq!(jobs.recover(1).unwrap(), 1);
    let fresh = jobs.claim(1, |_| true).unwrap().unwrap();
    assert_eq!(fresh.job_id, id);
    assert_ne!(fresh.token, old.token);
    assert!(jobs.complete(&old, json!("old"), 2, |_| true).is_err());
    jobs.complete(&fresh, json!("only result"), 2, |_| true)
        .unwrap();
    assert!(jobs.complete(&fresh, json!("repeat"), 2, |_| true).is_err());
    assert_eq!(jobs.inspect(id).unwrap().result, Some(json!("only result")));
}

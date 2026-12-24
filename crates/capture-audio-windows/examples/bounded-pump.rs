//! Explicit developer probe: only the supplied process tree, never a default microphone or system mix.
#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use memoweave_capture_audio_windows::{
        ingest::*, native::select_process, pump::*, resample::*, *,
    };
    use memoweave_domain::*;
    use memoweave_ingestion::SourceStore;
    use memoweave_policy::UseScope;
    use memoweave_storage::{BlobStore, MigrationRegistry, ProfileKey, Storage};
    use std::{
        sync::{Arc, atomic::AtomicBool, mpsc::sync_channel},
        time::{Duration, Instant},
    };
    let args: Vec<_> = std::env::args().collect();
    let pid = args[1].parse()?;
    let folder = std::path::PathBuf::from(&args[2]);
    std::fs::create_dir_all(&folder)?;
    let route = select_process(pid)?;
    let exact = route.clone();
    let gate: CaptureGate = Arc::new(move |candidate| candidate == &exact);
    let identity = CaptureIdentity {
        stream_id: StreamId::new(),
        route: route.clone(),
        resource_id: "developer-explicit-public-player".into(),
        scope: UseScope::LongTerm,
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        clock: clock_anchor(DeviceId::new(), BootId::new(), "Asia/Shanghai".into())?,
    };
    let mut migrations = MigrationRegistry::default();
    migrations.register(memoweave_ingestion::migration())?;
    let key = ProfileKey::from_bytes(uuid::Uuid::new_v4(), [15; 32]);
    let db = Storage::open(folder.join("probe.db"), key.database_key()?, &migrations)?;
    let blobs = Arc::new(BlobStore::new(folder.join("blobs"), &key)?);
    let source = Arc::new(SourceStore::new(
        db.module_writer("ING")?,
        db.read_view(),
        blobs,
        Arc::new(|_, _| true),
    ));
    let sink = IngestionSink {
        sources: source.clone(),
        gate: Arc::new(|_| true),
    };
    let (tx, rx) = sync_channel::<buffer::RawAudioBlock>(2);
    let worker_identity = identity.clone();
    let worker_folder = folder.clone();
    let worker = std::thread::spawn(move || -> Result<serde_json::Value, String> {
        let mut accepted = 0;
        let mut frames = 0;
        let mut first = true;
        let mut dsp = None;
        let mut maximum_resample_ms = 0;
        let mut hashes = Vec::new();
        for block in rx {
            if first {
                eprintln!(
                    "first_block sequence={} frames={} first_frame={} first_qpc={:?}",
                    block.sequence,
                    block.frames(),
                    block.first_frame,
                    block.first_qpc_100ns
                );
                std::thread::sleep(Duration::from_secs(60));
                first = false;
            }
            let resampler =
                dsp.get_or_insert_with(|| BlockResampler::new(block.format.sample_rate).unwrap());
            let now = Instant::now();
            let model = resampler.process(&block).map_err(|e| e.to_string())?;
            maximum_resample_ms = maximum_resample_ms.max(now.elapsed().as_millis());
            if accepted == 0 {
                let prepared = prepare(&worker_identity, &block).map_err(|e| e.to_string())?;
                std::fs::write(worker_folder.join("first-native.wav"), &prepared.wav)
                    .map_err(|e| e.to_string())?;
            }
            let mut ids = Vec::new();
            for _ in 0..10 {
                let receipt = sink
                    .accept(&worker_identity, &block)
                    .map_err(|e| e.to_string())?;
                ids.push(receipt.revision.entity_id);
                hashes.push(receipt.content_sha256);
            }
            if !ids.iter().all(|id| *id == ids[0]) {
                return Err("unstable receipt".into());
            }
            if model.mono.len() as u64
                != (block.end_frame * 16000 / u64::from(block.format.sample_rate)
                    - block.first_frame * 16000 / u64::from(block.format.sample_rate))
            {
                return Err("sample mapping mismatch".into());
            }
            frames += block.frames();
            accepted += 1;
        }
        Ok(
            serde_json::json!({"actual_ing_accepted_sources":accepted,"accepted_native_frames":frames,"retries_per_source":10,"max_resample_ms":maximum_resample_ms,"distinct_wav_hashes":hashes.into_iter().collect::<std::collections::BTreeSet<_>>().len()}),
        )
    });
    let report = run_capture(
        route,
        gate,
        &AtomicBool::new(false),
        Duration::from_secs(80),
        tx,
    )?;
    let capture_finished = Instant::now();
    let worker = worker.join().map_err(|_| "worker panic")??;
    let count = db.read_view().query(|c| {
        c.query_row("SELECT count(*) FROM ing_sources", [], |r| {
            r.get::<_, u32>(0)
        })
    })?;
    if !report.native_stop_succeeded
        || report.budget.peak_frames > 30 * 44100
        || !report
            .gaps
            .iter()
            .any(|g| matches!(g.reason, buffer::GapReason::Backpressure) && g.end_frame.is_some())
    {
        return Err("bounded capture invariant failed".into());
    }
    let result = serde_json::json!({"actual_wasapi":true,"public_process_id":pid,"capture":report,"worker":worker,"sql_source_count":count,"join_after_capture_ms":capture_finished.elapsed().as_millis(),"scope":"actual public process-tree loopback; sink blocked 60 seconds; not natural microphone or arbitrary whole-endpoint capture"});
    std::fs::write(
        folder.join("result.json"),
        serde_json::to_vec_pretty(&result)?,
    )?;
    println!("{result}");
    Ok(())
}
#[cfg(not(windows))]
fn main() {}

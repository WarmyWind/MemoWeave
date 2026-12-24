//! Device-path research only: explicit public player PID, bounded native pump,
//! same production DSP. Captured public PCM remains in ignored .local output.
#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use memoweave_capture_audio_windows::{
        buffer::*, native::*, pump::*, resample::*, session::SessionGuard, *,
    };
    use std::{
        io::Write,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
            mpsc::sync_channel,
        },
        time::Duration,
    };
    let args = std::env::args().collect::<Vec<_>>();
    let folder = std::path::PathBuf::from(&args[1]);
    let pid = args[2].parse::<u32>()?;
    let seconds = args[3].parse::<u64>()?;
    if !(1..=7200).contains(&seconds) || !folder.is_dir() {
        return Err("invalid research capture destination/duration".into());
    }
    let guard = SessionGuard::start()?;
    let session = guard.signals.clone();
    let route = select_process(pid)?;
    let exact = route.clone();
    let gate: CaptureGate = Arc::new(move |r| *r == exact && session.allowed());
    let (tx, rx) = sync_channel::<RawAudioBlock>(2);
    let output = folder.clone();
    let sink = std::thread::spawn(move || -> Result<usize, String> {
        let mut resampler = None;
        let mut count = 0;
        let mut index = std::fs::File::create(output.join("capture-blocks.jsonl"))
            .map_err(|e| e.to_string())?;
        for block in rx {
            let model = resampler
                .get_or_insert_with(|| BlockResampler::new(block.format.sample_rate).unwrap())
                .process(&block)
                .map_err(|e| e.to_string())?;
            let file = format!("capture-{:06}.f32", block.sequence);
            let bytes = model
                .mono
                .iter()
                .flat_map(|s| s.to_le_bytes())
                .collect::<Vec<_>>();
            std::fs::write(output.join(&file), &bytes).map_err(|e| e.to_string())?;
            use sha2::{Digest, Sha256};
            let row = serde_json::json!({"sequence":block.sequence,"format":block.format,"first_frame":block.first_frame,"end_frame":block.end_frame,"first_qpc_100ns":block.first_qpc_100ns,"discontinuity_flags":block.discontinuity_flags,"timestamp_errors":block.timestamp_errors,"samples":model.mono.len(),"pcm_path":file,"pcm_sha256":format!("{:x}",Sha256::digest(&bytes))});
            writeln!(index, "{row}").map_err(|e| e.to_string())?;
            count += 1;
        }
        index.sync_all().map_err(|e| e.to_string())?;
        Ok(count)
    });
    let monitor = Arc::new(PumpMonitor::default());
    let signal = monitor.clone();
    let ready = folder.join("capture-ready.json");
    let watcher = std::thread::spawn(move || {
        for _ in 0..1000 {
            if signal.opened.load(Ordering::Acquire) {
                std::fs::write(ready, b"{\"actual_wasapi_open\":true}").unwrap();
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    });
    let result = run_monitored_capture(
        route,
        gate,
        &AtomicBool::new(false),
        Duration::from_secs(seconds),
        tx,
        &monitor,
    );
    watcher.join().unwrap();
    let blocks = sink.join().unwrap().map_err(std::io::Error::other)?;
    let report = result?;
    std::fs::write(
        folder.join("capture-result.json"),
        serde_json::to_vec_pretty(
            &serde_json::json!({"actual_wasapi":true,"public_player_pid":pid,"blocks":blocks,"report":report}),
        )?,
    )?;
    println!("IDN_PUBLIC_CAPTURE actual_wasapi=true blocks={blocks} seconds={seconds}");
    Ok(())
}
#[cfg(not(windows))]
fn main() {
    panic!("Windows required")
}

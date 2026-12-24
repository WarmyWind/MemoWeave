//! Software validation bridge. Only the explicitly supplied owned fixture PID
//! and HWND are eligible; this is not a product authorization endpoint.
#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use memoweave_capture_screen_windows::{
        native::WindowChoice, window_text_client::WindowTextClient,
    };
    use memoweave_capture_screen_windows::{
        run_only_reader::{RunOnlyReadContext, RunOnlyWindowReader, WindowReadPhase},
        worker_client::CaptureWorkerClient,
    };
    use memoweave_domain::{
        DeviceId, Epochs, OccurrenceTime, RunId, TemporalContext, TimeMark, UnknownTimeReason,
    };
    use std::{
        io::{BufRead, Write},
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    };
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 4 && args.len() != 7 {
        return Err("window-reader <owned-hwnd> <owned-pid> <fixed-uia-helper> [fixed-capture-helper runtime-root base-python]".into());
    }
    let _ = unsafe {
        windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    };
    let choice = WindowChoice::snapshot(args[1].parse()?)?;
    if choice.process_id != args[2].parse::<u32>()? {
        return Err("owned fixture PID mismatch".into());
    }
    let lease = Arc::new(choice.lease()?);
    let observation = choice.bind()?;
    let peer_lease = choice.lease()?;
    let epochs = Epochs {
        policy: 1,
        deletion: 1,
    };
    let client = WindowTextClient::new(args[3].parse()?, Duration::from_secs(3))?;
    let run = RunId::new();
    let device = DeviceId::new();
    let ocr = if args.len() == 7 {
        Some(RunOnlyWindowReader::new(
            CaptureWorkerClient::new(args[4].parse()?, Duration::from_secs(5))?,
            Arc::new(memoweave_model_gateway::LocalProvider::open(
                memoweave_model_gateway::config_for_install(
                    std::path::Path::new(&args[5]),
                    args[6].parse()?,
                    "ocr",
                ),
            )?),
        )?)
    } else {
        None
    };
    println!(
        "{}",
        serde_json::json!({"ready":true,"lease":lease.identity(),"observation":observation.identity(),"peer_lease":peer_lease.identity()})
    );
    std::io::stdout().flush()?;
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line.len() > 4096 {
            return Err("fixture command limit".into());
        }
        let command: serde_json::Value = serde_json::from_str(&line)?;
        let operation = command["operation"].as_str().ok_or("missing operation")?;
        if operation == "quit" {
            break;
        }
        let started = Instant::now();
        let output = match operation {
            "ocr_read" | "ocr_deny" | "ocr_cancel" | "ocr_revoke_after_parse" => {
                let cancel = Arc::new(AtomicBool::new(false));
                let cancelled = cancel.clone();
                let timer = Arc::new(std::sync::Mutex::new(None));
                let cancel_ocr = operation == "ocr_cancel";
                let revoke_after_parse = operation == "ocr_revoke_after_parse";
                let window_owner = lease.clone();
                let pending = timer.clone();
                let progress = Arc::new(move |phase| {
                    if phase == WindowReadPhase::Complete && revoke_after_parse {
                        window_owner.revoke().unwrap();
                    }
                    if phase == WindowReadPhase::InferenceRequested && cancel_ocr {
                        let cancelled = cancelled.clone();
                        *pending.lock().unwrap() = Some(std::thread::spawn(move || {
                            std::thread::sleep(Duration::from_millis(50));
                            cancelled.store(true, Ordering::Release);
                        }));
                    }
                });
                let denied = operation == "ocr_deny";
                let mark = TimeMark {
                    utc: chrono::Utc::now(),
                    original_timezone: "Asia/Shanghai".into(),
                    uncertainty_ms: 0,
                };
                let context = RunOnlyReadContext {
                    run,
                    device,
                    epochs: epochs.clone(),
                    time: TemporalContext {
                        occurred: OccurrenceTime::Unknown {
                            reason: UnknownTimeReason::NotProvided,
                        },
                        captured_at: mark.clone(),
                        received_at: mark.clone(),
                        recorded_at: mark,
                        valid: None,
                        monotonic: None,
                    },
                };
                let result = ocr
                    .as_ref()
                    .ok_or("OCR fixture not configured")?
                    .read_with_progress(
                        &lease,
                        context,
                        Arc::new(move |_, _| !denied),
                        cancel,
                        progress,
                    );
                if let Some(timer) = timer.lock().unwrap().take() {
                    let _ = timer.join();
                }
                match result {
                    Ok(value) => {
                        let image_path = std::path::Path::new(&args[5])
                            .join("artifacts/agent/window-reader")
                            .join(format!("frame-{}.png", value.document.operation_id));
                        std::fs::create_dir_all(image_path.parent().unwrap())?;
                        std::fs::write(&image_path, &value.png)?;
                        serde_json::json!({"ok":true,"source":value.source,"document":value.document,"capture_ms":value.capture_ms,"parse_ms":value.parse_ms,"frame_time_100ns":value.frame_time_100ns.to_string(),"image_file":image_path,"test_only_image_copy":true})
                    }
                    Err(error) => serde_json::json!({"ok":false,"error":error.to_string()}),
                }
            }
            "state" => {
                serde_json::json!({"identity_current":lease.check_identity().is_ok(),"visibility":lease.visibility().ok().map(|s|s.0),"observation_current":observation.check_identity().is_ok(),"peer_lease_current":peer_lease.check_identity().is_ok()})
            }
            "revoke" => {
                lease.revoke()?;
                serde_json::json!({"revoked":true})
            }
            "read" | "cancel_read" | "deny_read" | "timeout_read" => {
                let cancel = Arc::new(AtomicBool::new(false));
                let cancelled = cancel.clone();
                let timer = if operation == "cancel_read" {
                    Some(std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(40));
                        cancelled.store(true, Ordering::Release);
                    }))
                } else {
                    None
                };
                let denied = operation == "deny_read";
                let short_client;
                let active = if operation == "timeout_read" {
                    short_client =
                        WindowTextClient::new(args[3].parse()?, Duration::from_millis(1))?;
                    &short_client
                } else {
                    &client
                };
                let result = active.read(
                    lease.identity(),
                    &epochs,
                    Arc::new(move |_, _| !denied),
                    &cancel,
                );
                if let Some(timer) = timer {
                    let _ = timer.join();
                }
                match result {
                    Ok(snapshot) => serde_json::json!({"ok":true,"snapshot":snapshot}),
                    Err(error) => serde_json::json!({"ok":false,"error":error.to_string()}),
                }
            }
            _ => return Err("unknown fixture operation".into()),
        };
        println!(
            "{}",
            serde_json::json!({"operation":operation,"elapsed_ms":started.elapsed().as_secs_f64()*1000.0,"result":output})
        );
        std::io::stdout().flush()?;
    }
    Ok(())
}
#[cfg(not(windows))]
fn main() {
    std::process::exit(2)
}

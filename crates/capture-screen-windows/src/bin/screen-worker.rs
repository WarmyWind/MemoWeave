#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use base64::Engine;
    use memoweave_capture_screen_windows::{
        wgc::capture_in_helper_checked,
        worker_client::{CaptureMessage, CaptureReply, CaptureRequest},
    };
    use memoweave_domain::Validate;
    use std::io::{BufRead, Read, Write};
    use std::sync::Arc;
    let _ = unsafe {
        windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    };
    let mut bytes = vec![];
    std::io::stdin()
        .lock()
        .take(65537)
        .read_until(b'\n', &mut bytes)?;
    if bytes.len() > 65536 {
        return Err("capture request limit".into());
    }
    let request: CaptureRequest = serde_json::from_slice(&bytes)?;
    if request.schema_version != 1 {
        return Err("capture schema".into());
    }
    request.epochs.validate()?;
    let ready_window = request.window.clone();
    let ready_epochs = request.epochs.clone();
    let result_epochs = request.epochs.clone();
    let before_copy = Arc::new(move || {
        let message = CaptureMessage::FrameReady {
            window: ready_window.clone(),
            epochs: ready_epochs.clone(),
        };
        let Ok(json) = serde_json::to_string(&message) else {
            return false;
        };
        let mut output = std::io::stdout().lock();
        if writeln!(output, "{json}")
            .and_then(|()| output.flush())
            .is_err()
        {
            return false;
        }
        drop(output);
        let mut permit = vec![];
        std::io::stdin()
            .lock()
            .take(65)
            .read_until(b'\n', &mut permit)
            .is_ok()
            && permit == b"copy\n"
    });
    let frame = capture_in_helper_checked(
        request.window,
        request.epochs,
        Arc::new(|window, _| {
            memoweave_capture_screen_windows::native::check_identity(window).is_ok()
        }),
        std::time::Duration::from_secs(3),
        Some(before_copy),
    )?;
    let reply = CaptureReply {
        window: frame.window,
        viewport: frame.viewport,
        width: frame.width,
        height: frame.height,
        frame_time_100ns: frame.frame_time_100ns.to_string(),
        png_base64: base64::engine::general_purpose::STANDARD.encode(&frame.png),
    };
    println!(
        "{}",
        serde_json::to_string(&CaptureMessage::Frame {
            reply,
            epochs: result_epochs
        })?
    );
    std::process::exit(0)
}
#[cfg(not(windows))]
fn main() {
    std::process::exit(2)
}

//! Fixed UIA helper; no HWND or executable is accepted from the model/UI.
#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use memoweave_capture_screen_windows::{
        native::check_identity,
        uia::visible_text_in_helper,
        window_text_client::{WindowTextReply, WindowTextRequest},
    };
    use memoweave_domain::Validate;
    use std::{
        io::{BufRead, Read, Write},
        sync::Arc,
    };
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
        return Err("window text request limit".into());
    }
    let request: WindowTextRequest = serde_json::from_slice(&bytes)?;
    if request.schema_version != 1 {
        return Err("window text schema".into());
    }
    request.window.validate()?;
    request.epochs.validate()?;
    let snapshot = visible_text_in_helper(
        request.window,
        request.epochs.clone(),
        Arc::new(|window, _| check_identity(window).is_ok()),
    )?;
    let reply = WindowTextReply {
        schema_version: 1,
        snapshot,
        epochs: request.epochs,
    };
    let encoded = serde_json::to_vec(&reply)?;
    if encoded.len() > 1024 * 1024 {
        return Err("window text reply limit".into());
    }
    std::io::stdout().lock().write_all(&encoded)?;
    Ok(())
}
#[cfg(not(windows))]
fn main() {
    std::process::exit(2)
}

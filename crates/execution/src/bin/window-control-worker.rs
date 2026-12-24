#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use memoweave_execution::window_control::{ControlRequest, execute_in_helper};
    use std::io::{BufRead, Read, Write};
    let _ = unsafe {
        windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    };
    let mut bytes = zeroize::Zeroizing::new(vec![]);
    std::io::stdin()
        .lock()
        .take(65537)
        .read_until(b'\n', &mut bytes)?;
    if bytes.len() > 65536 {
        return Err("window control request limit".into());
    }
    let request: ControlRequest = serde_json::from_slice(&bytes)?;
    let reply = execute_in_helper(&request, &|| true)?;
    let bytes = zeroize::Zeroizing::new(serde_json::to_vec(&reply)?);
    if bytes.len() > 256 << 10 {
        return Err("window control reply limit".into());
    }
    std::io::stdout().lock().write_all(&bytes)?;
    Ok(())
}
#[cfg(not(windows))]
fn main() {
    std::process::exit(2);
}

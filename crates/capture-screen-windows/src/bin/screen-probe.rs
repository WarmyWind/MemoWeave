//! Public-fixture desktop probe. Not an application authorization API.
#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use base64::Engine;
    use memoweave_capture_screen_windows::{native::NativeWindowSession, wgc::capture_in_helper};
    use memoweave_domain::Epochs;
    use std::sync::Arc;
    let args: Vec<String> = std::env::args().collect();
    let _ = unsafe {
        windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    };
    if args.len() != 4 {
        return Err(
            "usage: screen-probe <inspect|capture|uia> <fixture-hwnd> <expected-fixture-process-id>"
                .into(),
        );
    }
    let target_hwnd: u64 = args[2].parse()?;
    let expected_pid: u32 = args[3].parse()?;
    let mut owner_pid = 0;
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(
            windows::Win32::Foundation::HWND(target_hwnd as usize as *mut std::ffi::c_void),
            Some(&mut owner_pid),
        )
    };
    if owner_pid != expected_pid {
        return Err("fixture process mismatch".into());
    }
    let session = NativeWindowSession::selected(target_hwnd)?;
    let state = session.visibility()?;
    if args[1] == "inspect" {
        println!(
            "{}",
            serde_json::json!({"session":session.identity(),"visibility":state.0,"viewport":state.1})
        );
        return Ok(());
    }
    if args[1] == "uia" {
        let value = memoweave_capture_screen_windows::uia::visible_text_in_helper(
            session.identity().clone(),
            Epochs {
                policy: 1,
                deletion: 1,
            },
            Arc::new(|_, _| true),
        )?;
        println!("{}", serde_json::to_string(&value)?);
        return Ok(());
    }
    if args[1] != "capture" {
        return Err("unknown probe operation".into());
    }
    let frame = capture_in_helper(
        session.identity().clone(),
        Epochs {
            policy: 1,
            deletion: 1,
        },
        Arc::new(|_, _| true),
        std::time::Duration::from_secs(3),
    )?;
    println!(
        "{}",
        serde_json::json!({"session":frame.window,"viewport":frame.viewport,"width":frame.width,"height":frame.height,"frame_time_100ns":frame.frame_time_100ns.to_string(),"png_base64":base64::engine::general_purpose::STANDARD.encode(&frame.png)})
    );
    // Session property is removed by its owner. The OS releases GPU resources
    // when this disposable helper exits even if the driver cleanup stalls.
    drop(session);
    std::process::exit(0)
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Windows Graphics Capture required");
    std::process::exit(2)
}

#![cfg(windows)]
use memoweave_capture_screen_windows::{
    ScreenError,
    native::{NativeWindowSession, WindowChoice, check_identity},
};
use windows::{
    Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
        },
    },
    core::w,
};
fn create() -> HWND {
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("MemoWeave hidden identity test"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            400,
            200,
            None,
            None,
            None,
            None,
        )
    }
    .unwrap()
}
#[test]
fn native_choice_refresh_keeps_active_session_and_same_process_replacement_cannot_inherit_selection()
 {
    let window = create();
    let mut choice = WindowChoice::snapshot(window.0 as usize as u64).unwrap();
    let active = choice.bind().unwrap();
    let refreshed = WindowChoice::snapshot(window.0 as usize as u64).unwrap();
    active.check_identity().unwrap();
    drop(refreshed);
    drop(active);
    unsafe { DestroyWindow(window) }.unwrap();
    let replacement = create();
    let current = WindowChoice::snapshot(replacement.0 as usize as u64).unwrap();
    assert_eq!(choice.process_id, current.process_id);
    assert_eq!(choice.process_created_100ns, current.process_created_100ns);
    choice.hwnd = current.hwnd;
    assert!(matches!(choice.bind(), Err(ScreenError::Revoked)));
    drop(current.bind().unwrap());
    unsafe { DestroyWindow(replacement) }.unwrap();
}
#[test]
fn same_hwnd_regrant_and_real_window_destruction_cannot_inherit_old_authority() {
    let window = create();
    let value = window.0 as usize as u64;
    let old = NativeWindowSession::selected(value).unwrap();
    let mut old_identity = old.identity().clone();
    let current = NativeWindowSession::selected(value).unwrap();
    assert!(matches!(old.check_identity(), Err(ScreenError::Revoked)));
    assert_eq!(old.identity().hwnd, current.identity().hwnd);
    assert_eq!(
        old.identity().process_created_100ns,
        current.identity().process_created_100ns
    );
    drop(old);
    current.check_identity().unwrap(); // old Drop cannot clear the new property
    unsafe { DestroyWindow(window) }.unwrap();
    assert!(current.check_identity().is_err());
    drop(current);
    let replacement = create();
    let new = NativeWindowSession::selected(replacement.0 as usize as u64).unwrap();
    // Check the dangerous reuse case against a REAL new window's kernel property,
    // even when Windows has not naturally recycled the exact numeric handle yet.
    let naturally_reused = old_identity.hwnd == new.identity().hwnd;
    old_identity.hwnd = new.identity().hwnd;
    assert!(matches!(
        check_identity(&old_identity),
        Err(ScreenError::Revoked)
    ));
    new.check_identity().unwrap();
    drop(new);
    unsafe { DestroyWindow(replacement) }.unwrap();
    println!(
        "native_same_hwnd_regrant=revoked destroyed_window=unavailable new_window_old_nonce=revoked naturally_reused_numeric_hwnd={naturally_reused}"
    );
}

#[test]
fn agent_leases_and_observation_revoke_independently_on_the_same_real_window() {
    let window = create();
    let value = window.0 as usize as u64;
    let choice = WindowChoice::snapshot(value).unwrap();
    let observation = choice.bind().unwrap();
    let first = choice.lease().unwrap();
    let second = choice.lease().unwrap();
    for session in [&observation, &first, &second] {
        session.check_identity().unwrap();
    }
    first.revoke().unwrap();
    assert!(matches!(first.check_identity(), Err(ScreenError::Revoked)));
    observation.check_identity().unwrap();
    second.check_identity().unwrap();
    drop(first);
    let replaced_observation = choice.bind().unwrap();
    assert!(matches!(
        observation.check_identity(),
        Err(ScreenError::Revoked)
    ));
    drop(observation);
    second.check_identity().unwrap();
    replaced_observation.check_identity().unwrap();
    let mut forged = second.identity().clone();
    forged.session_id = memoweave_domain::RunId::new();
    assert!(matches!(check_identity(&forged), Err(ScreenError::Revoked)));
    second.revoke().unwrap();
    replaced_observation.check_identity().unwrap();
    drop(second);
    drop(replaced_observation);
    unsafe { DestroyWindow(window) }.unwrap();
}

#[test]
fn native_visibility_restores_each_callers_dpi_context_even_on_closed_windows() {
    use windows::Win32::UI::HiDpi::{
        AreDpiAwarenessContextsEqual, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        DPI_AWARENESS_CONTEXT_UNAWARE, GetThreadDpiAwarenessContext, SetThreadDpiAwarenessContext,
    };
    let window = create();
    let session = WindowChoice::snapshot(window.0 as usize as u64)
        .unwrap()
        .lease()
        .unwrap();
    for context in [
        DPI_AWARENESS_CONTEXT_UNAWARE,
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    ] {
        let old = unsafe { SetThreadDpiAwarenessContext(context) };
        assert!(!old.0.is_null());
        let _ = session.visibility();
        assert!(
            unsafe { AreDpiAwarenessContextsEqual(GetThreadDpiAwarenessContext(), context) }
                .as_bool()
        );
        unsafe { SetThreadDpiAwarenessContext(old) };
    }
    unsafe { DestroyWindow(window) }.unwrap();
    let old = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_UNAWARE) };
    assert!(session.visibility().is_err());
    assert!(
        unsafe {
            AreDpiAwarenessContextsEqual(
                GetThreadDpiAwarenessContext(),
                DPI_AWARENESS_CONTEXT_UNAWARE,
            )
        }
        .as_bool()
    );
    unsafe { SetThreadDpiAwarenessContext(old) };
}

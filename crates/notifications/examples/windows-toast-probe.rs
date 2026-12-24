//! Explicit OS probe with a disposable profile ID; no document or model input.
#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use memoweave_domain::RunId;
    use memoweave_notifications::windows_toast::*;
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    assert_eq!(
        args.len(),
        3,
        "<disposable-profile-uuid> <output-json> <send|blocked>"
    );
    let profile: RunId = serde_json::from_value(serde_json::json!(args[0]))?;
    let output = std::path::PathBuf::from(&args[1]);
    assert!(output.is_absolute() && !output.exists());
    let directory = output.parent().unwrap();
    let exe = std::env::current_exe()?;
    eprintln!("actual_registration_begin");
    let shortcut = register(profile, &exe, directory)?;
    eprintln!("actual_registration_done {}", shortcut.display());
    // Re-register the same actual metadata, without rewriting the shortcut.
    assert_eq!(shortcut, register(profile, &exe, directory)?);
    eprintln!("actual_reregistration_verified");
    let native = WindowsToast::new(profile)?;
    std::thread::sleep(std::time::Duration::from_millis(500));
    eprintln!("actual_permission_result {:?}", native.permission_result());
    let id = RunId::new();
    let expires = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis() as i64
        + 300_000;
    let setting_start = std::time::Instant::now();
    let mut permission = native.permission();
    if args[2] == "blocked" {
        eprintln!(
            "explicit_suppressed_permission_probe {:?}",
            native.probe_permission()
        );
        while permission != ToastPermission::DisabledForApplication
            && setting_start.elapsed() < std::time::Duration::from_secs(5)
        {
            std::thread::sleep(std::time::Duration::from_millis(50));
            permission = native.permission();
        }
    }
    let setting_wait_ms = setting_start.elapsed().as_millis();
    let mut results = vec![];
    for _ in 0..100 {
        results.push(format!(
            "{:?}",
            native.show(id, ToastTitle::TaskDue, expires)
        ));
    }
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let history = native.history_tags();
    let count = history
        .as_ref()
        .ok()
        .map(|tags| tags.iter().filter(|tag| **tag == id.to_string()).count());
    let events = native.take_events();
    let report = serde_json::json!({"actual_Windows_Toast_API":true,"silent_registration_bootstrap":native.registration_was_primed(),"profile":profile,"appid":format!("MemoWeave.{}",profile.as_uuid().simple()),"shortcut":shortcut,"permission":permission,"requests":100,"explicit_permission_probe":args[2]=="blocked","actual_setting_wait_ms":setting_wait_ms,"distinct_request_ids":1,"deliveries":results,"matching_OS_history_entries":count,"history_error":history.err().map(|e|format!("{:x}",e.code().0)),"events":format!("{events:?}"),"scope":"Actual shortcut/AppUserModelID and OS APIs. Accepted request/history is not user seeing or reading a banner. No natural permission dialog or task scheduler is claimed."});
    std::fs::write(&output, serde_json::to_vec_pretty(&report)?)?;
    native.clear();
    if args[2] == "send" {
        assert_eq!(permission, ToastPermission::Enabled);
        assert!(results.iter().all(|r| r == "AcceptedBySystem"));
        assert_eq!(count, Some(1));
    } else {
        assert_eq!(args[2], "blocked");
        assert_eq!(permission, ToastPermission::DisabledForApplication);
        assert!(results.iter().all(|r| r.starts_with("Disabled(")));
        assert_eq!(count, Some(0));
    }
    println!("NTF_ACTUAL_TOAST {}", output.display());
    Ok(())
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Windows required");
    std::process::exit(2);
}

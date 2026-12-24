//! Read-only OS history observation; no registration, notification or activator.
#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use windows::{UI::Notifications::ToastNotificationManager, core::HSTRING};
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    assert_eq!(args.len(), 2);
    let profile: memoweave_domain::RunId = serde_json::from_value(serde_json::json!(args[0]))?;
    let output = std::path::PathBuf::from(&args[1]);
    assert!(output.is_absolute() && !output.exists());
    let appid = format!("MemoWeave.{}", profile.as_uuid().simple());
    let history = ToastNotificationManager::History()?.GetHistoryWithId(&HSTRING::from(&appid))?;
    let mut entries = vec![];
    for toast in history {
        entries.push(serde_json::json!({"tag":toast.Tag()?.to_string(),"group":toast.Group()?.to_string(),"xml":toast.Content()?.GetXml()?.to_string()}));
    }
    std::fs::write(
        output,
        serde_json::to_vec_pretty(
            &serde_json::json!({"actual_OS_history_read":true,"registration_or_Show_called":false,"appid":appid,"entries":entries}),
        )?,
    )?;
    Ok(())
}
#[cfg(not(windows))]
fn main() {
    std::process::exit(2);
}

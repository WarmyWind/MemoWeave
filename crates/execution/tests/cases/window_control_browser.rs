use super::*;
use std::{
    io::{Read, Write},
    net::TcpListener,
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM},
        UI::WindowsAndMessaging::{
            EnumWindows, GetWindowThreadProcessId, HWND_TOPMOST, IsWindowVisible, SW_HIDE,
            SWP_NOMOVE, SWP_NOSIZE, SetForegroundWindow, SetWindowPos, ShowWindow,
        },
    },
    core::BOOL,
};
struct Server {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    address: std::net::SocketAddr,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
impl Server {
    fn start(root: PathBuf, public: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let thread = std::thread::spawn(move || {
            let article = public
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            while !cancelled.load(Ordering::Acquire) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
                let mut bytes = vec![];
                let mut part = [0u8; 4096];
                let mut header = 0;
                let mut content = 0;
                loop {
                    match stream.read(&mut part) {
                        Ok(0) | Err(_) => break,
                        Ok(count) => bytes.extend_from_slice(&part[..count]),
                    }
                    if bytes.len() > 65536 {
                        break;
                    }
                    if header == 0
                        && let Some(at) = bytes.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        header = at + 4;
                        let text = String::from_utf8_lossy(&bytes[..at]);
                        content = text
                            .lines()
                            .find_map(|line| {
                                line.to_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|s| s.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                    }
                    if header > 0 && bytes.len() >= header + content {
                        break;
                    }
                }
                if header == 0 || content > 32768 || bytes.len() < header + content {
                    continue;
                }
                let first = String::from_utf8_lossy(&bytes)
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_string();
                let body = if first.starts_with("POST /submit ") {
                    std::fs::write(
                        root.join("submission.json"),
                        &bytes[header..header + content],
                    )
                    .unwrap();
                    "ok".to_string()
                } else if first.starts_with("GET /second ") {
                    std::fs::write(root.join("second-requested"), b"actual HTTP navigation")
                        .unwrap();
                    "<!doctype html><title>MemoWeave browser second page</title><button aria-label='Second page reached'>Second page reached</button>".to_string()
                } else if first.starts_with("GET / ") {
                    format!(
                        r#"<!doctype html><meta charset="utf-8"><title>MemoWeave owned browser controls</title><style>body{{font:18px sans-serif;margin:30px}}input,button,a{{font:18px sans-serif;margin:10px;padding:10px}}pre{{white-space:pre-wrap}}</style><label>Draft name<input aria-label="Browser draft name" id="draft"></label><button aria-label="Preview browser draft" onclick="fetch('/submit',{{method:'POST',body:JSON.stringify({{name:document.getElementById('draft').value,public_reference:'FancyZones'}})}}).then(()=>document.getElementById('status').textContent='DRAFT_UPDATED')">Preview browser draft</button><a href="/second" aria-label="Read second page">Read second page</a><div id="status">NO_ACTION</div><input type="password" value="AUTHORED_BROWSER_PASSWORD" aria-label="AUTHORED_BROWSER_PASSWORD_LABEL"><button hidden>AUTHORED_BROWSER_HIDDEN_LABEL</button><pre>{article}</pre>"#
                    )
                } else {
                    String::new()
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        Self {
            stop,
            thread: Some(thread),
            address,
        }
    }
}
fn owned_window(pid: u32) -> Option<HWND> {
    struct Search {
        pid: u32,
        found: Option<HWND>,
    }
    unsafe extern "system" fn collect(window: HWND, param: LPARAM) -> BOOL {
        let search = unsafe { &mut *(param.0 as *mut Search) };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        if pid == search.pid && unsafe { IsWindowVisible(window) }.as_bool() {
            search.found = Some(window);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut search = Search { pid, found: None };
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&mut search as *mut _ as isize)) };
    search.found
}
#[test]
#[ignore = "actual Chrome, native UIA only for actions; independent loopback HTTP verification, no model/CDP"]
fn actual_browser_form_and_link_through_native_controls() {
    let chrome = PathBuf::from("C:/Program Files/Google/Chrome/Application/chrome.exe");
    assert!(chrome.is_file());
    let root = tempfile::tempdir().unwrap();
    let public = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/public/raw/microsoft-PowerToys/doc/specs/FancyZones-DCR.md"),
    )
    .unwrap();
    let server = Server::start(root.path().into(), public);
    let mut child = FixtureChild(
        Command::new(chrome)
            .creation_flags(0x08000000)
            .args([
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-extensions",
                "--disable-background-networking",
                "--disable-sync",
                "--force-renderer-accessibility",
                "--window-size=1000,780",
                "--window-position=50,40",
            ])
            .arg(format!(
                "--user-data-dir={}",
                root.path().join("browser-profile").display()
            ))
            .arg(format!("--app=http://{}/", server.address))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let window = wait(|| {
        assert!(child.0.try_wait().unwrap().is_none(), "owned Chrome exited");
        owned_window(child.0.id())
    });
    // Only the independently owned test browser is made topmost, matching SCR
    // native fixtures. Production never promotes arbitrary user windows.
    unsafe {
        SetWindowPos(
            window,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE,
        )
    }
    .unwrap();
    let _ = unsafe { SetForegroundWindow(window) };
    let lease = WindowChoice::snapshot(window.0 as usize as u64)
        .unwrap()
        .lease()
        .unwrap();
    wait(|| {
        lease
            .visibility()
            .ok()
            .filter(|(s, _)| *s == memoweave_capture_screen_windows::Visibility::Foreground)
    });
    let client = WindowControlClient::new(
        PathBuf::from(env!("CARGO_BIN_EXE_window-control-worker")),
        Duration::from_secs(5),
    )
    .unwrap();
    let request = |operation| ControlRequest {
        schema_version: 1,
        window: lease.identity().clone(),
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        operation,
    };
    let inspect = || match client
        .execute(
            &request(ControlOperation::Inspect),
            Arc::new(|_, _| true),
            &AtomicBool::new(false),
        )
        .unwrap()
        .result
    {
        ControlResult::Controls { controls, .. } => controls,
        _ => panic!("controls"),
    };
    let at = Instant::now();
    let controls = wait(|| {
        let controls = inspect();
        controls
            .iter()
            .any(|c| c.accessible_label == "Browser draft name")
            .then_some(controls)
    });
    assert!(
        controls
            .iter()
            .all(|c| !c.accessible_label.contains("AUTHORED_BROWSER_"))
    );
    let input = controls
        .iter()
        .find(|c| c.accessible_label == "Browser draft name")
        .unwrap()
        .clone();
    assert!(input.actions.iter().any(|a| a == "set_value"));
    let act = |target, action| {
        client
            .execute(
                &request(ControlOperation::Act { target, action }),
                Arc::new(|_, _| true),
                &AtomicBool::new(false),
            )
            .unwrap()
    };
    act(
        input,
        ControlAction::SetValue {
            text: "Public FancyZones browser draft 😀".into(),
        },
    );
    let submit = inspect()
        .into_iter()
        .find(|c| c.accessible_label == "Preview browser draft")
        .unwrap();
    act(submit, ControlAction::Invoke);
    let submission = wait(|| read(&root.path().join("submission.json")));
    assert_eq!(submission["name"], "Public FancyZones browser draft 😀");
    assert_eq!(submission["public_reference"], "FancyZones");
    let link = inspect()
        .into_iter()
        .find(|c| c.accessible_label == "Read second page")
        .unwrap();
    act(link, ControlAction::Invoke);
    wait(|| root.path().join("second-requested").exists().then_some(()));
    let second = wait(|| {
        let controls = inspect();
        controls
            .iter()
            .any(|c| c.accessible_label == "Second page reached")
            .then_some(controls)
    });
    let _ = unsafe { ShowWindow(window, SW_HIDE) };
    assert_eq!(
        client
            .execute(
                &request(ControlOperation::Inspect),
                Arc::new(|_, _| true),
                &AtomicBool::new(false)
            )
            .unwrap_err(),
        ControlError::Denied
    );
    let output =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/execution/window-controls");
    std::fs::create_dir_all(&output).unwrap();
    std::fs::write(output.join("browser.json"),serde_json::to_vec_pretty(&serde_json::json!({"actual_Chrome":true,"actual_native_UIA_actions":true,"CDP_or_browser_script_for_control":false,"actual_model_requests":0,"independent_loopback_HTTP_submission":submission,"actual_link_navigation_verified":true,"controls":controls,"second_page_controls":second,"hidden_browser_denied":true,"password_hidden_excluded":true,"elapsed_ms":at.elapsed().as_millis(),"owned_fixture_topmost_only":true,"whole_card_accepted":false})).unwrap()).unwrap();
    drop(lease);
    drop(child);
    drop(server);
}

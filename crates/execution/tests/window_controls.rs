#![cfg(windows)]
use memoweave_capture_screen_windows::native::{NativeWindowSession, WindowChoice};
use memoweave_domain::Epochs;
use memoweave_execution::window_control::*;
use serde_json::Value;
use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
struct Fixture {
    _child: FixtureChild,
    root: tempfile::TempDir,
    lease: NativeWindowSession,
    client: WindowControlClient,
}
struct FixtureChild(Child);
impl Drop for FixtureChild {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = Command::new("taskkill.exe")
                .creation_flags(0x08000000)
                .args(["/PID", &self.0.id().to_string(), "/T", "/F"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[path = "cases/window_control_browser.rs"]
mod browser;
fn wait<T>(mut work: impl FnMut() -> Option<T>) -> T {
    let at = Instant::now();
    loop {
        if let Some(value) = work() {
            return value;
        }
        assert!(
            at.elapsed() < Duration::from_secs(20),
            "bounded native fixture wait"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}
fn read(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let mut child = FixtureChild(
            Command::new("powershell.exe")
                .creation_flags(0x08000000)
                .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
                .arg(workspace.join("evals/modules/EXE/window-controls-fixture.ps1"))
                .arg("-FixtureRoot")
                .arg(root.path())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap(),
        );
        let ready = wait(|| {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "native fixture exited before readiness"
            );
            read(&root.path().join("ready.json"))
        });
        let choice = WindowChoice::snapshot(ready["hwnd"].as_u64().unwrap()).unwrap();
        let lease = choice.lease().unwrap();
        wait(|| {
            lease.visibility().ok().filter(|(state, _)| {
                *state == memoweave_capture_screen_windows::Visibility::Foreground
            })
        });
        std::thread::sleep(Duration::from_millis(300));
        let client = WindowControlClient::new(
            PathBuf::from(env!("CARGO_BIN_EXE_window-control-worker")),
            Duration::from_secs(3),
        )
        .unwrap();
        Self {
            _child: child,
            root,
            lease,
            client,
        }
    }
    fn request(&self, operation: ControlOperation) -> ControlRequest {
        ControlRequest {
            schema_version: 1,
            window: self.lease.identity().clone(),
            epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
            operation,
        }
    }
    fn inspect(&self) -> Vec<NativeControl> {
        match self
            .client
            .execute(
                &self.request(ControlOperation::Inspect),
                Arc::new(|_, _| true),
                &AtomicBool::new(false),
            )
            .unwrap()
            .result
        {
            ControlResult::Controls { controls, .. } => controls,
            _ => panic!("controls"),
        }
    }
    fn control(&self, label: &str, action: &str) -> NativeControl {
        self.inspect()
            .into_iter()
            .find(|control| {
                control.accessible_label == label && control.actions.iter().any(|v| v == action)
            })
            .unwrap_or_else(|| panic!("missing native control {label}/{action}"))
    }
    fn act(&self, target: NativeControl, action: ControlAction) -> ControlReply {
        self.client
            .execute(
                &self.request(ControlOperation::Act { target, action }),
                Arc::new(|_, _| true),
                &AtomicBool::new(false),
            )
            .unwrap()
    }
    fn state(&self, check: impl Fn(&Value) -> bool) -> Value {
        wait(|| read(&self.root.path().join("state.json")).filter(|v| check(v)))
    }
}
#[test]
#[ignore = "actual Windows UIA standard-controls fixture and fixed native helper; no model"]
fn actual_standard_controls_dispatch_and_independent_state() {
    let fixture = Fixture::new();
    let at = Instant::now();
    let controls = fixture.inspect();
    assert!(
        controls
            .iter()
            .all(|c| !c.accessible_label.contains("AUTHORED_"))
    );
    let input = fixture.control("Draft name", "set_value");
    fixture.act(
        input.clone(),
        ControlAction::SetValue {
            text: "Public FancyZones draft 😀".into(),
        },
    );
    fixture.state(|v| v["text"] == "Public FancyZones draft 😀");
    let mut forged = input;
    forged.accessible_label = "unobserved label".into();
    assert_eq!(
        fixture
            .client
            .execute(
                &fixture.request(ControlOperation::Act {
                    target: forged,
                    action: ControlAction::SetValue {
                        text: "FORGED".into()
                    }
                }),
                Arc::new(|_, _| true),
                &AtomicBool::new(false)
            )
            .unwrap_err(),
        ControlError::OutcomeUnknown
    );
    assert_eq!(
        read(&fixture.root.path().join("state.json")).unwrap()["text"],
        "Public FancyZones draft 😀"
    );
    let result = fixture.act(
        fixture.control("Preview draft", "invoke"),
        ControlAction::Invoke,
    );
    assert!(matches!(
        result.result,
        ControlResult::Dispatched {
            independently_verified: false,
            next_observation_required: true,
            ..
        }
    ));
    fixture.state(|v| v["clicks"] == 1 && v["status"] == "DRAFT_UPDATED");
    fixture.act(
        fixture.control("Include references", "toggle"),
        ControlAction::Toggle,
    );
    fixture.state(|v| v["checked"] == true);
    fixture.act(
        fixture.control("Use public specification", "select"),
        ControlAction::Select,
    );
    fixture.state(|v| v["selected"] == true);
    let scroll = fixture
        .inspect()
        .into_iter()
        .find(|c| c.role == 50008 && c.actions.iter().any(|v| v == "scroll_down"))
        .expect("native list scroll pattern");
    fixture.act(scroll, ControlAction::ScrollDown);
    fixture.state(|v| v["top_index"].as_u64().unwrap() > 0);
    let mut old = fixture.request(ControlOperation::Inspect);
    old.window.instance_nonce = "0".repeat(32);
    assert_eq!(
        fixture
            .client
            .execute(&old, Arc::new(|_, _| true), &AtomicBool::new(false))
            .unwrap_err(),
        ControlError::Denied
    );
    let copied = fixture.root.path().join("changed-helper.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_window-control-worker"), &copied).unwrap();
    let bound = WindowControlClient::new(copied.clone(), Duration::from_secs(3)).unwrap();
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(copied)
            .unwrap();
        file.write_all(b"changed").unwrap();
    }
    assert_eq!(
        bound
            .execute(
                &fixture.request(ControlOperation::Inspect),
                Arc::new(|_, _| true),
                &AtomicBool::new(false)
            )
            .unwrap_err(),
        ControlError::Unavailable
    );
    let mut read_times = vec![];
    for _ in 0..30 {
        let at = Instant::now();
        assert!(!fixture.inspect().is_empty());
        read_times.push(at.elapsed().as_secs_f64() * 1000.);
    }
    read_times.sort_by(f64::total_cmp);
    assert_eq!(
        fixture
            .client
            .execute(
                &fixture.request(ControlOperation::Inspect),
                Arc::new(|_, _| false),
                &AtomicBool::new(false)
            )
            .unwrap_err(),
        ControlError::Denied
    );
    let output =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/execution/window-controls");
    std::fs::create_dir_all(&output).unwrap();
    std::fs::write(output.join("native-controls.json"),serde_json::to_vec_pretty(&serde_json::json!({"actual_native_UIA":true,"actual_model_requests":0,"controls":controls,"five_action_patterns_independently_verified":true,"forged_descriptor_unchanged_state":true,"password_hidden_offscreen_excluded":true,"stale_window_and_native_gate_denied":true,"changed_helper_before_spawn_denied":true,"read_samples":30,"read_p50_ms":read_times[14],"read_p95_ms":read_times[28],"read_max_ms":read_times[29],"elapsed_ms":at.elapsed().as_millis(),"final_state":read(&fixture.root.path().join("state.json")),"whole_card_accepted":false})).unwrap()).unwrap();
}
#[test]
#[ignore = "actual UIA delayed provider and native child termination; no model"]
fn actual_blocked_provider_cancellation_and_timeout_join_helper() {
    let fixture = Fixture::new();
    std::fs::write(fixture.root.path().join("command"), "slow").unwrap();
    wait(|| {
        fixture
            .root
            .path()
            .join("slow-ready")
            .exists()
            .then_some(())
    });
    let cancel = Arc::new(AtomicBool::new(false));
    let bit = cancel.clone();
    let client = fixture.client.clone();
    let request = fixture.request(ControlOperation::Inspect);
    let call = std::thread::spawn(move || client.execute(&request, Arc::new(|_, _| true), &bit));
    wait(|| fixture.root.path().join("slow-seen").exists().then_some(()));
    let at = Instant::now();
    cancel.store(true, Ordering::Release);
    assert_eq!(call.join().unwrap().unwrap_err(), ControlError::Cancelled);
    let cancellation_ms = at.elapsed().as_secs_f64() * 1000.;
    assert!(
        cancellation_ms < 2000.,
        "native child should be joined, not the blocked remote provider"
    );
    // The deliberately blocked target provider may finish its already-received
    // Name request later. This is separate from the terminated owned helper.
    std::thread::sleep(Duration::from_millis(5200));
    let client = WindowControlClient::new(
        PathBuf::from(env!("CARGO_BIN_EXE_window-control-worker")),
        Duration::from_millis(250),
    )
    .unwrap();
    let at = Instant::now();
    assert_eq!(
        client
            .execute(
                &fixture.request(ControlOperation::Inspect),
                Arc::new(|_, _| true),
                &AtomicBool::new(false)
            )
            .unwrap_err(),
        ControlError::Timeout
    );
    let timeout_ms = at.elapsed().as_secs_f64() * 1000.;
    let output =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/execution/window-controls");
    std::fs::create_dir_all(&output).unwrap();
    std::fs::write(output.join("native-cancel.json"),serde_json::to_vec_pretty(&serde_json::json!({"actual_native_UIA_blocking_name_provider":true,"actual_model_requests":0,"cancellation_ms":cancellation_ms,"timeout_ms":timeout_ms,"target_provider_delay_ms":5000,"helper_kill_and_wait":true,"target_application_side_effects_not_rolled_back":true,"whole_card_accepted":false})).unwrap()).unwrap();
}

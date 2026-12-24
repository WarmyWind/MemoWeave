#![cfg(windows)]
use memoweave_app_runtime::desktop_root::DesktopRoot;
use memoweave_desktop::*;
use memoweave_domain::*;
use std::{
    path::Path,
    time::{Duration, Instant},
};
#[path = "cases/profile_capacity.rs"]
mod profile_capacity;
fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    dispatch(
        root,
        "main",
        "tauri://localhost",
        &IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        },
    )
}
fn epoch(root: &DesktopRoot) -> u64 {
    root.profile().policy().cache_stamp().unwrap().epochs.policy
}
fn memory(root: &DesktopRoot, enabled: bool) {
    ask(
        root,
        DesktopAction::SetMemorySettings {
            enabled,
            expected_policy: epoch(root),
        },
    )
    .unwrap();
}
fn state(root: &DesktopRoot) -> Option<ScreenCaptureState> {
    let DesktopView::ScreenCaptureStatus { input, .. } =
        ask(root, DesktopAction::GetScreenCaptureStatus {}).unwrap()
    else {
        panic!()
    };
    input
}
#[test]
fn native_screen_requires_exact_selection_memory_and_actual_components_without_grants() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    assert!(state(&root).is_none());
    let before = root.profile().storage().memory_seq().unwrap();
    assert!(
        ask(
            &root,
            DesktopAction::StartScreenWindow {
                selection: RunId::new(),
                expected_policy: epoch(&root)
            }
        )
        .is_err()
    );
    assert!(
        root.configure_screen_capture(Path::new("relative.exe"))
            .is_err()
    );
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .is_empty()
    );
    assert_eq!(before, root.profile().storage().memory_seq().unwrap());
    let forged = serde_json::json!({"schema_version":1,"request_id":RunId::new(),"action":{"kind":"start_screen_window","selection":RunId::new(),"expected_policy":1,"hwnd":1234}});
    assert!(serde_json::from_value::<IpcRequest>(forged).is_err());
}
#[test]
#[ignore = "actual public Win32 fixture, WGC, AppContainer OCR and NTFS sparse quota fixture"]
fn actual_running_window_stops_at_profile_budget_and_keeps_prior_text() {
    use profile_capacity::{LOGICAL_BUDGET_BYTES, sparse_capacity_file};

    let fixture = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_PUBLIC_SCREEN_FIXTURE").unwrap());
    let public: serde_json::Value = serde_json::from_slice(&std::fs::read(&fixture).unwrap()).unwrap();
    assert_eq!(public["public_fixture"], true);
    let hwnd = public["hwnd"].as_u64().unwrap();
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let python = std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap().into();
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    memory(&root, true);
    root.configure_image_text(&workspace, python).unwrap();
    root.configure_screen_capture(&workspace.join("target/debug/screen-worker.exe")).unwrap();
    let guard = sparse_capacity_file(root.profile().directory());
    let start = || {
        let option = root.stage_screen_window(hwnd).unwrap();
        ask(&root, DesktopAction::StartScreenWindow { selection: option.id, expected_policy: epoch(&root) })
    };
    guard.set_len(LOGICAL_BUDGET_BYTES).unwrap();
    let before = epoch(&root);
    assert_eq!(start().unwrap_err().code, "profile_budget_reached");
    assert_eq!(epoch(&root), before);
    assert!(state(&root).is_none());
    guard.set_len(0).unwrap();
    start().unwrap();

    let wait = |check: &dyn Fn(&ScreenCaptureState) -> bool| {
        let until = Instant::now() + Duration::from_secs(65);
        loop {
            let window = state(&root).unwrap();
            if check(&window) {
                break window;
            }
            assert!(!window.input_stopped || window.cleanup_pending, "window stopped: {window:?}");
            assert!(Instant::now() < until, "window state: {window:?}");
            std::thread::sleep(Duration::from_millis(30));
        }
    };
    let running = wait(&|window| window.parsed_frames > 0 && !window.input_stopped);
    let source = running.last_source.unwrap();
    let reached = Instant::now();
    guard.set_len(LOGICAL_BUDGET_BYTES).unwrap();
    // A changed document gives WGC a new frame for the storage boundary.
    let changed = serde_json::json!({"id": RunId::new(), "action": "document", "index": 1});
    std::fs::write(fixture.with_file_name("control.json"), changed.to_string()).unwrap();
    let blocked = wait(&|window| window.input_stopped && !window.cleanup_pending);
    let stop_ms = reached.elapsed().as_millis();
    assert_eq!(blocked.state, "storage_blocked");
    assert_eq!(blocked.stored_frames, running.stored_frames);
    assert_eq!(blocked.last_source.as_ref(), Some(&source));
    assert!(!root.imported_source(&source).unwrap().1.units.is_empty());
    assert_eq!(start().unwrap_err().code, "profile_budget_reached");
    guard.set_len(0).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(state(&root).unwrap().frames, blocked.frames);
    start().unwrap();
    wait(&|window| window.stored_frames > 0 && !window.input_stopped);
    ask(&root, DesktopAction::StopScreenCapture {}).unwrap();
    wait(&|window| window.input_stopped && !window.cleanup_pending);
    println!("SCREEN_CAPACITY actual_wgc=true actual_sparse_ntfs=true baseline_stored={} blocked_stored={} blocked_processing_failures={} stop_ms={stop_ms} start_denials=2 existing_ocr_source_readable=true explicit_restart=true", running.stored_frames, blocked.stored_frames, blocked.processing_failures);
}

#[test]
#[ignore = "actual owned public Win32 window -> WGC -> default Root ING -> local OCR -> RET; focus, minimize, revoke, pixel deletion and cold reopen"]
fn actual_default_screen_public_documents_visibility_revoke_and_cold_text() {
    use std::os::windows::process::CommandExt;
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let ready = fixture.path().join("ready.json");
    let control = fixture.path().join("control.json");
    struct Player(std::process::Child);
    impl Drop for Player {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let log = std::fs::File::create(fixture.path().join("fixture.log")).unwrap();
    let _player = Player(
        std::process::Command::new(workspace.join(".venv/Scripts/python.exe"))
            .arg(workspace.join("tools/build/screen-public-window.py"))
            .args([
                "--ready",
                ready.to_str().unwrap(),
                "--control",
                control.to_str().unwrap(),
                "--seconds",
                "180",
                "--activate",
            ])
            .creation_flags(0x08000000)
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap(),
    );
    let until = Instant::now() + Duration::from_secs(15);
    while !ready.exists() {
        assert!(
            Instant::now() < until,
            "public fixture failed: {}",
            std::fs::read_to_string(fixture.path().join("fixture.log")).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(30));
    }
    let public: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&ready).unwrap()).unwrap();
    let hwnd = public["hwnd"].as_u64().unwrap();
    let command = |action: &str, index: usize| {
        std::fs::write(
            &control,
            serde_json::json!({"id":RunId::new(),"action":action,"index":index}).to_string(),
        )
        .unwrap();
    };
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    memory(&root, true);
    let setup = Instant::now();
    root.configure_image_text(&workspace, python).unwrap();
    let setup_ms = setup.elapsed().as_secs_f64() * 1000.;
    root.configure_screen_capture(&workspace.join("target/debug/screen-worker.exe"))
        .unwrap();
    let DesktopView::ScreenWindows { options, .. } =
        ask(&root, DesktopAction::ListScreenWindows {}).unwrap()
    else {
        panic!()
    };
    assert!(
        options
            .iter()
            .any(|o| o.label.contains("MemoWeave public PowerToys document"))
    );
    let selected = root.stage_screen_window(hwnd).unwrap();
    assert!(state(&root).is_none());
    ask(
        &root,
        DesktopAction::StartScreenWindow {
            selection: selected.id,
            expected_policy: epoch(&root),
        },
    )
    .unwrap();
    let start = Instant::now();
    let mut samples = vec![];
    loop {
        let s = state(&root).unwrap();
        samples.push(serde_json::json!({"elapsed_ms":start.elapsed().as_millis(),"state":s}));
        if s.parsed_frames >= 1 {
            break;
        }
        assert!(
            !s.input_stopped && start.elapsed() < Duration::from_secs(35),
            "actual screen OCR unavailable: {s:?}"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    let first_ms = start.elapsed().as_secs_f64() * 1000.;
    let first = state(&root).unwrap();
    let source = first.last_source.clone().unwrap();
    let results:Vec<String>=root.profile().storage().read_view().query(|c|c.query_map("SELECT result_json FROM sto_jobs WHERE state='succeeded' AND json_extract(spec_json,'$.kind')='scr.visible.process' ORDER BY enqueued_ms",[],|r|r.get(0))).unwrap();
    let receipt: serde_json::Value = serde_json::from_str(&results[0]).unwrap();
    assert!(receipt["observations"]["observed_units"].as_u64().unwrap() > 0);
    let episode: EntityId =
        serde_json::from_value(receipt["observations"]["episodes"][0].clone()).unwrap();
    let observation = root.observed_episode(episode).unwrap();
    let DesktopView::WorkObservations { items, .. } =
        ask(&root, DesktopAction::ListWorkObservations { after: None }).unwrap()
    else {
        panic!()
    };
    assert!(items.iter().any(|i| i.id == episode));
    let DesktopView::WorkObservationDetail { units, .. } =
        ask(&root, DesktopAction::ReadWorkObservation { episode }).unwrap()
    else {
        panic!()
    };
    assert!(
        units
            .iter()
            .any(|u| u.text.to_lowercase().contains("fancyzones"))
    );
    assert!(units.iter().all(|u| !u.original_available));
    assert!(observation.summary.is_none() && observation.record.topic_key.is_none());
    assert!(
        observation
            .record
            .episode
            .observations
            .iter()
            .all(|r| r.source == source)
    );
    let (record, view) = root.imported_source(&source).unwrap();
    assert_eq!(record.kind, SourceKind::Screen);
    let text = view
        .units
        .iter()
        .map(|u| u.text.clone())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.to_lowercase().contains("fancyzones"),
        "actual OCR missing public heading"
    );
    assert!(!text.contains("MEMOWEAVE_OFFSCREEN_CANARY"));
    assert!(matches!(
        record.availability.image,
        memoweave_ingestion::Availability::Unavailable {
            reason: memoweave_ingestion::UnavailableReason::Expired
        }
    ));
    let blobs: Vec<i64> = root
        .profile()
        .storage()
        .read_view()
        .query(|c| {
            c.query_map(
                "SELECT count(*) FROM ing_sources WHERE blob_json IS NOT NULL",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(blobs, vec![0]);
    assert!(!root.search_work_text("FancyZones").unwrap().hits.is_empty());
    command("peer", 0);
    std::thread::sleep(Duration::from_millis(1400));
    let peer = state(&root).unwrap();
    assert_eq!(peer.state, "waiting_window");
    let DesktopView::Status { status: peer_status } =
        ask(&root, DesktopAction::GetStatus {}).unwrap()
    else {
        panic!("status")
    };
    let peer_screen = peer_status
        .sources
        .iter()
        .find(|s| s.id == "screen")
        .unwrap();
    assert_eq!(peer_screen.state, Readiness::WaitingAck);
    assert_eq!(peer_screen.detail, "等待获准窗口回到前台且完整可见");
    let paused = peer.frames;
    std::thread::sleep(Duration::from_millis(1400));
    assert_eq!(state(&root).unwrap().frames, paused);
    command("foreground", 0);
    let until = Instant::now() + Duration::from_secs(20);
    while state(&root).unwrap().parsed_frames <= first.parsed_frames {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(100));
    }
    command("minimize", 0);
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(state(&root).unwrap().state, "waiting_window");
    command("document", 1);
    std::thread::sleep(Duration::from_millis(150));
    let before = state(&root).unwrap().parsed_frames;
    command("foreground", 0);
    let until = Instant::now() + Duration::from_secs(20);
    while state(&root).unwrap().parsed_frames <= before {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(100));
    }
    let changed = state(&root).unwrap();
    let (_, view) = root
        .imported_source(changed.last_source.as_ref().unwrap())
        .unwrap();
    assert!(!view.units.is_empty());
    let old_stream = changed.last_source.as_ref().unwrap().stream_id;
    let grants = serde_json::to_value(root.profile().policy().snapshot().unwrap().grants).unwrap();
    let pause_started = Instant::now();
    let DesktopView::CaptureControl { control: paused } =
        ask(&root, DesktopAction::PauseAllCapture {}).unwrap()
    else {
        panic!("screen pause")
    };
    assert!(
        paused
            .endpoints
            .iter()
            .any(|source| source.id == "pc-screen" && source.included)
    );
    let until = Instant::now() + Duration::from_secs(15);
    let paused_frames = loop {
        let input = state(&root).unwrap();
        if input.input_stopped && !input.cleanup_pending {
            break input.frames;
        }
        assert!(
            Instant::now() < until,
            "screen pause did not finish: {input:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    let pause_ms = pause_started.elapsed().as_secs_f64() * 1000.;
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(state(&root).unwrap().frames, paused_frames);
    let resume_started = Instant::now();
    let DesktopView::CaptureControl { control: restored } = ask(
        &root,
        DesktopAction::ResumePausedCapture {
            expected_version: paused.version,
        },
    )
    .unwrap() else {
        panic!("screen resume")
    };
    assert!(
        restored
            .endpoints
            .iter()
            .any(|source| source.id == "pc-screen" && source.error.is_none())
    );
    let until = Instant::now() + Duration::from_secs(30);
    let resumed = loop {
        let input = state(&root).unwrap();
        if input.parsed_frames > 0 {
            break input;
        }
        assert!(
            !input.input_stopped && Instant::now() < until,
            "resumed window did not produce local OCR: {input:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_ne!(resumed.last_source.unwrap().stream_id, old_stream);
    assert_eq!(
        serde_json::to_value(root.profile().policy().snapshot().unwrap().grants).unwrap(),
        grants
    );
    eprintln!(
        "SCR_DEFAULT_PAUSE real_wgc_ocr=true pause_ms={pause_ms:.2} resume_to_ocr_ms={:.2} new_stream=true grants_unchanged=true",
        resume_started.elapsed().as_secs_f64() * 1000.
    );
    let at = Instant::now();
    ask(&root, DesktopAction::StopScreenCapture {}).unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    while !state(&root).unwrap().input_stopped {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
    let stop_ms = at.elapsed().as_secs_f64() * 1000.;
    let frames = state(&root).unwrap().frames;
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(state(&root).unwrap().frames, frames);
    let selected = root.stage_screen_window(hwnd).unwrap();
    ask(
        &root,
        DesktopAction::StartScreenWindow {
            selection: selected.id,
            expected_policy: epoch(&root),
        },
    )
    .unwrap();
    let at = Instant::now();
    memory(&root, false);
    assert!(root.observed_episode(episode).is_err());
    assert!(ask(&root, DesktopAction::ListWorkObservations { after: None }).is_err());
    assert!(ask(&root, DesktopAction::ReadWorkObservation { episode }).is_err());
    memory(&root, true);
    let until = Instant::now() + Duration::from_secs(3);
    while !state(&root).unwrap().input_stopped {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
    let restriction_ms = at.elapsed().as_secs_f64() * 1000.;
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .iter()
            .all(|g| g.permission != memoweave_policy::Permission::Cloud)
    );
    let selected = root.stage_screen_window(hwnd).unwrap();
    ask(
        &root,
        DesktopAction::StartScreenWindow {
            selection: selected.id,
            expected_policy: epoch(&root),
        },
    )
    .unwrap();
    let until = Instant::now() + Duration::from_secs(8);
    while state(&root).unwrap().frames == 0 {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
    let current = state(&root).unwrap();
    assert!(!current.input_stopped);
    let at = Instant::now();
    drop(root);
    let drop_ms = at.elapsed().as_secs_f64() * 1000.;
    let cold = DesktopRoot::open(dir.path(), None).unwrap();
    assert!(
        !cold
            .observed_episode(episode)
            .unwrap()
            .record
            .episode
            .observations
            .is_empty()
    );
    assert!(state(&cold).is_none());
    assert!(!cold.imported_source(&source).unwrap().1.units.is_empty());
    assert!(!cold.search_work_text("FancyZones").unwrap().hits.is_empty());
    let out = workspace.join("artifacts/screen/default-capture.json");
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    std::fs::write(out,serde_json::to_vec_pretty(&serde_json::json!({"actual_default_root":true,"actual_und_observations":true,"observed_episode":episode,"actual_wgc":true,"actual_local_ocr":true,"public_fixture":public,"no_microphone_or_audio":true,"offscreen_canary_absent":true,"ordinary_pixels_deleted":true,"focus_loss_stops_new_frames":true,"minimized_waits":true,"memory_off_on_no_reopen":true,"cold_text_without_models":true,"setup_ms":setup_ms,"first_frame_text_ms":first_ms,"stop_ms":stop_ms,"restriction_ms":restriction_ms,"drop_ms":drop_ms,"last_completed_capture":changed,"first_completed_capture":first,"final":current,"samples":samples,"MVP_complete":false})).unwrap()).unwrap();
}

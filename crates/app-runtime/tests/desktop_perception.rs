#![cfg(windows)]
#[path = "cases/desktop_joint_soak.rs"]
mod soak;

use memoweave_app_runtime::desktop_root::DesktopRoot;
use memoweave_desktop::*;
use memoweave_domain::*;
use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
fn ask(root: &DesktopRoot, action: DesktopAction) -> DesktopView {
    request(root, action).unwrap()
}
fn request(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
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
    );
}
fn screen(root: &DesktopRoot) -> ScreenCaptureState {
    let DesktopView::ScreenCaptureStatus { input, .. } =
        ask(root, DesktopAction::GetScreenCaptureStatus {})
    else {
        panic!()
    };
    input.unwrap()
}
fn audio(root: &DesktopRoot) -> AudioCaptureState {
    let DesktopView::AudioCaptureStatus { mut inputs, .. } =
        ask(root, DesktopAction::GetAudioCaptureStatus {})
    else {
        panic!()
    };
    inputs.remove(0)
}
struct Owned(std::process::Child);
impl Drop for Owned {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn spawn(python: &Path, script: &Path, arguments: &[&str], log: &Path) -> Owned {
    let output = std::fs::File::create(log).unwrap();
    Owned(
        std::process::Command::new(python)
            .arg(script)
            .args(arguments)
            .creation_flags(0x08000000)
            .stdout(output.try_clone().unwrap())
            .stderr(output)
            .spawn()
            .unwrap(),
    )
}
fn ready(path: &Path, log: &Path) -> serde_json::Value {
    let until = Instant::now() + Duration::from_secs(15);
    while !path.exists() {
        assert!(
            Instant::now() < until,
            "fixture failed: {}",
            std::fs::read_to_string(log).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(30));
    }
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}
fn percentile(mut values: Vec<u64>, percent: usize) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    values.sort();
    Some(values[(values.len() * percent).div_ceil(100).saturating_sub(1)])
}
#[test]
#[ignore = "actual 90-second joint default Root WASAPI and WGC, 14 public audio clips, two public documents, local VAD/ASR/OCR and shared STO/ING/RET"]
fn actual_audio_screen_joint_default_profile_with_public_workload() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let player_ready = fixture.path().join("audio.json");
    let player_log = fixture.path().join("audio.log");
    let _player = spawn(
        &python,
        &workspace.join("tools/build/perception-public-player.py"),
        &[
            "--ready",
            player_ready.to_str().unwrap(),
            "--seconds",
            "240",
        ],
        &player_log,
    );
    let public_audio = ready(&player_ready, &player_log);
    let window_ready = fixture.path().join("window.json");
    let window_log = fixture.path().join("window.log");
    let control = fixture.path().join("control.json");
    let _window = spawn(
        &workspace.join(".venv/Scripts/python.exe"),
        &workspace.join("tools/build/screen-public-window.py"),
        &[
            "--ready",
            window_ready.to_str().unwrap(),
            "--control",
            control.to_str().unwrap(),
            "--seconds",
            "240",
            "--activate",
        ],
        &window_log,
    );
    let public_window = ready(&window_ready, &window_log);
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    memory(&root, true);
    let setup = Instant::now();
    root.configure_image_text(&workspace, python.clone())
        .unwrap();
    root.configure_import_speech(&workspace, python).unwrap();
    root.configure_screen_capture(&workspace.join("target/debug/screen-worker.exe"))
        .unwrap();
    let setup_ms = setup.elapsed().as_secs_f64() * 1000.;
    let selected = root
        .stage_audio_process(public_audio["pid"].as_u64().unwrap().try_into().unwrap())
        .unwrap();
    ask(
        &root,
        DesktopAction::StartAudioInput {
            selection: selected.id,
            expected_policy: epoch(&root),
        },
    );
    let selected = root
        .stage_screen_window(public_window["hwnd"].as_u64().unwrap())
        .unwrap();
    ask(
        &root,
        DesktopAction::StartScreenWindow {
            selection: selected.id,
            expected_policy: epoch(&root),
        },
    );
    let start = Instant::now();
    let mut phase = 0;
    let mut samples = vec![];
    while start.elapsed() < Duration::from_secs(90) {
        let next = (start.elapsed().as_secs() / 15) as usize;
        if next > phase {
            phase = next;
            std::fs::write(
                &control,
                serde_json::json!({"id":RunId::new(),"action":"document","index":phase%2})
                    .to_string(),
            )
            .unwrap();
        }
        let a = audio(&root);
        let s = screen(&root);
        samples.push(
            serde_json::json!({"elapsed_ms":start.elapsed().as_millis(),"audio":a,"screen":s}),
        );
        assert!(
            !a.input_stopped && !s.input_stopped,
            "an input stopped during joint capture"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    let duration_seconds = start.elapsed().as_secs_f64();
    let before_audio = audio(&root);
    let before_screen = screen(&root);
    let jobs_during:Vec<(String,String,Option<String>)>=root.profile().storage().read_view().query(|c|c.query_map("SELECT spec_json,state,result_json FROM sto_jobs ORDER BY enqueued_ms",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))).unwrap();
    let diagnostic=workspace.join("artifacts/perception/default-joint-observed.json");std::fs::create_dir_all(diagnostic.parent().unwrap()).unwrap();std::fs::write(diagnostic,serde_json::to_vec_pretty(&serde_json::json!({"audio":before_audio,"screen":before_screen,"jobs":jobs_during,"samples":samples})).unwrap()).unwrap();
    assert!(
        before_audio.stored_chunks >= 6 && before_audio.recognized_units >= 6,
        "audio throughput {before_audio:?}"
    );
    assert!(
        before_screen.parsed_frames >= 5,
        "screen throughput {before_screen:?}"
    );
    assert_eq!(
        before_audio.processing_failures, 0,
        "joint audio processing failures"
    );
    assert_eq!(
        before_screen.processing_failures, 0,
        "joint screen processing failures"
    );
    let at = Instant::now();
    ask(
        &root,
        DesktopAction::StopAudioInput {
            input: AudioInputKind::Computer,
        },
    );
    ask(&root, DesktopAction::StopScreenCapture {});
    let until = Instant::now() + Duration::from_secs(5);
    while !audio(&root).input_stopped
        || audio(&root).cleanup_pending
        || !screen(&root).input_stopped
    {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
    let stop_ms = at.elapsed().as_secs_f64() * 1000.;
    let stopped_audio = audio(&root);
    let stopped_screen = screen(&root);
    assert_eq!(
        stopped_audio.processing_failures, 0,
        "explicit stop is cancellation, not a failed parser"
    );
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(audio(&root).frames, stopped_audio.frames);
    assert_eq!(screen(&root).frames, stopped_screen.frames);
    let records: Vec<String> = root
        .profile()
        .storage()
        .read_view()
        .query(|c| {
            c.query_map(
                "SELECT current_json FROM ing_sources ORDER BY recorded_ms",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    let records = records
        .iter()
        .map(|r| serde_json::from_str::<memoweave_ingestion::SourceRecord>(r).unwrap())
        .collect::<Vec<_>>();
    assert!(
        records
            .iter()
            .all(|s| matches!(s.kind, SourceKind::Screen | SourceKind::SystemAudio))
    );
    let mut text_sources = 0;
    let mut samples_stored = 0u64;
    let mut cold_sources = vec![];
    for source in &records {
        let (_, view) = root.imported_source(&source.source).unwrap();
        if view.units.iter().any(|u| !u.text.trim().is_empty()) {
            text_sources += 1;
            cold_sources.push(source.source.clone());
        }
        for extension in &view.extensions {
            if extension.namespace == "WAC.capture" {
                samples_stored += extension.payload["capture"]["chunk"]["original_frames"]
                    .as_u64()
                    .unwrap_or(0);
            }
        }
    }
    assert!(text_sources >= 10);
    assert!(!root.search_work_text("FancyZones").unwrap().hits.is_empty());
    let rows:Vec<(String,String,Option<String>)>=root.profile().storage().read_view().query(|c|c.query_map("SELECT json_extract(spec_json,'$.kind'),state,result_json FROM sto_jobs WHERE json_extract(spec_json,'$.kind') IN('wac.audio.process','scr.visible.process')",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))).unwrap();
    let mut audio_ms = vec![];
    let mut screen_ms = vec![];
    let mut states = std::collections::BTreeMap::<String, u64>::new();
    for (kind, state, result) in &rows {
        *states.entry(format!("{kind}:{state}")).or_default() += 1;
        if state == "succeeded" {
            let v: serde_json::Value = serde_json::from_str(result.as_ref().unwrap()).unwrap();
            let value = v["processing_ms"].as_u64().unwrap();
            if kind == "wac.audio.process" {
                audio_ms.push(value)
            } else {
                screen_ms.push(value)
            }
        }
    }
    assert!(audio_ms.len() >= 6 && screen_ms.len() >= 5);
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .iter()
            .all(|g| g.permission != memoweave_policy::Permission::Cloud)
    );
    drop(root);
    let cold = DesktopRoot::open(dir.path(), None).unwrap();
    for s in &cold_sources {
        assert!(!cold.imported_source(s).unwrap().1.units.is_empty())
    }
    assert!(!cold.search_work_text("FancyZones").unwrap().hits.is_empty());
    let report = serde_json::json!({"actual_default_joint_capture":true,"duration_seconds":duration_seconds,"setup_ms":setup_ms,"stop_ms":stop_ms,"public_audio":public_audio,"public_window":public_window,"before_audio":before_audio,"before_screen":before_screen,"stopped_audio":stopped_audio,"stopped_screen":stopped_screen,"stored_native_audio_frames":samples_stored,"captured_not_stored_native_audio_frames":stopped_audio.frames.saturating_sub(samples_stored),"audio_metric_scope":"Local VAD/ASR service work, excluding native capture, block accumulation, resampling, initial persistence and lexical indexing.","screen_metric_scope":"Post-ingestion OCR/pixel cleanup/index job work; excludes WGC and initial source persistence.","text_sources":text_sources,"cold_text_sources":cold_sources.len(),"job_states":states,"audio_ms":audio_ms,"screen_ms":screen_ms,"audio_processing_p50_ms":percentile(audio_ms.clone(),50),"audio_processing_p95_ms":percentile(audio_ms.clone(),95),"screen_processing_p50_ms":percentile(screen_ms.clone(),50),"screen_processing_p95_ms":percentile(screen_ms.clone(),95),"samples":samples,"MVP_complete":false,"limits":"One process audio tree and one visible window, 90s debug load replay. Cut/repeated public speech clips are not natural conversations; source/gap accounting is not a complete coverage ledger, and this does not measure joint business understanding quality."});
    let out = workspace.join("artifacts/perception/default-joint.json");
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    std::fs::write(out, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
}

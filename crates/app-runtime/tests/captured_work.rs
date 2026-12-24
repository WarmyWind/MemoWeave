#![cfg(windows)]
use memoweave_app_runtime::desktop_root::DesktopRoot;
use memoweave_desktop::*;
use memoweave_domain::*;
use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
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
struct Owned(std::process::Child);
impl Drop for Owned {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &self.0.id().to_string(), "/T", "/F"])
                .creation_flags(0x08000000)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
        let _ = self.0.wait();
    }
}
fn ready(path: &Path) -> serde_json::Value {
    let until = Instant::now() + Duration::from_secs(15);
    while !path.exists() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(30));
    }
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}
fn screen(root: &DesktopRoot) -> ScreenCaptureState {
    let DesktopView::ScreenCaptureStatus { input, .. } =
        ask(root, DesktopAction::GetScreenCaptureStatus {}).unwrap()
    else {
        panic!()
    };
    input.unwrap()
}
#[test]
fn generic_work_commands_refuse_untrusted_capture_references_before_models_or_writes() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let source = SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 1,
    };
    let revision = RevisionRef {
        entity_id: EntityId::new(),
        revision_id: RevisionId::new(),
        number: 1,
    };
    let before = root.profile().storage().memory_seq().unwrap();
    assert!(
        ask(
            &root,
            DesktopAction::ProcessWorkSource {
                source,
                expected_revision: revision,
                expected_policy: epoch(&root)
            }
        )
        .is_err()
    );
    assert_eq!(before, root.profile().storage().memory_seq().unwrap());
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .is_empty()
    );
}
#[test]
#[ignore = "actual authored Chinese work window -> WGC/OCR -> local Qwen -> real TSK review; no imported text shortcut, no Agent or automatic task acceptance"]
fn actual_captured_window_work_note_becomes_review_candidate_only_after_local_analysis() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let fixture = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let note = fixture.path().join("work-note.txt");
    let text = "林工：\r\n请在2026年11月18日下午三点前，\r\n整理灯塔项目的验收预算表初稿，\r\n金额按原始凭证核对。\r\n不要把草稿当成已提交。";
    std::fs::write(&note, text).unwrap();
    let ready_file = fixture.path().join("ready.json");
    let control = fixture.path().join("control.json");
    let log = std::fs::File::create(fixture.path().join("fixture.log")).unwrap();
    let _window = Owned(
        std::process::Command::new(workspace.join(".venv/Scripts/python.exe"))
            .arg(workspace.join("tools/build/screen-public-window.py"))
            .args([
                "--ready",
                ready_file.to_str().unwrap(),
                "--control",
                control.to_str().unwrap(),
                "--work-note",
                note.to_str().unwrap(),
                "--seconds",
                "300",
                "--activate",
            ])
            .creation_flags(0x08000000)
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap(),
    );
    let fixture_ready = ready(&ready_file);
    assert!(
        fixture_ready["authored_controlled_fixture"]
            .as_bool()
            .unwrap()
    );
    assert!(!fixture_ready["public_fixture"].as_bool().unwrap());
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: epoch(&root),
        },
    )
    .unwrap();
    ask(
        &root,
        DesktopAction::SetOwnerProfile {
            display_name: "林工".into(),
            expected_revision: None,
            expected_policy: epoch(&root),
        },
    )
    .unwrap();
    let setup = Instant::now();
    root.configure_image_text(&workspace, python.clone())
        .unwrap();
    root.configure_work_understanding(&workspace, python)
        .unwrap();
    root.configure_screen_capture(&workspace.join("target/debug/screen-worker.exe"))
        .unwrap();
    let setup_ms = setup.elapsed().as_secs_f64() * 1000.;
    let selected = root
        .stage_screen_window(fixture_ready["hwnd"].as_u64().unwrap())
        .unwrap();
    ask(
        &root,
        DesktopAction::StartScreenWindow {
            selection: selected.id,
            expected_policy: epoch(&root),
        },
    )
    .unwrap();
    let start = Instant::now();
    while screen(&root).parsed_frames == 0 {
        assert!(start.elapsed() < Duration::from_secs(35));
        std::thread::sleep(Duration::from_millis(100));
    }
    let source = screen(&root).last_source.unwrap();
    ask(&root, DesktopAction::StopScreenCapture {}).unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    while !screen(&root).input_stopped {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
    let (record, view) = root.imported_source(&source).unwrap();
    assert_eq!(record.kind, SourceKind::Screen);
    let projection = memoweave_ingestion::import_media::image_text_projection(&view)
        .unwrap()
        .unwrap();
    assert!(
        projection.text.contains("林工") && projection.text.contains("预算"),
        "actual OCR must retain the task text"
    );
    let at = Instant::now();
    let DesktopView::WorkProcessed {
        receipt,
        candidates,
    } = ask(
        &root,
        DesktopAction::ProcessWorkSource {
            source: source.clone(),
            expected_revision: record.revision.clone(),
            expected_policy: epoch(&root),
        },
    )
    .unwrap()
    else {
        panic!()
    };
    let analysis_ms = at.elapsed().as_secs_f64() * 1000.;
    assert_eq!(receipt.processed_units, 1);
    assert_eq!(
        candidates.len(),
        1,
        "actual captured-work proposal: {candidates:?}"
    );
    let DesktopView::WorkQueue { tasks, .. } = ask(
        &root,
        DesktopAction::GetWorkQueue {
            task_after: None,
            candidate_after: None,
        },
    )
    .unwrap() else {
        panic!()
    };
    assert!(tasks.is_empty(), "background analysis cannot accept a task");
    let mut stale = record.revision.clone();
    stale.number = stale.number.saturating_sub(1);
    let before = root.profile().storage().memory_seq().unwrap();
    assert!(
        ask(
            &root,
            DesktopAction::ProcessWorkSource {
                source: source.clone(),
                expected_revision: stale,
                expected_policy: epoch(&root)
            }
        )
        .is_err()
    );
    assert_eq!(before, root.profile().storage().memory_seq().unwrap());
    let DesktopView::TaskCandidatePreview { token, quote, .. } = ask(
        &root,
        DesktopAction::PreviewTaskCandidate {
            candidate: candidates[0].id,
            decision: TaskReviewChoice::Confirm,
        },
    )
    .unwrap() else {
        panic!()
    };
    assert!(projection.text.contains(&quote));
    ask(&root, DesktopAction::ApplyTaskCandidate { token }).unwrap();
    let DesktopView::WorkQueue { tasks, .. } = ask(
        &root,
        DesktopAction::GetWorkQueue {
            task_after: None,
            candidate_after: None,
        },
    )
    .unwrap() else {
        panic!()
    };
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].state, "pending");
    let before = root.profile().storage().memory_seq().unwrap();
    for (date, time) in [
        ("2026-02-30", Some("15:00")),
        ("2026-11-18", Some("25:00")),
        ("2026-1-18", None),
    ] {
        assert!(
            ask(
                &root,
                DesktopAction::SetWorkTaskDeadline {
                    task: tasks[0].revision.clone(),
                    date: date.into(),
                    time: time.map(str::to_owned),
                    expected_policy: epoch(&root)
                }
            )
            .is_err()
        );
    }
    assert_eq!(before, root.profile().storage().memory_seq().unwrap());
    let at = Instant::now();
    let DesktopView::WorkTaskChanged {
        task: corrected_due,
    } = ask(
        &root,
        DesktopAction::SetWorkTaskDeadline {
            task: tasks[0].revision.clone(),
            date: "2026-11-18".into(),
            time: Some("15:00".into()),
            expected_policy: epoch(&root),
        },
    )
    .unwrap()
    else {
        panic!()
    };
    let due_change_ms = at.elapsed().as_secs_f64() * 1000.;
    assert!(corrected_due.due_confirmed);
    assert_eq!(corrected_due.due_display, "2026-11-18T15:00:00+08:00");
    assert_eq!(corrected_due.state, "pending");
    let before = root.profile().storage().memory_seq().unwrap();
    assert!(
        ask(
            &root,
            DesktopAction::SetWorkTaskDeadline {
                task: tasks[0].revision.clone(),
                date: "2026-11-19".into(),
                time: None,
                expected_policy: epoch(&root)
            }
        )
        .is_err()
    );
    assert_eq!(before, root.profile().storage().memory_seq().unwrap());
    ask(
        &root,
        DesktopAction::ProcessWorkSource {
            source: source.clone(),
            expected_revision: record.revision.clone(),
            expected_policy: epoch(&root),
        },
    )
    .unwrap();
    let DesktopView::WorkQueue {
        tasks: after_reanalysis,
        ..
    } = ask(
        &root,
        DesktopAction::GetWorkQueue {
            task_after: None,
            candidate_after: None,
        },
    )
    .unwrap()
    else {
        panic!()
    };
    assert_eq!(after_reanalysis.len(), 1);
    assert!(after_reanalysis[0].due_confirmed);
    assert_eq!(after_reanalysis[0].due_display, corrected_due.due_display);
    // A real process-audio source takes the same analysis port. Public general
    // speech is a negative case, not another authored assignment.
    let python = PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    root.configure_import_speech(&workspace, python.clone())
        .unwrap();
    let audio_ready = fixture.path().join("audio-ready.json");
    let _player = Owned(
        std::process::Command::new(&python)
            .arg(workspace.join("tools/build/audio-public-player.py"))
            .args(["--ready", audio_ready.to_str().unwrap(), "--seconds", "90"])
            .creation_flags(0x08000000)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let public_audio = ready(&audio_ready);
    let selected = root
        .stage_audio_process(public_audio["pid"].as_u64().unwrap().try_into().unwrap())
        .unwrap();
    ask(
        &root,
        DesktopAction::StartAudioInput {
            selection: selected.id,
            expected_policy: epoch(&root),
        },
    )
    .unwrap();
    let until = Instant::now() + Duration::from_secs(35);
    loop {
        let DesktopView::AudioCaptureStatus { inputs, .. } =
            ask(&root, DesktopAction::GetAudioCaptureStatus {}).unwrap()
        else {
            panic!()
        };
        if inputs[0].recognized_units > 0 {
            break;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(100));
    }
    ask(
        &root,
        DesktopAction::StopAudioInput {
            input: AudioInputKind::Computer,
        },
    )
    .unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let DesktopView::AudioCaptureStatus { inputs, .. } =
            ask(&root, DesktopAction::GetAudioCaptureStatus {}).unwrap()
        else {
            panic!()
        };
        if inputs[0].input_stopped && !inputs[0].cleanup_pending {
            break;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    let rows:Vec<String>=root.profile().storage().read_view().query(|c|c.query_map("SELECT current_json FROM ing_sources WHERE json_extract(current_json,'$.kind')='system_audio' ORDER BY recorded_ms",[],|r|r.get(0))).unwrap();
    let audio_source = rows
        .iter()
        .map(|row| serde_json::from_str::<memoweave_ingestion::SourceRecord>(row).unwrap())
        .find(|source| {
            root.imported_source(&source.source)
                .unwrap()
                .1
                .units
                .iter()
                .any(|u| !u.text.trim().is_empty())
        })
        .expect("recognition counter must correspond to an actual readable text source");
    let at = Instant::now();
    let DesktopView::WorkProcessed {
        receipt: audio_receipt,
        candidates: audio_candidates,
    } = ask(
        &root,
        DesktopAction::ProcessWorkSource {
            source: audio_source.source.clone(),
            expected_revision: audio_source.revision.clone(),
            expected_policy: epoch(&root),
        },
    )
    .unwrap()
    else {
        panic!()
    };
    let audio_analysis_ms = at.elapsed().as_secs_f64() * 1000.;
    assert!(
        audio_candidates.is_empty(),
        "public general speech must not become a personal assignment"
    );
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
    let DesktopView::WorkQueue {
        tasks: reopened, ..
    } = ask(
        &cold,
        DesktopAction::GetWorkQueue {
            task_after: None,
            candidate_after: None,
        },
    )
    .unwrap()
    else {
        panic!()
    };
    assert_eq!(reopened.len(), 1);
    assert_eq!(reopened[0].id, tasks[0].id);
    assert_eq!(reopened[0].due_display, corrected_due.due_display);
    assert!(reopened[0].due_confirmed);
    let out = workspace.join("artifacts/understanding/captured-work.json");
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    std::fs::write(out,serde_json::to_vec_pretty(&serde_json::json!({"actual_wgc_ocr_qwen_tsk":true,"authored_controlled_fixture":fixture_ready,"not_natural_assignment":true,"setup_ms":setup_ms,"analysis_ms":analysis_ms,"source":record,"ocr_text":projection.text,"receipt":receipt,"candidates":candidates,"tasks_after_human_confirmation":tasks,"corrected_due":corrected_due,"due_change_ms":due_change_ms,"due_survives_actual_model_reanalysis":true,"cold_corrected_due":true,"invalid_due_no_write":true,"cold_same_task":true,"stale_revision_no_write":true,"public_audio_negative":public_audio,"audio_receipt":audio_receipt,"audio_candidates":audio_candidates,"audio_analysis_ms":audio_analysis_ms,"no_agent_or_cloud":true,"MVP_complete":false})).unwrap()).unwrap();
}

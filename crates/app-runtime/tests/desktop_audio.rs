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
fn unrelated_policy(root: &DesktopRoot) {
    use memoweave_policy::*;
    use std::collections::BTreeSet;
    let snapshot = root.profile().policy().snapshot().unwrap();
    let mut grants = snapshot.grants;
    grants.push(Grant {
        id: GrantId::new(),
        permission: Permission::Memory,
        resources: BTreeSet::from([Resource {
            channel: Channel::File,
            id: format!("controlled-unrelated-fixture:{}", RunId::new()),
        }]),
        purposes: BTreeSet::from(["work_memory".into()]),
        use_scope: UseScope::LongTerm,
        external_providers: BTreeSet::new(),
        expires_at: None,
        revoked: false,
    });
    root.profile()
        .policy()
        .replace_grants(
            snapshot.epochs.policy,
            grants,
            "controlled-unrelated-policy-refresh",
        )
        .unwrap();
}
fn state(root: &DesktopRoot) -> Vec<AudioCaptureState> {
    let DesktopView::AudioCaptureStatus { inputs, .. } =
        ask(root, DesktopAction::GetAudioCaptureStatus {}).unwrap()
    else {
        panic!()
    };
    inputs
}
fn wait_audio(
    root: &DesktopRoot,
    timeout: Duration,
    check: impl Fn(&AudioCaptureState) -> bool,
) -> AudioCaptureState {
    let deadline = Instant::now() + timeout;
    loop {
        let row = state(root).remove(0);
        if check(&row) {
            return row;
        }
        assert!(
            Instant::now() < deadline,
            "audio observation timed out: {row:?}"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
}
#[test]
fn native_audio_stays_off_without_real_selection_memory_and_local_components() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    assert!(state(&root).is_empty());
    let before = root.profile().storage().memory_seq().unwrap();
    assert!(
        ask(
            &root,
            DesktopAction::StartAudioInput {
                selection: RunId::new(),
                expected_policy: epoch(&root)
            }
        )
        .is_err()
    );
    assert_eq!(root.profile().storage().memory_seq().unwrap(), before);
    let choice = root.stage_audio_process(std::process::id()).unwrap();
    assert!(
        ask(
            &root,
            DesktopAction::StartAudioInput {
                selection: choice.id,
                expected_policy: epoch(&root)
            }
        )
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
    memory(&root, true);
    assert!(
        ask(
            &root,
            DesktopAction::StartAudioInput {
                selection: choice.id,
                expected_policy: epoch(&root)
            }
        )
        .is_err()
    );
    assert!(state(&root).is_empty());
    let forged = serde_json::json!({"schema_version":1,"request_id":RunId::new(),"action":{"kind":"start_audio_input","selection":choice.id,"expected_policy":epoch(&root),"process_id":std::process::id()}});
    assert!(serde_json::from_value::<IpcRequest>(forged).is_err());
}

#[test]
#[ignore = "actual WASAPI process loopback, AppContainer parser and NTFS sparse quota fixture"]
fn actual_running_audio_stops_at_profile_budget_without_losing_prior_sources() {
    use memoweave_app_runtime::native_import::SelectedImport;
    use memoweave_ingestion::importers::ImportWorkerClient;
    use profile_capacity::{LOGICAL_BUDGET_BYTES, sparse_capacity_file};
    use std::{path::PathBuf, sync::Arc};

    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let parser = Arc::new(ImportWorkerClient::open(&workspace, python.clone()).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open_with_import_runtime(dir.path(), None, Some(parser)).unwrap();
    memory(&root, true);
    root.configure_import_speech(&workspace, python).unwrap();

    let spec = workspace.join("data/public/raw/microsoft-PowerToys/doc/specs/FancyZones-DCR.md");
    let selection = root.stage_selected_import(SelectedImport::open(&spec).unwrap()).unwrap();
    let DesktopView::ImportAdopted { adoption } = ask(&root, DesktopAction::AdoptImportFile {
        id: selection.id,
        purpose: ImportUse::Background,
        expected_policy: epoch(&root),
    }).unwrap() else { panic!("public document adoption") };

    let guard = sparse_capacity_file(root.profile().directory());
    let start = || {
        let option = root.stage_audio_process(std::process::id()).unwrap();
        ask(&root, DesktopAction::StartAudioInput { selection: option.id, expected_policy: epoch(&root) })
    };
    guard.set_len(LOGICAL_BUDGET_BYTES).unwrap();
    let before = epoch(&root);
    assert_eq!(start().unwrap_err().code, "profile_budget_reached");
    assert_eq!(epoch(&root), before);
    assert!(state(&root).is_empty());
    guard.set_len(0).unwrap();
    start().unwrap();

    let wait = |check: &dyn Fn(&AudioCaptureState) -> bool| {
        let until = Instant::now() + Duration::from_secs(40);
        loop {
            let audio = state(&root).remove(0);
            if check(&audio) {
                break audio;
            }
            assert!(Instant::now() < until, "audio state: {audio:?}");
            std::thread::sleep(Duration::from_millis(30));
        }
    };
    let running = wait(&|audio| audio.stored_chunks > 0 && !audio.input_stopped);
    let receipt = root.profile().storage().read_view().query(|db| db.query_row(
        "SELECT blob_json FROM ing_sources WHERE json_extract(current_json, '$.kind')='system_audio' ORDER BY recorded_ms LIMIT 1",
        [],
        |row| row.get::<_, String>(0),
    )).unwrap();
    let receipt: memoweave_storage::BlobReceipt = serde_json::from_str(&receipt).unwrap();
    let raw = root.profile().blobs().unwrap().get(&receipt).unwrap();
    assert!(raw.starts_with(b"RIFF") && raw.get(8..12) == Some(b"WAVE"));
    assert_eq!(raw.len() as u64, receipt.metadata.plaintext_bytes);
    assert!(receipt.encrypted_bytes < receipt.metadata.plaintext_bytes);
    let reached = Instant::now();
    guard.set_len(LOGICAL_BUDGET_BYTES).unwrap();
    let stopped = wait(&|audio| audio.input_stopped && !audio.cleanup_pending);
    let stop_ms = reached.elapsed().as_millis();
    assert_eq!(stopped.state, "storage_blocked");
    assert_eq!(stopped.stored_chunks, running.stored_chunks);
    assert!(stopped.processing_failures > running.processing_failures);
    assert!(root.search_work_text("FancyZones").unwrap().hits.iter()
        .any(|hit| hit.reference.source == adoption.source));
    assert_eq!(start().unwrap_err().code, "profile_budget_reached");
    guard.set_len(0).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(state(&root)[0].frames, stopped.frames);
    start().unwrap();
    wait(&|audio| audio.frames > 0 && !audio.input_stopped);
    ask(&root, DesktopAction::StopAudioInput { input: AudioInputKind::Computer }).unwrap();
    wait(&|audio| audio.input_stopped && !audio.cleanup_pending);
    println!("AUDIO_CAPACITY actual_wasapi=true actual_sparse_ntfs=true baseline_stored={} blocked_stored={} blocked_processing_failures={} stop_ms={stop_ms} start_denials=2 existing_public_source_readable=true explicit_restart=true raw_wav_bytes={} encrypted_audio_bytes={}", running.stored_chunks, stopped.stored_chunks, stopped.processing_failures, raw.len(), receipt.encrypted_bytes);
}

#[test]
#[ignore = "actual silent self-process audio, repeated unrelated memory-on policy refresh; no microphone"]
fn actual_unrelated_policy_refresh_during_silent_audio() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    memory(&root, true);
    root.configure_import_speech(&workspace, python).unwrap();
    let option = root.stage_audio_process(std::process::id()).unwrap();
    ask(
        &root,
        DesktopAction::StartAudioInput {
            selection: option.id,
            expected_policy: epoch(&root),
        },
    )
    .unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while state(&root)[0].frames == 0 {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
    for round in 0..20 {
        unrelated_policy(&root);
        std::thread::sleep(Duration::from_millis(20));
        let s = state(&root).remove(0);
        eprintln!("AUDIO_REFRESH round={round} state={s:?}");
        assert!(
            !s.input_stopped,
            "unrelated permission refresh must not turn continuous audio into a stopped input"
        );
    }
    ask(
        &root,
        DesktopAction::StopAudioInput {
            input: AudioInputKind::Computer,
        },
    )
    .unwrap();
}
#[test]
#[ignore = "actual WASAPI process-loopback session; controlled silence, no microphone or system-mix recording"]
fn actual_unified_pause_resumes_only_original_audio_without_grant_change() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap().into();
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    memory(&root, true);
    root.configure_import_speech(&workspace, python).unwrap();
    let option = root.stage_audio_process(std::process::id()).unwrap();
    ask(
        &root,
        DesktopAction::StartAudioInput {
            selection: option.id,
            expected_policy: epoch(&root),
        },
    )
    .unwrap();
    let wait = Duration::from_secs(12);
    wait_audio(&root, wait, |row| row.frames > 0 && !row.input_stopped);
    let grants = serde_json::to_value(root.profile().policy().snapshot().unwrap().grants).unwrap();
    let start = Instant::now();
    let pause_requested_at = chrono::Utc::now();
    let DesktopView::CaptureControl { control: pause } =
        ask(&root, DesktopAction::PauseAllCapture {}).unwrap()
    else {
        panic!("pause")
    };
    assert!(
        pause
            .endpoints
            .iter()
            .any(|endpoint| endpoint.id == "pc-computer-audio" && endpoint.included)
    );
    assert!(
        pause
            .endpoints
            .iter()
            .filter(|endpoint| endpoint.included)
            .count()
            == 1
    );
    let stopped = wait_audio(&root, wait, |row| row.input_stopped && !row.cleanup_pending);
    let receipt = stopped.stop_receipt.unwrap();
    assert!(receipt.stopped_at >= pause_requested_at);
    assert_eq!(
        Some(receipt.last_captured_sequence),
        stopped.last_captured_sequence
    );
    assert_eq!(receipt.outcome, AudioStopOutcome::Stopped);
    let DesktopView::CaptureControl { control: confirmed } =
        ask(&root, DesktopAction::GetCaptureControl {}).unwrap()
    else {
        panic!("pause receipt")
    };
    assert!(confirmed.local_confirmed);
    let computer = confirmed
        .endpoints
        .iter()
        .find(|e| e.id == "pc-computer-audio")
        .unwrap();
    assert_eq!(computer.audio_stop_receipt.as_ref(), Some(&receipt));
    assert_eq!(computer.last_sequence, Some(receipt.last_captured_sequence));
    let stop_ms = start.elapsed().as_secs_f64() * 1000.0;
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(
        state(&root)[0].last_captured_sequence,
        stopped.last_captured_sequence
    );
    assert_eq!(state(&root)[0].frames, stopped.frames);
    let start = Instant::now();
    let DesktopView::CaptureControl { control: resumed } = ask(
        &root,
        DesktopAction::ResumePausedCapture {
            expected_version: pause.version,
        },
    )
    .unwrap() else {
        panic!("resume")
    };
    let endpoint = resumed
        .endpoints
        .iter()
        .find(|endpoint| endpoint.id == "pc-computer-audio")
        .unwrap();
    assert!(endpoint.error.is_none(), "{:?}", endpoint.error);
    let active = wait_audio(&root, wait, |row| row.frames > 0 && !row.input_stopped);
    assert!(active.stop_receipt.is_none());
    let resume_ms = start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(
        serde_json::to_value(root.profile().policy().snapshot().unwrap().grants).unwrap(),
        grants
    );
    ask(
        &root,
        DesktopAction::PauseAudioInput {
            input: AudioInputKind::Computer,
        },
    )
    .unwrap();
    let paused_again = wait_audio(&root, wait, |row| row.input_stopped && !row.cleanup_pending);
    assert_ne!(
        paused_again.stop_receipt.unwrap().stream_id,
        receipt.stream_id
    );
    let DesktopView::CaptureControl { control: second } =
        ask(&root, DesktopAction::PauseAllCapture {}).unwrap()
    else {
        panic!("second pause")
    };
    assert!(second.endpoints.iter().all(|endpoint| !endpoint.included));
    ask(
        &root,
        DesktopAction::ResumePausedCapture {
            expected_version: second.version,
        },
    )
    .unwrap();
    assert!(state(&root)[0].input_stopped);
    ask(
        &root,
        DesktopAction::StopAudioInput {
            input: AudioInputKind::Computer,
        },
    )
    .unwrap();
    println!(
        "WAC_DEFAULT_PAUSE actual_wasapi=true stop_ms={stop_ms:.2} resume_ms={resume_ms:.2} grant_unchanged=true no_post_ack_frames=true individually_paused_source_not_reopened=true matching_root_receipts=true new_stream=true"
    );
}

struct Player(std::process::Child);
impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn play_public_audio(workspace: &Path, python: &Path) -> (Player, serde_json::Value) {
    use std::os::windows::process::CommandExt;
    let player_dir = tempfile::tempdir().unwrap();
    let ready = player_dir.path().join("ready.json");
    let player = Player(
        std::process::Command::new(python)
            .arg(workspace.join("tools/build/audio-public-player.py"))
            .args(["--ready", ready.to_str().unwrap(), "--seconds", "100"])
            .creation_flags(0x08000000)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        if let Ok(bytes) = std::fs::read(&ready)
            && let Ok(public) = serde_json::from_slice::<serde_json::Value>(&bytes)
        {
            assert_eq!(public["pid"].as_u64().unwrap(), u64::from(player.0.id()));
            return (player, public);
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "two owned public playback processes captured by the default WASAPI Root, without microphone or system mix"]
fn actual_source_loss_requires_a_new_selection_and_stores_separate_tracks() {
    use memoweave_policy::{Grant, Permission};
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    memory(&root, true);
    root.configure_import_speech(&workspace, python.clone())
        .unwrap();
    let start = |selection, expected_policy| {
        ask(
            &root,
            DesktopAction::StartAudioInput {
                selection,
                expected_policy,
            },
        )
    };
    let input = AudioInputKind::Computer;
    let wait = Duration::from_secs(35);
    let (mut first, public) = play_public_audio(&workspace, &python);
    let selection = root.stage_audio_process(first.0.id()).unwrap();
    start(selection.id, epoch(&root)).unwrap();
    wait_audio(&root, wait, |row| {
        row.recognized_units > 0 && !row.input_stopped
    });
    let grants = || root.profile().policy().snapshot().unwrap().grants;
    let before = grants();
    let capture_grant = |g: &&Grant| {
        g.permission == Permission::Perception
            && g.resources.iter().any(|r| r.id.starts_with("root-audio:"))
    };
    let old = before.iter().find(capture_grant).unwrap();

    let cut_at = chrono::Utc::now();
    let cut = Instant::now();
    first.0.kill().unwrap();
    first.0.wait().unwrap();
    let lost = wait_audio(&root, Duration::from_secs(3), |row| {
        row.state == "unavailable" && row.input_stopped && !row.cleanup_pending
    });
    let unavailable_ms = cut.elapsed().as_millis();
    let prior = lost.stop_receipt.unwrap();
    assert!(prior.stopped_at >= cut_at);
    assert!(prior.last_submitted_sequence > 0);
    assert!(lost.gap_intervals.unwrap() > 0);
    ask(&root, DesktopAction::PauseAudioInput { input }).unwrap();
    assert_eq!(state(&root)[0].state, "unavailable");
    assert!(
        ask(
            &root,
            DesktopAction::ResumeAudioInput {
                input,
                expected_policy: epoch(&root)
            }
        )
        .is_err()
    );

    let (second, _) = play_public_audio(&workspace, &python);
    assert_ne!(first.0.id(), second.0.id());
    assert_eq!(state(&root)[0].stop_receipt.as_ref(), Some(&prior));
    assert_eq!(state(&root)[0].frames, lost.frames);
    let replacement = root.stage_audio_process(second.0.id()).unwrap();
    let stale = epoch(&root);
    unrelated_policy(&root);
    assert!(start(replacement.id, stale).is_err());
    start(replacement.id, epoch(&root)).unwrap();
    let active = wait_audio(&root, wait, |row| {
        row.recognized_units > 0 && !row.input_stopped
    });
    assert!(active.stop_receipt.is_none());
    let after = grants();
    assert!(after.iter().any(|g| g.id == old.id && g.revoked));
    assert_eq!(
        after
            .iter()
            .filter(capture_grant)
            .filter(|g| !g.revoked)
            .count(),
        1
    );
    assert!(
        after.iter().any(|g| g.permission == Permission::Memory
            && !g.revoked
            && g.resources == old.resources)
    );

    ask(&root, DesktopAction::StopAudioInput { input }).unwrap();
    let retired = wait_audio(&root, Duration::from_secs(3), |row| {
        row.input_stopped && !row.cleanup_pending
    })
    .stop_receipt
    .unwrap();
    assert_ne!(prior.stream_id, retired.stream_id);
    assert!(retired.last_submitted_sequence > 0);
    assert!(retired.stopped_at > prior.stopped_at);
    let records: Vec<String> = root
        .profile()
        .storage()
        .read_view()
        .query(|c| c.query_map("SELECT current_json FROM ing_sources", [], |r| r.get(0)))
        .unwrap();
    let tracks = records
        .iter()
        .map(|record| {
            serde_json::from_str::<memoweave_ingestion::SourceRecord>(record)
                .unwrap()
                .source
        })
        .collect::<Vec<_>>();
    for stream in [prior.stream_id, retired.stream_id] {
        let mut readable_units = 0;
        for reference in tracks.iter().filter(|r| r.stream_id == stream) {
            let (_, source) = root.imported_source(reference).unwrap();
            readable_units += source.units.len();
        }
        assert!(readable_units > 0, "track {stream} has no readable transcription");
    }
    println!(
        "WAC_DEFAULT_RESELECT unavailable_ms={unavailable_ms} independent_stored_tracks=2 stale_resume_denied=true old_perception_retired=true old_memory_readable=true public_source_sha256={}",
        public["source_sha256"].as_str().unwrap()
    );
}

#[test]
#[ignore = "actual public player process -> default Root WASAPI -> encrypted ING -> local VAD/ASR -> RET; no microphone or system-mix recording"]
fn actual_default_audio_captures_only_a_public_player_and_stops_before_ack() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let (player, public) = play_public_audio(&workspace, &python);
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    memory(&root, true);
    root.configure_import_speech(&workspace, python).unwrap();
    let option = root.stage_audio_process(player.0.id()).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let processes = memoweave_capture_audio_windows::native::audio_processes().unwrap();
        if processes.iter().any(|p|matches!(p.route,memoweave_capture_audio_windows::AudioRoute::ProcessTree{process_id,..} if process_id==player.0.id())){break}
        assert!(
            Instant::now() < until,
            "refreshable native process list must find the actual audible public player"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let began = Instant::now();
    ask(
        &root,
        DesktopAction::StartAudioInput {
            selection: option.id,
            expected_policy: epoch(&root),
        },
    )
    .unwrap();
    let mut samples = vec![];
    let mut observed = None;
    let mut refreshed = false;
    while began.elapsed() < Duration::from_secs(50) {
        let inputs = state(&root);
        if let Some(s) = inputs.first() {
            samples.push(serde_json::json!({"elapsed_ms":began.elapsed().as_millis(),"state":s}));
            if !refreshed && s.recognized_units > 0 {
                unrelated_policy(&root);
                refreshed = true;
            }
            if s.stored_chunks >= 2 && s.recognized_units >= 2 {
                observed = Some(s.clone());
                break;
            }
            assert_ne!(s.state, "unavailable");
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let diagnostic = workspace.join("artifacts/audio/default-capture-observed.json");
    std::fs::create_dir_all(diagnostic.parent().unwrap()).unwrap();
    std::fs::write(diagnostic, serde_json::to_vec_pretty(&samples).unwrap()).unwrap();
    eprintln!(
        "DEFAULT_AUDIO final_observation={}",
        samples.last().unwrap()
    );
    let observed = observed.expect(
        "real public audio must yield stored native chunks and at least one actual recognized unit",
    );
    let sources = root
        .profile()
        .storage()
        .read_view()
        .query(|c| {
            c.query_map(
                "SELECT current_json FROM ing_sources ORDER BY recorded_ms",
                [],
                |r| r.get::<_, String>(0),
            )
        })
        .unwrap()
        .into_iter()
        .map(|s| serde_json::from_str::<memoweave_ingestion::SourceRecord>(&s).unwrap())
        .collect::<Vec<_>>();
    assert!(!sources.is_empty());
    assert!(sources.iter().all(|s| s.kind == SourceKind::SystemAudio));
    let results:Vec<String>=root.profile().storage().read_view().query(|c|c.query_map("SELECT result_json FROM sto_jobs WHERE state='succeeded' AND json_extract(spec_json,'$.kind')='wac.audio.process' ORDER BY enqueued_ms",[],|r|r.get(0))).unwrap();
    let receipt: serde_json::Value = serde_json::from_str(&results[0]).unwrap();
    assert!(receipt["observations"]["observed_units"].as_u64().unwrap() > 0);
    let episode: EntityId =
        serde_json::from_value(receipt["observations"]["episodes"][0].clone()).unwrap();
    let observed_episode = root.observed_episode(episode).unwrap();
    assert!(observed_episode.summary.is_none() && observed_episode.record.topic_key.is_none());
    assert!(
        observed_episode
            .record
            .episode
            .observations
            .iter()
            .any(|r| r.source == sources[0].source)
    );
    let mut texts = vec![];
    for source in &sources {
        let (_, view) = root.imported_source(&source.source).unwrap();
        texts.extend(
            view.units
                .iter()
                .map(|u| u.text.clone())
                .filter(|s| !s.is_empty()),
        );
    }
    assert!(!texts.is_empty());
    assert!(
        sources.iter().all(|s| s.epochs.policy < epoch(&root)),
        "capture epochs remain historical after an unrelated policy refresh"
    );
    let term = texts[0]
        .chars()
        .filter(|c| !c.is_whitespace())
        .take(6)
        .collect::<String>();
    assert!(!root.search_work_text(&term).unwrap().hits.is_empty());
    let at = Instant::now();
    ask(
        &root,
        DesktopAction::StopAudioInput {
            input: AudioInputKind::Computer,
        },
    )
    .unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    let stopped = loop {
        let s = state(&root).remove(0);
        if s.input_stopped && !s.cleanup_pending {
            break s;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    };
    let stop_ms = at.elapsed().as_secs_f64() * 1000.;
    assert_eq!(root.work_registry().active_count().unwrap(), 0);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        state(&root)[0].last_captured_sequence,
        stopped.last_captured_sequence
    );
    // A newly selected stream must not inherit the old stop acknowledgement.
    let second = root.stage_audio_process(player.0.id()).unwrap();
    ask(
        &root,
        DesktopAction::StartAudioInput {
            selection: second.id,
            expected_policy: epoch(&root),
        },
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(150));
    let at = Instant::now();
    memory(&root, false);
    memory(&root, true);
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let s = state(&root).remove(0);
        if s.input_stopped && !s.cleanup_pending {
            break;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    let restrict_ms = at.elapsed().as_secs_f64() * 1000.;
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .iter()
            .all(|g| g.permission != memoweave_policy::Permission::Cloud)
    );
    let first = sources[0].source.clone();
    let third = root.stage_audio_process(player.0.id()).unwrap();
    ask(
        &root,
        DesktopAction::StartAudioInput {
            selection: third.id,
            expected_policy: epoch(&root),
        },
    )
    .unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while !state(&root).iter().any(|s| s.frames > 0) {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    let dropping = Instant::now();
    drop(root);
    let drop_ms = dropping.elapsed().as_secs_f64() * 1000.;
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
    assert!(state(&cold).is_empty());
    let (_, view) = cold.imported_source(&first).unwrap();
    assert!(!view.units.is_empty());
    let out = workspace.join("artifacts/audio/default-capture.json");
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    std::fs::write(out,serde_json::to_vec_pretty(&serde_json::json!({"actual_default_root":true,"actual_und_observations":true,"observed_episode":episode,"actual_wasapi":true,"actual_local_vad_asr":true,"public_player":public,"microphone_opened":false,"system_mix_opened":false,"observed":observed,"stopped":stopped,"samples":samples,"sources":sources,"texts":texts,"stop_ms":stop_ms,"restriction_ms":restrict_ms,"active_capture_drop_ms":drop_ms,"actual_process_list_refreshed":true,"last_sequence_stable_after_ack":true,"memory_off_on_does_not_restart":true,"cold_sources_without_models":true,"MVP_complete":false})).unwrap()).unwrap();
}

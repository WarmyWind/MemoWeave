//! Native process-loopback -> ING -> local ASR -> UND -> actual WebView2.
//! The only authored people are selectable test labels for manual annotation.
use super::*;
use sha2::{Digest, Sha256};
use std::{
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
    time::Instant,
};

fn call(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    memoweave_desktop::dispatch(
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

fn epochs(root: &DesktopRoot) -> Epochs {
    root.profile.policy().cache_stamp().unwrap().epochs
}

fn details(root: &DesktopRoot, episode: EntityId) -> Option<EventDetail> {
    match call(root, DesktopAction::ReadObservationSources { episode }).ok()? {
        DesktopView::EventDetail { detail } => Some(*detail),
        _ => None,
    }
}

struct PublicPlayer(Child);
impl Drop for PublicPlayer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "actual audible public process playback, installed VAD/ASR and a native UI profile export"]
fn export_default_desktop_speaker_review_profile() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("profile");
    let root = DesktopRoot::open(&path, None).unwrap();
    call(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: epochs(&root).policy,
        },
    )
    .unwrap();
    root.configure_import_speech(&workspace, python.clone())
        .unwrap();
    let names = ["界面核对甲", "界面核对乙"];
    let people = names.map(|name| {
        root.modules
            .memory
            .create_entity(
                memoweave_memory::Entity {
                    id: EntityId::new(),
                    kind: memoweave_memory::EntityKind::Person,
                    name: name.into(),
                    scope_project: None,
                    aliases: vec![],
                    redirected_to: None,
                },
                epochs(&root),
            )
            .unwrap()
            .entity
            .id
    });
    let ready = dir.path().join("public-player.json");
    let player = PublicPlayer(
        Command::new(&python)
            .arg(workspace.join("tools/build/audio-public-player.py"))
            .arg("--ready")
            .arg(&ready)
            .args(["--seconds", "105"])
            .creation_flags(0x08000000)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    while !ready.exists() {
        assert!(Instant::now() < deadline, "public player did not start");
        std::thread::sleep(Duration::from_millis(30));
    }
    let public: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&ready).unwrap()).unwrap();
    assert_eq!(public["pid"].as_u64(), Some(u64::from(player.0.id())));
    assert_eq!(public["public_fixture"], true);
    let selection = root.stage_audio_process(player.0.id()).unwrap();
    call(
        &root,
        DesktopAction::StartAudioInput {
            selection: selection.id,
            expected_policy: epochs(&root).policy,
        },
    )
    .unwrap();
    let began = Instant::now();
    let episode = loop {
        let DesktopView::WorkObservations { items, .. } =
            call(&root, DesktopAction::ListWorkObservations { after: None }).unwrap()
        else {
            panic!("actual observation list")
        };
        if let Some(episode) = items.iter().filter(|item| item.units >= 2).find(|item| {
            details(&root, item.id).is_some_and(|detail| eligible(&detail).count() >= 2)
        }) {
            break episode.id;
        }
        assert!(
            began.elapsed() < Duration::from_secs(75),
            "two captured source chunks did not reach local ASR and UND"
        );
        std::thread::sleep(Duration::from_millis(160));
    };
    let first_two_ms = began.elapsed().as_millis();
    call(
        &root,
        DesktopAction::StopAudioInput {
            input: AudioInputKind::Computer,
        },
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while !matches!(call(&root, DesktopAction::GetAudioCaptureStatus {}).unwrap(), DesktopView::AudioCaptureStatus { inputs, .. }
        if inputs.iter().all(|input| input.input_stopped && !input.cleanup_pending))
    {
        assert!(Instant::now() < deadline, "test capture did not stop");
        std::thread::sleep(Duration::from_millis(30));
    }
    drop(player);

    let detail = details(&root, episode).unwrap();
    let accepted: Vec<_> = eligible(&detail).take(2).collect();
    assert_eq!(accepted.len(), 2);
    let before = root.profile.storage().memory_seq().unwrap();
    let preview = || DesktopAction::PreviewSpeakerReview {
        context: DetailContext::Observation,
        record_id: episode,
        version: detail.version.clone(),
        segment_key: accepted[0].1.speaker_review_key.clone().unwrap(),
        person: people[0],
    };
    for _ in 0..2 {
        assert!(matches!(
            call(&root, preview()).unwrap(),
            DesktopView::SpeakerReviewPreview { .. }
        ));
    }
    assert_eq!(root.profile.storage().memory_seq().unwrap(), before);
    let sources = accepted.into_iter().map(|(source, unit)| {
        let DesktopView::SourceMedia { base64, .. } = call(&root, DesktopAction::ReadSourceMedia { handle: source.media_handle.unwrap() }).unwrap() else { panic!("captured PCM media") };
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD.decode(base64).unwrap();
        serde_json::json!({"name":source.label,"revision":source.source_revision,"sha256":format!("{:x}",Sha256::digest(bytes)),"text":unit.text})
    }).collect::<Vec<_>>();
    let output = serde_json::json!({
        "actual_windows_root":true,"actual_local_vad_asr":true,"actual_wasapi_process_loopback":true,"actual_und_observation":true,
        "authored_person_controls":true,"people":people,"names":names,"profile":path,"episode":episode,
        "first_two_capture_ms":first_two_ms,"public_source_id":public["source_id"],"public_source_sha256":public["source_sha256"],
        "sources":sources,"preview_memory_sequence_unchanged":true,
    });
    drop(root);
    let retained = dir.keep();
    assert_eq!(retained.join("profile"), path);
    let file = workspace.join("artifacts/desktop/speaker-review-fixture.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, serde_json::to_vec_pretty(&output).unwrap()).unwrap();
    println!(
        "SPEAKER_REVIEW_PROFILE_READY actual_wasapi=true actual_asr=true exact_chunks=2 first_two_ms={first_two_ms} preview_changes=0"
    );
}

fn eligible(detail: &EventDetail) -> impl Iterator<Item = (&DetailSource, &DetailUnit)> {
    detail
        .sources
        .iter()
        .filter(|source| source.source_kind == "system_audio" && source.media_handle.is_some())
        .filter_map(|source| {
            source
                .units
                .iter()
                .find(|unit| unit.speaker_review_key.is_some() && unit.speaker.is_none())
                .map(|unit| (source, unit))
        })
}

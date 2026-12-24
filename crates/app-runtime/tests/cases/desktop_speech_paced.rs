//! Wall-clock native playback ingress. Public clips remain in temporary speech scope.
use super::ask;
use memoweave_app_runtime::{desktop_root::DesktopRoot, native_import::SelectedImport};
use memoweave_desktop::{DesktopAction, DesktopView, ImportAdoption, ImportUse};
use memoweave_ingestion::importers::ImportWorkerClient;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ClipKind {
    Assignment,
    NotAssignment,
    PublicSpeech,
}

impl ClipKind {
    fn label(self) -> &'static str {
        match self {
            Self::Assignment => "assignment",
            Self::NotAssignment => "not_assignment",
            Self::PublicSpeech => "public_speech",
        }
    }
}

#[derive(Deserialize)]
struct Clip {
    id: String,
    kind: ClipKind,
    path: PathBuf,
    sha256: String,
    audio_seconds: f64,
    expected_date: Option<String>,
}

#[derive(Deserialize)]
struct Manifest {
    authored: Vec<Clip>,
    public: Vec<Clip>,
}

pub(super) fn epoch(root: &DesktopRoot) -> u64 {
    root.profile().policy().cache_stamp().unwrap().epochs.policy
}

pub(super) fn enable_configured_codex(root: &DesktopRoot, workspace: &Path) {
    root.configure_pi_connection_runtime(workspace, &workspace.join(".tools/agent-node/node.exe"))
        .unwrap();
    ask(
        root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: epoch(root),
        },
    )
    .unwrap();
    ask(
        root,
        DesktopAction::SetOwnerProfile {
            display_name: "林工".into(),
            expected_revision: None,
            expected_policy: epoch(root),
        },
    )
    .unwrap();
    let DesktopView::LlmSettings { settings, .. } =
        ask(root, DesktopAction::GetLlmSettings {}).unwrap()
    else {
        panic!("no LLM settings");
    };
    let DesktopView::LlmSettings { settings, .. } = ask(
        root,
        DesktopAction::SaveLlmSettings { expected_revision: settings.revision, choice: memoweave_model_gateway::llm_settings::LlmChoice { provider: memoweave_model_gateway::llm_settings::LlmProvider::OpenaiCompatible, endpoint: std::env::var("MEMOWEAVE_TEST_LLM_ENDPOINT").unwrap_or_else(|_| "https://qianfan.baidubce.com/v2".into()), model: std::env::var("MEMOWEAVE_TEST_LLM_MODEL").unwrap_or_else(|_| "qianfan-code-latest".into()), route: memoweave_model_gateway::llm_settings::LlmRoute::ExternalHttps, ..Default::default() }, credential: memoweave_model_gateway::llm_settings::CredentialChange::Replace { secret: std::env::var("MEMOWEAVE_TEST_LLM_API_KEY").unwrap_or_else(|_| "explicit-test-api-key".into()) }, secrets: None },
    )
    .unwrap() else {
        panic!("Codex login was not configured");
    };
    assert_eq!(settings.choice.as_ref().unwrap().model, "gpt-6.1-sol");
    ask(
        root,
        DesktopAction::SetBuiltinMemoryConsent {
            enabled: true,
            expected_policy: epoch(root),
            expected_model_revision: settings.revision,
        },
    )
    .unwrap();
}

fn adopt(root: &DesktopRoot, clip: &Clip, purpose: ImportUse) -> Result<ImportAdoption, String> {
    let file = SelectedImport::open(&clip.path).map_err(|_| "fixture_open".to_owned())?;
    let staged = root
        .stage_selected_import(file)
        .map_err(|error| error.code)?;
    let view = ask(
        root,
        DesktopAction::AdoptImportFile {
            id: staged.id,
            purpose,
            expected_policy: epoch(root),
        },
    )
    .map_err(|error| error.code)?;
    match view {
        DesktopView::ImportAdopted { adoption } => Ok(adoption),
        _ => Err("unexpected_import_view".into()),
    }
}

fn replay(root: &DesktopRoot, clip: &Clip) -> Result<Value, String> {
    let started = Instant::now();
    if clip.kind == ClipKind::PublicSpeech {
        let attached = adopt(root, clip, ImportUse::ThisQuestion)?;
        let transcript = root.temporary_import_source(attached.id);
        let asr_ms = started.elapsed().as_millis();
        let closed = ask(
            root,
            DesktopAction::CloseTemporaryImport { id: attached.id },
        )
        .map_err(|error| error.code)?;
        if !matches!(closed, DesktopView::TemporaryImportClosed { cleanup_pending: false, .. })
            || root.temporary_import_source(attached.id).is_ok()
        {
            return Err("temporary_cleanup_pending".into());
        }
        let (_, transcript) = transcript.map_err(|error| error.code)?;
        if transcript.units.is_empty()
            || transcript
                .units
                .iter()
                .any(|unit| unit.audio_range.is_none())
        {
            return Err("missing_public_speech_positions".into());
        }
        return Ok(json!({
            "asr_ms":asr_ms, "recognized_units":transcript.units.len(), "gaps":transcript.gaps.len(),
            "generator":null,
        }));
    }
    let attached = adopt(root, clip, ImportUse::Background)?;
    let (_, transcript) = root
        .imported_source(&attached.source)
        .map_err(|error| error.code)?;
    let asr_ms = started.elapsed().as_millis();
    if transcript.units.is_empty() {
        return Err("no_authored_transcription".into());
    }
    let view = ask(
        root,
        DesktopAction::ProcessWorkSource {
            source: attached.source,
            expected_revision: attached.revision,
            expected_policy: epoch(root),
        },
    )
    .map_err(|error| error.code)?;
    let DesktopView::WorkProcessed {
        receipt,
        candidates,
    } = view
    else {
        return Err("unexpected_work_view".into());
    };
    if receipt.model_identity.as_deref() != Some("pi-ai/openai_codex/gpt-6.1-sol") {
        return Err("unexpected_generation_provider".into());
    }
    Ok(json!({
        "asr_ms":asr_ms, "recognized_units":transcript.units.len(), "gaps":transcript.gaps.len(),
        "analysis_ms":receipt.elapsed_ms, "generator":receipt.model_identity,
        "expected_date":clip.expected_date,
        "candidate_count":candidates.len(),
        "candidate_due_quotes":candidates.iter().map(|candidate| &candidate.due_original).collect::<Vec<_>>(),
        "all_candidate_quotes_in_transcript":candidates.iter().all(|candidate| {
            transcript.units.iter().any(|unit| {
                unit.text.contains(&candidate.goal) && candidate.due_original.as_ref().is_none_or(|due| unit.text.contains(due))
            })
        }),
    }))
}

#[test]
#[ignore = "actual installed speech and Codex on a wall-clock replay schedule"]
fn paced_audio_work_understanding_on_the_configured_model() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let manifest_path = PathBuf::from(std::env::var_os("MEMOWEAVE_SPC_PACED_MANIFEST").unwrap());
    let output = PathBuf::from(std::env::var_os("MEMOWEAVE_SPC_PACED_OUTPUT").unwrap());
    let local = workspace.join(".local").canonicalize().unwrap();
    assert!(manifest_path.canonicalize().unwrap().starts_with(&local));
    assert!(
        output
            .parent()
            .unwrap()
            .canonicalize()
            .unwrap()
            .starts_with(&local)
    );
    let smoke = std::env::var_os("MEMOWEAVE_SPC_PACED_SMOKE").is_some();
    let manifest_raw = fs::read(manifest_path).unwrap();
    let manifest: Manifest = serde_json::from_slice(&manifest_raw).unwrap();
    assert_eq!(manifest.authored.len(), 12);
    assert_eq!(manifest.public.len(), 31);
    for clip in manifest.authored.iter().chain(&manifest.public) {
        assert_eq!(
            format!("{:x}", Sha256::digest(fs::read(&clip.path).unwrap())),
            clip.sha256
        );
        assert!((0.0..=30.0).contains(&clip.audio_seconds));
    }
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)
        .unwrap();
    let mut stream = BufWriter::new(file);
    let directory = tempfile::tempdir().unwrap();
    let python = PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let client = Arc::new(ImportWorkerClient::open(&workspace, python.clone()).unwrap());
    let root = DesktopRoot::open_with_import_runtime(directory.path(), None, Some(client)).unwrap();
    let setup = Instant::now();
    root.configure_import_speech(&workspace, python).unwrap();
    enable_configured_codex(&root, &workspace);
    let (pace, span) = if smoke { (8, 32) } else { (20, 3600) };
    let slots = span / pace;
    let authors = [0usize, 8, 1, 2, 9, 3, 4, 10, 5, 6, 11, 7];
    println!(
        "SPC_PACED_PID={} slots={slots} seconds={span}",
        std::process::id()
    );
    let started = Instant::now();
    writeln!(
        stream,
        "{}",
        json!({
            "kind":"run_start", "planned_wall_seconds":span, "planned_clips":slots,
            "interval_seconds":pace,"scope":"paced file arrival in the native import entry point",
            "manifest_sha256":format!("{:x}",Sha256::digest(manifest_raw)),
            "startup_ms":setup.elapsed().as_millis(), "wall_started_at":chrono::Utc::now(),
            "physical_capture":false, "smoke":smoke,
        })
    )
    .unwrap();
    stream.flush().unwrap();
    let mut public_index = 0;
    for slot in 0..slots {
        let offset = Duration::from_secs(slot * pace);
        std::thread::sleep(offset.saturating_sub(started.elapsed()));
        let clip = if smoke {
            [
                &manifest.authored[0],
                &manifest.public[0],
                &manifest.authored[8],
                &manifest.public[9],
            ][slot as usize]
        } else if slot % 15 == 0 {
            &manifest.authored[authors[(slot / 15) as usize]]
        } else {
            let clip = &manifest.public[public_index % manifest.public.len()];
            public_index += 1;
            clip
        };
        let lateness = started.elapsed().saturating_sub(offset);
        let result = replay(&root, clip);
        let elapsed = started.elapsed().saturating_sub(offset);
        let row = json!({
            "kind":"clip", "id":clip.id, "media_kind":clip.kind.label(), "fixture_sha256":clip.sha256,
            "audio_seconds":clip.audio_seconds, "scheduled_offset_ms":offset.as_millis(),
            "ingress_lateness_ms":lateness.as_millis(),"arrival_to_result_ms":elapsed.as_millis(),
            "result":result.as_ref().ok(),"failure":result.as_ref().err(),
        });
        writeln!(stream, "{row}").unwrap();
        stream.flush().unwrap();
        println!(
            "SPC_PACED clip={} ms={} ok={}",
            clip.id,
            elapsed.as_millis(),
            result.is_ok()
        );
    }
    std::thread::sleep(Duration::from_secs(span).saturating_sub(started.elapsed()));
    writeln!(
        stream,
        "{}",
        json!({"kind":"run_end","elapsed_ms":started.elapsed().as_millis()})
    )
    .unwrap();
    stream.flush().unwrap();
}

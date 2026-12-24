//! Timed actual WASAPI, WGC, imports and local retrieval on one default profile.
use super::{Owned, ask, audio, epoch, memory, ready, request, screen, spawn};
use memoweave_app_runtime::{desktop_root::DesktopRoot, native_import::SelectedImport};
use memoweave_desktop::{
    AudioInputKind, DesktopAction, DesktopView, ImportAdoption, ImportUse, UiError, error,
};
use memoweave_domain::{RunId, SourceRef};
use memoweave_ingestion::importers::ImportWorkerClient;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{LineWriter, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const FANCYZONES: &str = "microsoft-PowerToys/doc/specs/FancyZones-DCR.md";
const SPECS_README: &str = "microsoft-PowerToys/doc/specs/readme.md";
const TERMS: &str = "FancyZones";
const QUESTION: &str = "Which keyboard shortcuts move a window between FancyZones layouts?";

#[derive(Deserialize)]
struct Asset {
    relative_path: String,
    sha256: String,
}

#[derive(Deserialize)]
struct Inventory {
    assets: Vec<Asset>,
}

fn import(root: &DesktopRoot, workspace: &Path, asset: &Asset) -> Result<ImportAdoption, UiError> {
    let path = workspace.join("data/public/raw").join(&asset.relative_path);
    let original = fs::read(&path).unwrap();
    assert_eq!(format!("{:x}", Sha256::digest(original)), asset.sha256);
    let staged = root.stage_selected_import(SelectedImport::open(&path).unwrap())?;
    let DesktopView::ImportAdopted { adoption } = request(
        root,
        DesktopAction::AdoptImportFile {
            id: staged.id,
            purpose: ImportUse::Background,
            expected_policy: epoch(root),
        },
    )?
    else {
        panic!("actual import receipt")
    };
    if adoption.units == 0 {
        return Err(error(
            "import_without_readable_units",
            "未取得可读的解析单元。",
        ));
    }
    Ok(adoption)
}

fn journal(folder: &Path, name: &str) -> LineWriter<File> {
    LineWriter::new(File::create_new(folder.join(name)).unwrap())
}

fn profile_bytes(folder: &Path) -> std::io::Result<u64> {
    fs::read_dir(folder)?.try_fold(0, |total, entry| {
        let entry = entry?;
        let kind = entry.file_type()?;
        let bytes = if kind.is_dir() {
            profile_bytes(&entry.path())?
        } else if kind.is_file() {
            entry.metadata()?.len()
        } else {
            0
        };
        Ok(total + bytes)
    })
}

struct PublicWindow {
    process: Owned,
    control: PathBuf,
}

impl Drop for PublicWindow {
    fn drop(&mut self) {
        let command = json!({"id": RunId::new(), "action": "close"});
        if fs::write(&self.control, command.to_string()).is_ok() {
            let until = Instant::now() + Duration::from_secs(1);
            while Instant::now() < until {
                if self
                    .process
                    .0
                    .try_wait()
                    .is_ok_and(|status| status.is_some())
                {
                    break;
                }
                thread::sleep(Duration::from_millis(25));
            }
        }
    }
}

fn active_jobs(root: &DesktopRoot) -> (i64, Option<i64>) {
    let now = chrono::Utc::now().timestamp_millis();
    let (depth, oldest) = root
        .profile()
        .storage()
        .read_view()
        .query(|db| {
            db.query_row(
                "SELECT count(*),min(enqueued_ms) FROM sto_jobs WHERE state IN ('pending','retry_wait','leased','cancel_requested')",
                [],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?)),
            )
        })
        .unwrap();
    (
        depth,
        oldest.map(|queued| now.saturating_sub(queued).max(0)),
    )
}

struct Schedule {
    start: Instant,
    interval: u64,
    rounds: usize,
    stopped: AtomicBool,
}

impl Schedule {
    fn wait(&self, index: usize) -> Option<u64> {
        let planned = 5 + index as u64 * self.interval;
        let at = self.start + Duration::from_secs(planned);
        while !self.stopped.load(Ordering::Acquire) {
            let delay = at.saturating_duration_since(Instant::now());
            if delay.is_zero() {
                return Some(planned);
            }
            thread::sleep(delay.min(Duration::from_millis(200)));
        }
        None
    }
}

fn scheduled_imports(
    root: &DesktopRoot,
    workspace: &Path,
    folder: &Path,
    assets: &[Asset],
    schedule: &Schedule,
) {
    let mut events = journal(folder, "imports.jsonl");
    let scheduled = assets
        .iter()
        .filter(|asset| asset.relative_path != FANCYZONES && asset.relative_path != SPECS_README);
    for (index, asset) in scheduled.take(schedule.rounds).enumerate() {
        let Some(planned) = schedule.wait(index) else {
            break;
        };
        let at = Instant::now();
        let result = import(root, workspace, asset);
        let mut metric = json!({
            "planned_seconds": planned, "started_ms": at.duration_since(schedule.start).as_millis(),
            "latency_ms": at.elapsed().as_millis(), "file": asset.relative_path, "sha256": asset.sha256,
        });
        match result {
            Ok(receipt) => {
                metric["stored"] = json!(receipt.source);
                metric["recognized_units"] = json!(receipt.units);
                metric["gaps"] = json!(receipt.gaps);
            }
            Err(failure) => metric["failure"] = json!(failure.code),
        }
        writeln!(events, "{metric}").unwrap();
    }
}

fn query_pair(root: &DesktopRoot, known: &SourceRef, start: Instant) -> Value {
    let observed_epoch = || {
        root.profile()
            .policy()
            .cache_stamp()
            .ok()
            .map(|stamp| stamp.epochs.policy)
    };
    let before = observed_epoch();
    let at = Instant::now();
    let lexical = root.search_work_text(TERMS);
    let lexical_ms = at.elapsed().as_millis();
    let after_lexical = observed_epoch();
    let semantic_at = Instant::now();
    let semantic = root.search_work_semantic(QUESTION, 10);
    let semantic_ms = semantic_at.elapsed().as_millis();
    let after_semantic = observed_epoch();
    let lexical_rank = lexical.as_ref().ok().and_then(|view| {
        view.hits
            .iter()
            .position(|hit| &hit.reference.source == known)
            .map(|position| position + 1)
    });
    let lexical_metadata = lexical.as_ref().ok().map(|view| {
        let screen_stream = match request(root, DesktopAction::GetScreenCaptureStatus {}) {
            Ok(DesktopView::ScreenCaptureStatus { input: Some(input), .. }) => {
                input.last_source.map(|source| source.stream_id)
            }
            _ => None,
        };
        let screen_rows = view
            .hits
            .iter()
            .filter(|hit| screen_stream == Some(hit.reference.source.stream_id))
            .count();
        let distinct_quotes = view
            .hits
            .iter()
            .map(|hit| hit.exact_text.as_str())
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        json!({"hits":view.hits.len(),"window_hits":screen_rows,
            "distinct_quotes":distinct_quotes,"target_rank_one_based":lexical_rank})
    });
    let semantic_hit = semantic
        .as_ref()
        .is_ok_and(|result| result.hits.iter().any(|hit| &hit.reference.source == known));
    json!({
        "started_ms": at.duration_since(start).as_millis(),
        "lexical_ms": lexical_ms, "semantic_ms": semantic_ms,
        "semantic_started_ms": semantic_at.duration_since(start).as_millis(),
        "lexical_expected_source": lexical_rank.is_some(), "semantic_expected_source": semantic_hit,
        "lexical_distribution":lexical_metadata,
        "lexical_failure": lexical.err().map(|failure| failure.code),
        "semantic_failure": semantic.err().map(|failure| failure.code),
        "policy_before": before, "policy_after_lexical": after_lexical,
        "policy_after_semantic": after_semantic,
    })
}

fn scheduled_queries(root: &DesktopRoot, folder: &Path, known: &SourceRef, schedule: &Schedule) {
    let mut rows = journal(folder, "queries.jsonl");
    let mut retries = journal(folder, "query-reissues.jsonl");
    for index in 0..schedule.rounds {
        let Some(planned) = schedule.wait(index) else {
            break;
        };
        let mut first = query_pair(root, known, schedule.start);
        first["planned_seconds"] = json!(planned);
        writeln!(rows, "{first}").unwrap();
        if !first["lexical_failure"].is_null() || !first["semantic_failure"].is_null() {
            let retries_at = schedule.start + Duration::from_secs(planned + 2);
            thread::sleep(retries_at.saturating_duration_since(Instant::now()));
            if !schedule.stopped.load(Ordering::Acquire) {
                let mut retry = query_pair(root, known, schedule.start);
                retry["planned_seconds"] = json!(planned);
                writeln!(retries, "{retry}").unwrap();
            }
        }
    }
}

#[test]
#[ignore = "actual timed public data replay with real WASAPI, WGC, OCR, imports and local BGE"]
fn actual_joint_perception_import_and_retrieval() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let folder = PathBuf::from(std::env::var_os("MEMOWEAVE_JOINT_SOAK_DIR").unwrap())
        .canonicalize()
        .unwrap();
    assert_eq!(folder.parent().unwrap(), workspace.join(".local"));
    let seconds: u64 = std::env::var("MEMOWEAVE_JOINT_SOAK_SECONDS")
        .unwrap()
        .parse()
        .unwrap();
    let (interval, rounds, visible_update_secs) = match seconds {
        90 => (25, 3, 15),
        300 => (45, 7, 3),
        1800 => (60, 28, 15),
        7200 => (250, 28, 15),
        _ => panic!("use the 90-, 300-, 1800-, or 7200-second schedule"),
    };
    let python = PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let profile = tempfile::tempdir_in(&folder).unwrap();
    let setup = Instant::now();
    let worker = Arc::new(ImportWorkerClient::open(&workspace, python.clone()).unwrap());
    let root = DesktopRoot::open_with_import_runtime(profile.path(), None, Some(worker)).unwrap();
    memory(&root, true);
    root.configure_import_speech(&workspace, python.clone())
        .unwrap();
    root.configure_image_text(&workspace, python.clone())
        .unwrap();
    root.configure_semantic_retrieval(&workspace, python.clone())
        .unwrap();
    root.configure_screen_capture(&workspace.join("target/debug/screen-worker.exe"))
        .unwrap();

    let inventory: Inventory = serde_json::from_slice(
        &fs::read(workspace.join("evals/fixtures/public/inventory-all.json")).unwrap(),
    )
    .unwrap();
    let mut docs = inventory
        .assets
        .into_iter()
        .filter(|asset| {
            (asset
                .relative_path
                .starts_with("microsoft-PowerToys/doc/specs/")
                || asset
                    .relative_path
                    .starts_with("microsoft-terminal/doc/specs/"))
                && asset.relative_path.ends_with(".md")
        })
        .collect::<Vec<_>>();
    docs.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    assert_eq!(docs.len(), 30);
    let selected = |path| {
        docs.iter()
            .find(|asset| asset.relative_path == path)
            .unwrap()
    };
    let known = import(&root, &workspace, selected(FANCYZONES)).unwrap();
    import(&root, &workspace, selected(SPECS_README)).unwrap();
    let index_at = Instant::now();
    let DesktopView::SemanticRebuilt {
        receipt: generation,
    } = ask(
        &root,
        DesktopAction::RebuildSemanticIndex {
            expected_policy: epoch(&root),
        },
    )
    else {
        panic!("actual two-document semantic generation")
    };
    assert_eq!(generation.sources, 2);
    let index_build_ms = index_at.elapsed().as_millis();

    let run_seconds = (seconds + 150).to_string();
    let audio_ready = folder.join("player.json");
    let audio_log = folder.join("player.log");
    let player = spawn(
        &python,
        &workspace.join("tools/build/perception-public-player.py"),
        &[
            "--ready",
            audio_ready.to_str().unwrap(),
            "--seconds",
            &run_seconds,
            "--gain",
            "0.08",
        ],
        &audio_log,
    );
    let public_audio = ready(&audio_ready, &audio_log);
    assert_eq!(public_audio["pid"], player.0.id());
    let window_ready = folder.join("window.json");
    let window_log = folder.join("window.log");
    let control = folder.join("window-control.json");
    let window = PublicWindow {
        process: spawn(
            &workspace.join(".venv/Scripts/python.exe"),
            &workspace.join("tools/build/screen-public-window.py"),
            &[
                "--ready",
                window_ready.to_str().unwrap(),
                "--control",
                control.to_str().unwrap(),
                "--seconds",
                &run_seconds,
                "--activate",
            ],
            &window_log,
        ),
        control: control.clone(),
    };
    let public_window = ready(&window_ready, &window_log);
    let speech = root.stage_audio_process(player.0.id()).unwrap();
    ask(
        &root,
        DesktopAction::StartAudioInput {
            selection: speech.id,
            expected_policy: epoch(&root),
        },
    );
    let visual = root
        .stage_screen_window(public_window["hwnd"].as_u64().unwrap())
        .unwrap();
    ask(
        &root,
        DesktopAction::StartScreenWindow {
            selection: visual.id,
            expected_policy: epoch(&root),
        },
    );
    let setup_ms = setup.elapsed().as_millis();

    let start = Instant::now();
    let schedule = Schedule {
        start,
        interval,
        rounds,
        stopped: AtomicBool::new(false),
    };
    let mut trace = journal(&folder, "capture.jsonl");
    thread::scope(|scope| {
        scope.spawn(|| scheduled_imports(&root, &workspace, &folder, &docs, &schedule));
        scope.spawn(|| scheduled_queries(&root, &folder, &known.source, &schedule));
        let mut phase = 0;
        while start.elapsed() < Duration::from_secs(seconds) {
            let next = start.elapsed().as_secs() / visible_update_secs;
            if next != phase {
                phase = next;
                fs::write(
                    &control,
                    json!({"id":RunId::new(),"action":"document","index":phase%2}).to_string(),
                )
                .unwrap();
            }
            let audio = audio(&root);
            let screen = screen(&root);
            let (depth, oldest) = active_jobs(&root);
            writeln!(
                trace,
                "{}",
                json!({"elapsed_ms":start.elapsed().as_millis(),"audio":audio,"screen":screen,
                    "active_job_depth": depth,"oldest_active_job_age_ms": oldest,
                    "root_running_permits": root.work_registry().active_count().unwrap()})
            )
            .unwrap();
            if audio.input_stopped || screen.input_stopped {
                schedule.stopped.store(true, Ordering::Release);
                break;
            }
            thread::sleep(Duration::from_secs(1));
        }
    });
    let elapsed_ms = start.elapsed().as_millis();
    let stopping = Instant::now();
    ask(
        &root,
        DesktopAction::StopAudioInput {
            input: AudioInputKind::Computer,
        },
    );
    ask(&root, DesktopAction::StopScreenCapture {});
    let (tail_audio, tail_screen) = loop {
        let audio = audio(&root);
        let screen = screen(&root);
        if audio.input_stopped
            && !audio.cleanup_pending
            && screen.input_stopped
            && !screen.cleanup_pending
        {
            break (audio, screen);
        }
        assert!(stopping.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(40));
    };
    let stop_and_join_ms = stopping.elapsed().as_millis();
    assert!(tail_audio.recognized_units > 0 && tail_screen.parsed_frames > 0);
    drop(window);
    drop(player);

    let jobs: Vec<(String,String,Option<String>)> = root.profile().storage().read_view().query(|db|{
        db.query_map("SELECT json_extract(spec_json,'$.kind'),state,result_json FROM sto_jobs WHERE json_extract(spec_json,'$.kind') IN('wac.audio.process','scr.visible.process')",[],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?)))
    }).unwrap();
    let jobs = jobs
        .into_iter()
        .map(|(kind, state, body)| {
            let decoded = body.and_then(|text| serde_json::from_str::<Value>(&text).ok());
            let latency = decoded
                .as_ref()
                .and_then(|result| result["processing_ms"].as_u64());
            json!({"kind":kind,"state":state,"processing_ms":latency})
        })
        .collect::<Vec<_>>();
    drop(root);
    let reopen_at = Instant::now();
    let reopened = DesktopRoot::open(profile.path(), None).unwrap();
    let open_ms = reopen_at.elapsed().as_millis();
    let configure_at = Instant::now();
    reopened
        .configure_semantic_retrieval(&workspace, python)
        .unwrap();
    let component_ms = configure_at.elapsed().as_millis();
    let mut cold = query_pair(&reopened, &known.source, reopen_at);
    cold["root_open_ms"] = json!(open_ms);
    cold["component_setup_ms"] = json!(component_ms);
    drop(reopened);
    let disk_bytes = profile_bytes(profile.path()).unwrap();
    let result = json!({"actual_joint_default_root": true,"actual_wasapi":true,"actual_wgc":true,
        "model_generation_requests":0,"indexes_initial_sources":generation.sources,"initial_vectors":generation.vectors,
        "scheduled_imports":schedule.rounds,"scheduled_retrieval_cycles":schedule.rounds,
        "unexpected_capture_stop":schedule.stopped.load(Ordering::Acquire),
        "setup_ms":setup_ms,"initial_semantic_build_ms":index_build_ms,"target_seconds":seconds,"elapsed_ms":elapsed_ms,
        "actual_audio_public_fixture":public_audio,"actual_screen_public_fixture":public_window,
        "stopped_audio":tail_audio,"stopped_screen":tail_screen,"capture_jobs":jobs,"cold_reopen":cold,
        "stop_and_join_ms":stop_and_join_ms,"profile_bytes_at_end":disk_bytes});
    fs::write(
        folder.join("runtime-summary.json"),
        serde_json::to_vec_pretty(&result).unwrap(),
    )
    .unwrap();
}

#![cfg(windows)]
use memoweave_app_runtime::{desktop_root::DesktopRoot, native_import::SelectedImport};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::{importers::ImportWorkerClient, *};
use memoweave_policy::*;
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Instant};
#[path = "cases/desktop_speech_live.rs"]
mod live;
#[path = "cases/desktop_speech_paced.rs"]
mod paced;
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
fn adopt(root: &DesktopRoot, path: &std::path::Path, purpose: ImportUse) -> ImportAdoption {
    let file = root
        .stage_selected_import(SelectedImport::open(path).unwrap())
        .unwrap();
    let DesktopView::ImportAdopted { adoption } = ask(
        root,
        DesktopAction::AdoptImportFile {
            id: file.id,
            purpose,
            expected_policy: root.profile().policy().cache_stamp().unwrap().epochs.policy,
        },
    )
    .unwrap() else {
        panic!()
    };
    adoption
}
#[test]
fn speech_configuration_is_native_only_and_does_not_create_authority() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::ImportStatus { speech_state, .. } =
        ask(&root, DesktopAction::GetImportStatus {}).unwrap()
    else {
        panic!()
    };
    assert_eq!(speech_state, "not_configured");
    assert!(
        root.configure_import_speech(
            std::path::Path::new("relative"),
            dir.path().join("python.exe")
        )
        .is_err()
    );
    let request = serde_json::json!({"schema_version":1,"request_id":RunId::new(),"action":{"kind":"get_import_status","speech_runtime_root":"C:/untrusted"}});
    assert!(serde_json::from_value::<IpcRequest>(request).is_err());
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
#[ignore = "actual default Root, local VAD/SenseVoice, real public meeting matrix, codecs and silent boundaries"]
fn actual_imported_audio_uses_local_speech_with_positions_and_no_long_term_rows() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let client = Arc::new(ImportWorkerClient::open(&workspace, python.clone()).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open_with_import_runtime(dir.path(), None, Some(client)).unwrap();
    let setup = Instant::now();
    root.configure_import_speech(&workspace, python).unwrap();
    let setup_ms = setup.elapsed().as_secs_f64() * 1000.;
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(workspace.join("artifacts/speech/default-import-fixtures.json")).unwrap(),
    )
    .unwrap();
    let mut results = vec![];
    for case in manifest["cases"].as_array().unwrap() {
        let path = workspace.join(case["path"].as_str().unwrap());
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(&bytes)),
            case["sha256"].as_str().unwrap()
        );
        let start = Instant::now();
        let adoption = adopt(&root, &path, ImportUse::ThisQuestion);
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.;
        let (source, view) = root.temporary_import_source(adoption.id).unwrap();
        let text = view
            .units
            .iter()
            .map(|u| u.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(matches!(
            source.time.occurred,
            OccurrenceTime::Unknown { .. }
        ));
        let speech = &view
            .extensions
            .iter()
            .find(|e| e.namespace == "ING.import")
            .unwrap()
            .payload["metadata"]["speech"];
        match case["expect"].as_str().unwrap() {
            "speech" => {
                if text.trim().is_empty() || adoption.gaps > 0 {
                    std::fs::write(workspace.join("artifacts/speech/default-import-observed.json"),serde_json::to_vec_pretty(&serde_json::json!({"case":case,"adoption":adoption,"source":source,"view":view})).unwrap()).unwrap();
                }
                assert!(!text.trim().is_empty(), "{} speech={speech}", case["id"]);
                assert_eq!(adoption.gaps, 0, "{} speech={speech}", case["id"]);
                let ext = view
                    .extensions
                    .iter()
                    .find(|e| e.namespace == memoweave_speech::TRANSCRIPT_NAMESPACE)
                    .unwrap();
                let doc: memoweave_speech::TranscriptDocument =
                    serde_json::from_value(ext.payload.clone()).unwrap();
                let identity = doc.utterances[0].revisions[0]
                    .model_identity
                    .as_deref()
                    .unwrap();
                memoweave_speech::raw_import::validate_raw_import(&view, identity).unwrap();
            }
            "silence" => {
                assert!(text.is_empty());
                assert_eq!(adoption.gaps, 0);
            }
            "partial" => {
                assert!(text.is_empty());
                assert!(adoption.gaps > 0);
            }
            _ => panic!(),
        }
        for unit in &view.units {
            let reference = EvidenceRef {
                source: source.source.clone(),
                source_revision: source.revision.clone(),
                locator: EvidenceLocator::Text {
                    unit: unit.unit.clone(),
                    start_char: 0,
                    end_char: unit.text.chars().count() as u32,
                },
            };
            assert_eq!(
                resolve_position(&reference, &view).unwrap(),
                Some(unit.text.clone())
            );
            assert!(unit.audio_range.is_some());
        }
        assert!(!root.profile().memory_allowed(Stage::QueryDisplay));
        assert!(
            root.profile()
                .policy()
                .snapshot()
                .unwrap()
                .grants
                .is_empty()
        );
        let rows=root.profile().storage().read_view().query(|c|c.query_row("SELECT (SELECT COUNT(*) FROM ing_sources)+(SELECT COUNT(*) FROM ing_revisions)+(SELECT COUNT(*) FROM sto_jobs)+(SELECT COUNT(*) FROM lif_retention_entries)+(SELECT COUNT(*) FROM ret_search_documents)",[],|r|r.get::<_,i64>(0))).unwrap();
        assert_eq!(rows, 0);
        ask(
            &root,
            DesktopAction::CloseTemporaryImport { id: adoption.id },
        )
        .unwrap();
        assert!(root.temporary_import_source(adoption.id).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        results.push(serde_json::json!({"id":case["id"],"sha256":case["sha256"],"expect":case["expect"],"truth":case["truth"],"hypothesis":text,"duration":case["duration"],"elapsed_ms":elapsed_ms,"processing_ms":adoption.processing_ms,"units":adoption.units,"gaps":adoption.gaps,"speech":speech,"persistent_content_rows":rows,"closed":true}));
        println!(
            "SPEECH_IMPORT {} {elapsed_ms:.3}ms units={} gaps={}",
            case["id"], adoption.units, adoption.gaps
        );
    }
    let epoch = root.profile().policy().cache_stamp().unwrap().epochs.policy;
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: epoch,
        },
    )
    .unwrap();
    let first = &manifest["cases"][0];
    let path = workspace.join(first["path"].as_str().unwrap());
    let saved = adopt(&root, &path, ImportUse::Background);
    let (record, view) = root.imported_source(&saved.source).unwrap();
    assert_eq!(record.processing, ProcessingState::MemoryPending);
    assert!(!view.units.is_empty());
    let source = saved.source.clone();
    drop(root);
    let cold = DesktopRoot::open(dir.path(), None).unwrap();
    assert_eq!(
        serde_json::to_value(cold.imported_source(&source).unwrap().1.units).unwrap(),
        serde_json::to_value(&view.units).unwrap()
    );
    let docs = cold
        .profile()
        .storage()
        .read_view()
        .query(|c| {
            c.query_row("SELECT COUNT(*) FROM ret_search_documents", [], |r| {
                r.get::<_, i64>(0)
            })
        })
        .unwrap();
    assert!(docs > 0);
    assert!(cold.delete_source(&source).unwrap().local_complete);
    assert!(cold.imported_source(&source).is_err());
    let out = workspace.join("artifacts/speech/default-import.json");
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    std::fs::write(out,serde_json::to_vec_pretty(&serde_json::json!({"actual_default_root":true,"local_vad_asr":true,"setup_ms":setup_ms,"cases":results,"long_term_cold_and_delete":true,"index_documents":docs,"MVP_complete":false})).unwrap()).unwrap();
}
#[test]
#[ignore = "actual default Root and installed VAD/ASR on 31 hashed public Mandarin recordings"]
fn actual_mandarin_corpus_reaches_product_speech_with_verifiable_sample_ranges() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let client = Arc::new(ImportWorkerClient::open(&workspace, python.clone()).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open_with_import_runtime(dir.path(), None, Some(client)).unwrap();
    let setup = Instant::now();
    root.configure_import_speech(&workspace, python).unwrap();
    let setup_ms = setup.elapsed().as_millis();
    let manifest_bytes = std::fs::read(
        workspace.join("evals/modules/SPC/evidence-progress/public-mandarin/replay.manifest.json"),
    )
    .unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(&manifest_bytes).unwrap();
    let corpus = workspace.join("data/public/derived/spc-public-mandarin/spc-timeline-replay");
    let clips = manifest["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 31);
    let mut results = Vec::with_capacity(clips.len());
    for clip in clips {
        let leaf = clip["file"].as_str().unwrap();
        let path = corpus.join(leaf);
        assert_eq!(path.parent(), Some(corpus.as_path()));
        let measured = replay_speech_clip(
            &root,
            &path,
            clip["audio_sha256"].as_str().unwrap(),
            clip["samples"].as_u64().unwrap(),
            clip["sample_rate"].as_u64().unwrap(),
        );
        results.push(serde_json::json!({
            "file":leaf,"prompt_id":clip["prompt_id"],"category":clip["category"],
            "simulation_time":clip["synthetic_occurred_at"],"original_time_known":false,
            "source_sha256":clip["audio_sha256"],"expected":clip["reference"],
            "units":measured["units"],"gaps":measured["gaps"],"elapsed_ms":measured["elapsed_ms"],
            "processing_ms":measured["processing_ms"]
        }));
        println!(
            "SPC_PRODUCT_REPLAY {leaf} elapsed_ms={elapsed_ms:.3} units={} gaps={}",
            measured["units"].as_array().unwrap().len(),
            measured["gaps"].as_array().unwrap().len(),
            elapsed_ms = measured["elapsed_ms"].as_f64().unwrap()
        );
    }
    let durable_sources: i64 = root
        .profile()
        .storage()
        .read_view()
        .query(|c| c.query_row("SELECT COUNT(*) FROM ing_sources", [], |row| row.get(0)))
        .unwrap();
    assert_eq!(durable_sources, 0);
    let output = workspace.join("artifacts/speech/public-mandarin-product.json");
    std::fs::create_dir_all(output.parent().unwrap()).unwrap();
    let report = serde_json::json!({
        "manifest_sha256":format!("{:x}",Sha256::digest(manifest_bytes)),
        "actual_root":true,"installed_local_vad_asr":true,"generation_calls":0,
        "setup_ms":setup_ms,"durable_source_rows":durable_sources,"clips":results
    });
    std::fs::write(output, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
}

fn replay_speech_clip(
    root: &DesktopRoot,
    path: &std::path::Path,
    input_hash: &str,
    samples: u64,
    rate: u64,
) -> serde_json::Value {
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(format!("{:x}", Sha256::digest(bytes)), input_hash);
    let started = Instant::now();
    let adoption = adopt(root, path, ImportUse::ThisQuestion);
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.;
    let (record, view) = root.temporary_import_source(adoption.id).unwrap();
    assert!(matches!(
        record.time.occurred,
        OccurrenceTime::Unknown { .. }
    ));
    let layout = view.audio_layout.as_ref().unwrap();
    assert_eq!(layout.samples_per_channel, samples);
    assert_eq!(u64::from(layout.sample_rate), rate);
    let mut quotes = Vec::new();
    for unit in &view.units {
        let range = unit.audio_range.as_ref().expect("speech input range");
        let reference = EvidenceRef {
            source: record.source.clone(),
            source_revision: record.revision.clone(),
            locator: EvidenceLocator::Text {
                unit: unit.unit.clone(),
                start_char: 0,
                end_char: unit.text.chars().count().try_into().unwrap(),
            },
        };
        assert_eq!(
            resolve_position(&reference, &view).unwrap(),
            Some(unit.text.clone())
        );
        quotes.push(serde_json::json!({"text":unit.text,"audio_range":range}));
    }
    ask(
        root,
        DesktopAction::CloseTemporaryImport { id: adoption.id },
    )
    .unwrap();
    assert!(root.temporary_import_source(adoption.id).is_err());
    serde_json::json!({"units": quotes, "gaps": view.gaps, "elapsed_ms": elapsed_ms, "processing_ms": adoption.processing_ms})
}

#[test]
#[ignore = "uses pinned local AMI excerpts in an isolated work-speech evaluation directory"]
fn actual_ami_work_speech_preserves_verifiable_source_spans() {
    use std::{fs, path::Path};

    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap();
    let local = workspace.join(".local").canonicalize().unwrap();
    let corpus = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_AMI_WORK_CASES").unwrap());
    let checked = corpus.canonicalize().unwrap();
    assert_eq!(checked.parent(), Some(local.as_path()));
    assert!(corpus.file_name().unwrap().to_string_lossy().starts_with("spc-ami-work-"));
    let manifest = fs::read(corpus.join("manifest.json")).unwrap();
    let input: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
    let clips = input["clips"].as_array().unwrap();
    assert!(clips.len() >= 12);
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let client = Arc::new(ImportWorkerClient::open(workspace, python.clone()).unwrap());
    let directory = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open_with_import_runtime(directory.path(), None, Some(client)).unwrap();
    root.configure_import_speech(workspace, python).unwrap();

    let mut results = Vec::with_capacity(clips.len());
    for clip in clips {
        let name = clip["file"].as_str().unwrap();
        let file = corpus.join(name);
        assert_eq!(file.parent(), Some(corpus.as_path()));
        assert_eq!(file.canonicalize().unwrap().parent(), Some(checked.as_path()));
        let measured = replay_speech_clip(
            &root,
            &file,
            clip["sha256"].as_str().unwrap(),
            clip["samples"].as_u64().unwrap(),
            16_000,
        );
        results.push(serde_json::json!({"id":clip["id"],"measurement":measured}));
    }
    let durable_sources: i64 = root.profile().storage().read_view()
        .query(|c| c.query_row("SELECT COUNT(*) FROM ing_sources", [], |r| r.get(0))).unwrap();
    assert_eq!(durable_sources, 0);
    let report = serde_json::json!({
        "manifest_sha256":format!("{:x}", Sha256::digest(manifest)),
        "actual_root":true,"local_vad_asr":true,"generation_calls":0,
        "durable_source_rows":durable_sources,"clips":results,
    });
    fs::write(corpus.join("observed.json"), serde_json::to_vec_pretty(&report).unwrap()).unwrap();
}

#[test]
#[ignore = "pinned public AISHELL-4 room-array audio must first be downloaded locally"]
fn actual_room_array_replay_uses_product_speech_and_preserves_evidence_locations() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let client = Arc::new(ImportWorkerClient::open(&workspace, python.clone()).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open_with_import_runtime(dir.path(), None, Some(client)).unwrap();
    let setup = Instant::now();
    root.configure_import_speech(&workspace, python).unwrap();
    let setup_ms = setup.elapsed().as_millis();
    let corpus = workspace.join("data/public/derived/aishell4-meeting-eval");
    let manifest_bytes = std::fs::read(corpus.join("evaluation-local.json")).unwrap();
    let clips: Vec<serde_json::Value> = serde_json::from_slice(&manifest_bytes).unwrap();
    assert!(clips.len() >= 24);
    let mut results = Vec::new();
    for clip in clips {
        let leaf = clip["wave"].as_str().unwrap();
        let path = corpus.join(leaf);
        assert_eq!(path.parent(), Some(corpus.as_path()));
        let samples = clip["last_sample_exclusive"].as_u64().unwrap()
            - clip["first_sample"].as_u64().unwrap();
        let measured = replay_speech_clip(
            &root,
            &path,
            clip["sha256"].as_str().unwrap(),
            samples,
            16000,
        );
        println!("SPC_ROOM_REPLAY {leaf} {} ms", measured["elapsed_ms"]);
        results.push(
            serde_json::json!({"file":leaf,"source_sha256":clip["sha256"],"measurement":measured}),
        );
    }
    let durable_sources: i64 = root
        .profile()
        .storage()
        .read_view()
        .query(|c| c.query_row("SELECT COUNT(*) FROM ing_sources", [], |row| row.get(0)))
        .unwrap();
    assert_eq!(durable_sources, 0);
    let output = workspace.join("artifacts/speech/aishell4-product-local.json");
    std::fs::create_dir_all(output.parent().unwrap()).unwrap();
    let report = serde_json::json!({"manifest_sha256":format!("{:x}",Sha256::digest(manifest_bytes)),
        "actual_root":true,"installed_local_vad_asr":true,"generation_calls":0,
        "setup_ms":setup_ms,"durable_source_rows":durable_sources,"clips":results});
    std::fs::write(output, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
}

#[test]
#[ignore = "actual public meeting audio through local VAD/ASR and the current installed Codex"]
fn actual_meeting_audio_transcript_reaches_question_agent_and_closes_both_scopes() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let client = Arc::new(ImportWorkerClient::open(&workspace, python.clone()).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open_with_import_runtime(dir.path(), None, Some(client)).unwrap();
    root.configure_import_speech(&workspace, python.clone())
        .unwrap();
    root.configure_agent(&workspace, python).unwrap();
    let DesktopView::AgentSettings { settings } =
        ask(&root, DesktopAction::GetAgentSettings {}).unwrap()
    else {
        panic!()
    };
    ask(
        &root,
        DesktopAction::SetAgentSettings {
            enabled: true,
            expected_policy: settings.policy_revision,
        },
    )
    .unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(workspace.join("artifacts/speech/default-import-fixtures.json")).unwrap(),
    )
    .unwrap();
    let case = &manifest["cases"][0];
    let selected = adopt(
        &root,
        &workspace.join(case["path"].as_str().unwrap()),
        ImportUse::ThisQuestion,
    );
    let (source, view) = root.temporary_import_source(selected.id).unwrap();
    let utterance = view.units[0].text.trim().to_owned();
    assert!(!utterance.is_empty());
    let id = RunId::new();
    let start = Instant::now();
    dispatch(root.as_ref(),"main","tauri://localhost",&IpcRequest{schema_version:1,request_id:id,action:DesktopAction::ChatSendWithInputs{text:"请逐字给出本次音频转写得到的原话并引用来源。它是否足以说明工作已完成？请区分原话、识别不确定性和实际完成凭证。".into(),event_refs:vec![],input_ids:vec![selected.id]}}).unwrap();
    let message = loop {
        let DesktopView::ChatMessage { message } =
            ask(&root, DesktopAction::ChatRead { id }).unwrap()
        else {
            panic!()
        };
        if !["retrieving", "answering"].contains(&message.state.as_str()) {
            break message;
        }
        assert!(start.elapsed().as_secs() < 180);
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert_eq!(message.state, "answered", "{}", message.detail);
    let answer = serde_json::to_string(&message.answer).unwrap();
    std::fs::write(
        workspace.join("artifacts/speech/default-audio-question-observed.json"),
        serde_json::to_vec_pretty(&serde_json::json!({"source_text":utterance,"message":message}))
            .unwrap(),
    )
    .unwrap();
    assert!(
        answer.contains(&utterance),
        "actual answer omitted raw recognition: {answer}"
    );
    assert!(
        message
            .citations
            .iter()
            .any(|c| c.id.starts_with('S') && c.label.contains(&source.display_name))
    );
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.;
    ask(&root, DesktopAction::ChatClose { id }).unwrap();
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    while root.temporary_import_source(selected.id).is_ok() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let rows=root.profile().storage().read_view().query(|c|c.query_row("SELECT (SELECT COUNT(*) FROM ing_sources)+(SELECT COUNT(*) FROM ing_revisions)+(SELECT COUNT(*) FROM ret_search_documents)",[],|r|r.get::<_,i64>(0))).unwrap();
    assert_eq!(rows, 0);
    assert!(!root.profile().memory_allowed(Stage::QueryDisplay));
    assert!(
        !root
            .profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .iter()
            .any(|g| matches!(g.use_scope, UseScope::RunOnly { .. }))
    );
    let result = serde_json::json!({"actual_default_root":true,"actual_local_vad_asr":true,"actual_current_codex":true,"input_sha256":case["sha256"],"elapsed_ms":elapsed_ms,"transcript":utterance,"answer":message.answer,"citations":message.citations,"persistent_content_rows":rows,"both_scopes_closed":true,"MVP_complete":false});
    std::fs::write(
        workspace.join("artifacts/speech/default-audio-question.json"),
        serde_json::to_vec_pretty(&result).unwrap(),
    )
    .unwrap();
    println!("AUDIO_QUESTION local_vad_asr=true actual_codex=true elapsed_ms={elapsed_ms:.3}");
}
#[test]
#[ignore = "actual local speech cancellation after the first committed utterance of a 65-second public replay"]
fn actual_closing_audio_after_first_transcript_cancels_parent_and_rejects_late_results() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let client = Arc::new(ImportWorkerClient::open(&workspace, python.clone()).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open_with_import_runtime(dir.path(), None, Some(client)).unwrap();
    root.configure_import_speech(&workspace, python).unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(workspace.join("artifacts/speech/default-import-fixtures.json")).unwrap(),
    )
    .unwrap();
    let case = manifest["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "public_meeting_replay_65s")
        .unwrap();
    let selected = root
        .stage_selected_import(
            SelectedImport::open(&workspace.join(case["path"].as_str().unwrap())).unwrap(),
        )
        .unwrap();
    let worker = root.clone();
    let epoch = root.profile().policy().cache_stamp().unwrap().epochs.policy;
    let join = std::thread::spawn(move || {
        ask(
            &worker,
            DesktopAction::AdoptImportFile {
                id: selected.id,
                purpose: ImportUse::ThisQuestion,
                expected_policy: epoch,
            },
        )
    });
    let deadline = Instant::now() + std::time::Duration::from_secs(60);
    loop {
        if root
            .temporary_import_source(selected.id)
            .is_ok_and(|(_, v)| !v.units.is_empty())
        {
            break;
        }
        assert!(
            !join.is_finished(),
            "audio unexpectedly finished before the first observable transcript"
        );
        assert!(Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(root.work_registry().active_count().unwrap() > 0);
    let start = Instant::now();
    ask(
        &root,
        DesktopAction::CloseTemporaryImport { id: selected.id },
    )
    .unwrap();
    assert!(root.temporary_import_source(selected.id).is_err());
    assert!(join.join().unwrap().is_err());
    ask(
        &root,
        DesktopAction::CloseTemporaryImport { id: selected.id },
    )
    .unwrap();
    assert_eq!(root.work_registry().active_count().unwrap(), 0);
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.;
    assert!(elapsed_ms < 5000.);
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .is_empty()
    );
    std::fs::write(workspace.join("artifacts/speech/default-import-cancel.json"),serde_json::to_vec_pretty(&serde_json::json!({"actual_default_root":true,"after_first_transcript":true,"parent_exited":true,"late_read_denied":true,"elapsed_ms":elapsed_ms,"kernel_handle_observation":false})).unwrap()).unwrap();
    println!(
        "AUDIO_CANCEL after_first_transcript=true parent_exited=true elapsed_ms={elapsed_ms:.3}"
    );
}

#![cfg(windows)]
use memoweave_app_runtime::desktop_root::DesktopRoot;
use memoweave_desktop::*;
use memoweave_domain::*;
use std::{path::{Path, PathBuf},time::{Duration,Instant}};
fn ask(root:&DesktopRoot,action:DesktopAction)->Result<DesktopView,UiError>{dispatch(root,"main","tauri://localhost",&IpcRequest{schema_version:1,request_id:RunId::new(),action})}
fn state(root:&DesktopRoot)->AudioCaptureState{let DesktopView::AudioCaptureStatus{mut inputs,..}=ask(root,DesktopAction::GetAudioCaptureStatus{}).unwrap() else{panic!()};inputs.remove(0)}
#[test]
#[ignore="explicitly authorized physical microphone and phone-speaker public playback only; not ordinary regression"]
fn actual_connected_microphone_with_public_phone_speaker(){
    assert_eq!(std::env::var("MEMOWEAVE_PHYSICAL_MIC").as_deref(),Ok("1"));
    let workspace=Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let fixture = std::env::var_os("MEMOWEAVE_PHYSICAL_MIC_FIXTURE").map(PathBuf::from);
    let long = fixture.is_some();
    let folder = fixture.unwrap_or_else(|| workspace.join(".local/physical-microphone"));
    std::fs::create_dir_all(&folder).unwrap();
    let folder = folder.canonicalize().unwrap();
    assert_eq!(folder.parent().unwrap(), workspace.join(".local").canonicalize().unwrap());
    let profile=tempfile::tempdir_in(workspace.join(".local")).unwrap();let root=DesktopRoot::open(profile.path(),None).unwrap();
    let setup=Instant::now();let policy=root.profile().policy().cache_stamp().unwrap().epochs.policy;
    ask(&root,DesktopAction::SetMemorySettings{enabled:true,expected_policy:policy}).unwrap();
    root.configure_import_speech(&workspace,std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap())).unwrap();
    let DesktopView::AudioInputs{options,policy_revision}=ask(&root,DesktopAction::ListAudioInputs{}).unwrap() else{panic!()};
    let expected_label = std::env::var("MEMOWEAVE_PHYSICAL_MIC_LABEL").ok();
    let available = |input: &&AudioInputOption| {
        input.input == AudioInputKind::Microphone
            && expected_label.as_ref().is_none_or(|label| input.label.contains(label))
    };
    let input = options.iter().filter(available).find(|option| option.default)
        .or_else(|| options.iter().find(available)).expect("connected test microphone");
    let label=input.label.clone();let setup_ms=setup.elapsed().as_secs_f64()*1000.;
    std::fs::write(folder.join("ready.json"),serde_json::to_vec(&serde_json::json!({"ready":true,"input":label,"setup_ms":setup_ms})).unwrap()).unwrap();
    let wait=Instant::now();while !folder.join("playing.json").exists(){assert!(wait.elapsed()<Duration::from_secs(45),"phone public playback did not start; microphone never opened");std::thread::sleep(Duration::from_millis(50));}
    ask(&root,DesktopAction::StartAudioInput{selection:input.id,expected_policy:policy_revision}).unwrap();
    let began=Instant::now();let mut samples=vec![];
    let capture_started_utc_ms = chrono::Utc::now().timestamp_millis();
    let planned_seconds = if long {
        let plan: serde_json::Value = serde_json::from_slice(&std::fs::read(folder.join("fixture.json")).unwrap()).unwrap();
        let seconds = plan["wave_seconds"].as_u64().unwrap();
        assert!(matches!(seconds, 185 | 605), "unexpected authorized playback duration");
        seconds
    } else {
        60
    };
    let limit = planned_seconds + 5;
    let interval = if long { 500 } else { 200 };
    while began.elapsed()<Duration::from_secs(limit){
        let s=state(&root);samples.push(serde_json::json!({"elapsed_ms":began.elapsed().as_millis(),"state":s}));
        std::fs::write(folder.join("state.json"),serde_json::to_vec(&samples.last()).unwrap()).unwrap();
        assert!(!s.input_stopped,"physical microphone stopped unexpectedly: {s:?}");
        if folder.join("ended.json").exists() && (long || s.stored_chunks>=2&&s.recognized_units>0) {break;}
        std::thread::sleep(Duration::from_millis(interval));
    }
    let input_seconds = began.elapsed().as_secs_f64();
    let observed=state(&root);let at=Instant::now();ask(&root,DesktopAction::StopAudioInput{input:AudioInputKind::Microphone}).unwrap();let stop_request_ms=at.elapsed().as_secs_f64()*1000.;let initial_stop=state(&root);
    let mut stopped=initial_stop.clone();
    while !stopped.input_stopped||stopped.cleanup_pending {assert!(at.elapsed()<Duration::from_secs(5),"real microphone stop did not settle: {stopped:?}");std::thread::sleep(Duration::from_millis(10));stopped=state(&root);}
    let stop_ms=at.elapsed().as_secs_f64()*1000.;
    let stamp=root.profile().policy().cache_stamp().unwrap().epochs;
    let DesktopView::WorkObservations{items,..}=ask(&root,DesktopAction::ListWorkObservations{after:None}).unwrap() else{panic!()};
    let metrics=serde_json::json!({"actual_microphone":true,"phone_speaker_public_playback":true,"input":label,"setup_ms":setup_ms,"capture_seconds":began.elapsed().as_secs_f64(),"observed":observed,"initial_stop":initial_stop,"stopped":stopped,"stop_request_ms":stop_request_ms,"stop_ms":stop_ms,"samples":samples,"observed_episodes":items.len(),"epochs":stamp,"asr_quality_passed":false,"limits":"Physical path only; no PCM injection. Ambient acoustics are uncontrolled. This short smoke is not the ten-minute performance/card acceptance or CER result.","MVP_complete":false});
    let out = if long { folder.join("capture.json") } else { workspace.join("artifacts/audio/physical-microphone.json") };
    let mut metrics = metrics;
    if long {
        assert!(folder.join("ended.json").exists(), "public playback did not complete");
        assert!(input_seconds >= (planned_seconds - 5) as f64, "the physical capture lasted {input_seconds}s");
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(state(&root).frames, stopped.frames);
        assert_eq!(state(&root).last_captured_sequence, stopped.last_captured_sequence);
        metrics["capture_seconds"] = serde_json::json!(input_seconds);
        metrics["capture_started_utc_ms"] = serde_json::json!(capture_started_utc_ms);
        metrics["limits"] = serde_json::json!("Physical path with fixed public playback. Ambient acoustics are uncontrolled. Per-job latency covers local VAD and ASR.");
        let (stored, jobs) = saved_audio(&root, &folder);
        assert!(stored > 0 && stopped.frames >= stored);
        metrics["stored_native_frames"] = serde_json::json!(stored);
        metrics["captured_not_stored_native_frames"] = serde_json::json!(stopped.frames - stored);
        metrics["speech_jobs"] = jobs;
    }
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();std::fs::write(out,serde_json::to_vec_pretty(&metrics).unwrap()).unwrap();
    assert!(observed.frames>16000&&observed.stored_chunks>=2&&stopped.input_stopped&&!stopped.cleanup_pending);
    assert!(observed.recognized_units>0,"no physical public speech recognized; inspect test placement/route, do not substitute process loopback");
}

fn saved_audio(root: &DesktopRoot, folder: &Path) -> (u64, serde_json::Value) {
    use memoweave_ingestion::{EvidenceLocator, SourceRecord};
    use serde_json::{Value, json};

    let reader = root.profile().storage().read_view();
    let sources: Vec<String> = reader.query(|connection| {
        connection.query_map("SELECT current_json FROM ing_sources ORDER BY recorded_ms", [], |r| r.get(0))
    }).unwrap();
    let mut frames = 0;
    let mut units = Vec::new();
    for source in sources {
        let source: SourceRecord = serde_json::from_str(&source).unwrap();
        assert_eq!(source.kind, SourceKind::Microphone);
        let (_, view) = root.imported_source(&source.source).unwrap();
        let capture = view.extensions.iter().find(|item| item.namespace == "WAC.capture").unwrap();
        frames += capture.payload["capture"]["chunk"]["original_frames"].as_u64().unwrap();
        let OccurrenceTime::Interval { range } = source.time.occurred else {
            assert!(view.units.is_empty(), "recognized microphone source needs a native time interval");
            continue;
        };
        assert!(source.time.monotonic.is_some());
        let start = range.start.utc.timestamp_millis();
        for unit in view.units {
            if let Some(EvidenceLocator::Audio { start_sample, end_sample, sample_rate, .. }) = unit.audio_range {
                let time_at = |sample| start + i64::try_from(sample * 1000 / u64::from(sample_rate)).unwrap();
                units.push(json!({"start_ms":time_at(start_sample), "end_ms":time_at(end_sample), "text":unit.text}));
            }
        }
    }
    // The controller reads and removes this small transient file. Retained evidence contains only scores.
    std::fs::write(folder.join("transient-units.json"), serde_json::to_vec(&units).unwrap()).unwrap();
    let rows: Vec<(String, Option<String>)> = reader.query(|connection| {
        connection.query_map("SELECT state,result_json FROM sto_jobs WHERE json_extract(spec_json,'$.kind')='wac.audio.process'", [], |r| Ok((r.get(0)?, r.get(1)?)))
    }).unwrap();
    let mut jobs = std::collections::BTreeMap::new();
    let mut processing_ms = Vec::new();
    for (state, result) in rows {
        if let Some(result) = result {
            let result: Value = serde_json::from_str(&result).unwrap();
            processing_ms.extend(result["processing_ms"].as_u64());
        }
        *jobs.entry(state).or_insert(0) += 1;
    }
    (frames, json!({"states":jobs,"processing_ms":processing_ms}))
}

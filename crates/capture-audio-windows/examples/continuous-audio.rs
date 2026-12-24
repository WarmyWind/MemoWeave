//! Actual public-process continuous benchmark; model dependencies are dev-only, not a WAC production edge.
#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use memoweave_capture_audio_windows::{
        buffer::*, ingest::*, native::*, pump::*, resample::*, *,
    };
    use memoweave_domain::*;
    use memoweave_ingestion::{AudioLayout, SourceStore};
    use memoweave_model_gateway::*;
    use memoweave_policy::UseScope;
    use memoweave_speech::*;
    use memoweave_storage::{BlobStore, MigrationRegistry, ProfileKey, Storage};
    use std::{
        sync::{Arc, atomic::AtomicBool, mpsc::sync_channel},
        time::{Duration, Instant},
    };
    let args: Vec<_> = std::env::args().collect();
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?;
    let folder = std::path::PathBuf::from(&args[1]);
    let pids = [args[2].parse::<u32>()?, args[3].parse()?];
    let total = args[4].parse::<u64>()?;
    let phase = args[5].parse::<u64>()?;
    if !(30..=7500).contains(&total) || phase == 0 || phase > total {
        return Err("invalid duration".into());
    }
    let python = std::path::PathBuf::from(
        std::env::var_os("MEMOWEAVE_BASE_PYTHON").ok_or("base python required")?,
    );
    let vad = Arc::new(LocalProvider::open(config_for_install(
        &root,
        python.clone(),
        "vad",
    ))?);
    let asr = Arc::new(LocalProvider::open(config_for_install(
        &root, python, "asr",
    ))?);
    let recognizer = SpeechRecognizer::new(
        asr.clone(),
        AsrCapabilities::sense_voice(asr.model_identity().into()),
    )?;
    let mut registry = MigrationRegistry::default();
    registry.register(memoweave_ingestion::migration())?;
    let profile = uuid::Uuid::new_v4();
    // A future cold readback needs both the nonsecret profile ID and the
    // Windows-protected master. Never include the latter in evidence exports.
    std::fs::write(
        folder.join("benchmark-profile.json"),
        serde_json::to_vec(
            &serde_json::json!({"schema_version":1,"id":profile,"public_fixture":true}),
        )?,
    )?;
    let key = ProfileKey::load_or_create_dpapi(&folder.join("keys"), profile)?;
    let db = Storage::open(folder.join("continuous.db"), key.database_key()?, &registry)?;
    let blobs = Arc::new(BlobStore::new(folder.join("blobs"), &key)?);
    let resource = "actual-public-continuous-process";
    let source = Arc::new(SourceStore::new(
        db.module_writer("ING")?,
        db.read_view(),
        blobs,
        Arc::new(move |r, _| {
            r.resource.id == resource
                && r.kind == SourceKind::SystemAudio
                && r.epochs.policy == 1
                && r.epochs.deletion == 1
                && r.use_scope == UseScope::LongTerm
        }),
    ));
    let device = DeviceId::new();
    let boot = BootId::new();
    let started = Instant::now();
    let mut phases = Vec::new();
    let mut committed_chunks = 0;
    let mut transcript_commits = 0;
    let mut index = 0;
    while started.elapsed() < Duration::from_secs(total) {
        eprintln!("opening_phase={} public_pid={}", index, pids[index % 2]);
        let route = select_process(pids[index % 2])?;
        eprintln!("selected_route={route:?}");
        let exact = route.clone();
        let gate: CaptureGate = Arc::new(move |r| *r == exact);
        let identity = CaptureIdentity {
            stream_id: StreamId::new(),
            route: route.clone(),
            resource_id: resource.into(),
            scope: UseScope::LongTerm,
            epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
            clock: clock_anchor(device, boot, "Asia/Shanghai".into())?,
        };
        let sources = source.clone();
        let output = folder.clone();
        let worker_identity = identity.clone();
        let worker_vad = vad.clone();
        let worker_asr = asr.clone();
        let (tx, rx) = sync_channel::<RawAudioBlock>(2);
        let worker = std::thread::spawn(move || -> Result<(usize, u64), String> {
            let speech = TranscriptStore::new(
                sources.clone(),
                Arc::new(move |_, r| {
                    r.resource.id == resource && r.epochs.policy == 1 && r.epochs.deletion == 1
                }),
            );
            let sink = IngestionSink {
                sources: sources.clone(),
                gate: Arc::new(move |id| {
                    id.resource_id == resource && id.epochs.policy == 1 && id.epochs.deletion == 1
                }),
            };
            let recognizer = SpeechRecognizer::new(
                worker_asr.clone(),
                AsrCapabilities::sense_voice(worker_asr.model_identity().into()),
            )
            .map_err(|e| e.to_string())?;
            let mut dsp = None;
            let mut stored_in_phase = 0;
            let mut transcripts_in_phase = 0;
            for block in rx {
                let began = Instant::now();
                let mut source = sink
                    .accept(&worker_identity, &block)
                    .map_err(|e| e.to_string())?;
                let raw_done = began.elapsed().as_millis();
                let model = dsp
                    .get_or_insert_with(|| BlockResampler::new(block.format.sample_rate).unwrap())
                    .process(&block)
                    .map_err(|e| e.to_string())?;
                let pcm = zeroize::Zeroizing::new(
                    model
                        .mono
                        .iter()
                        .flat_map(|v| v.to_le_bytes())
                        .collect::<Vec<_>>(),
                );
                let request = InferenceRequest {
                    schema_version: 1,
                    request_id: JobId::new(),
                    capability: Capability::Vad,
                    model_identity: worker_vad.model_identity().into(),
                    input_revision: source.revision.clone(),
                    source: source.source.clone(),
                    epochs: source.epochs.clone(),
                    use_scope: source.use_scope.clone(),
                    input: InferenceInput::Audio {
                        pcm_f32_base64: STANDARD.encode(&pcm),
                        sample_rate: 16000,
                        channels: 1,
                        offset_ms: 0,
                    },
                };
                let live = || source.resource.id == resource;
                let result = worker_vad
                    .infer_checked(&request, &AtomicBool::new(false), live)
                    .map_err(|e| e.to_string())?;
                let InferenceOutput::Vad {
                    segments,
                    covered_samples,
                } = result.output
                else {
                    return Err("wrong VAD output".into());
                };
                if covered_samples != model.mono.len() as u64 {
                    return Err("VAD coverage mismatch".into());
                }
                let mut transcribed = 0;
                let mut text_hashes = Vec::new();
                for span in segments {
                    if span.end_sample - span.start_sample < 3200 {
                        continue;
                    }
                    let edit = TranscriptEdit {
                        operation_id: JobId::new(),
                        expected_source_revision: source.revision.clone(),
                        utterance_id: None,
                        segment: AudioSegment {
                            core_start: span.start_sample,
                            core_end: span.end_sample,
                            input_start: span.start_sample,
                            input_end: span.end_sample,
                            forced_split: false,
                            quality: SegmentQuality::Normal,
                        },
                        audio_layout: AudioLayout {
                            samples_per_channel: model.mono.len() as u64,
                            sample_rate: 16000,
                            channels: 1,
                        },
                        channel: 0,
                        text: String::new(),
                        input_fingerprint: None,
                    };
                    let commit = recognizer
                        .transcribe_pcm(
                            &speech,
                            &source,
                            edit,
                            &model.mono[span.start_sample as usize..span.end_sample as usize],
                            &RecognitionOptions::default(),
                        )
                        .map_err(|e| e.to_string())?;
                    source = commit.source;
                    transcribed += 1;
                    use sha2::{Digest, Sha256};
                    for unit in commit.document.utterances {
                        if let Some(last) = unit.revisions.last() {
                            text_hashes.push(format!(
                                "{:x}",
                                Sha256::digest(last.effective_text.as_bytes())
                            ))
                        }
                    }
                }
                let row = serde_json::json!({"stream":worker_identity.stream_id,"sequence":block.sequence,"native_first_frame":block.first_frame,"native_end_frame":block.end_frame,"frames":block.frames(),"stored":true,"source_entity":source.revision.entity_id,"content_sha256":source.content_sha256,"raw_commit_ms":raw_done,"pipeline_ms":began.elapsed().as_millis(),"model_samples":model.mono.len(),"transcript_commits":transcribed,"transcript_hashes":text_hashes});
                use std::io::Write;
                let mut log = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(output.join("chunks.jsonl"))
                    .map_err(|e| e.to_string())?;
                writeln!(log, "{row}").map_err(|e| e.to_string())?;
                stored_in_phase += 1;
                transcripts_in_phase += transcribed;
            }
            Ok((stored_in_phase, transcripts_in_phase))
        });
        let remaining = Duration::from_secs(total).saturating_sub(started.elapsed());
        let report = run_capture(
            route,
            gate,
            &AtomicBool::new(false),
            remaining.min(Duration::from_secs(phase)),
            tx,
        )?;
        let (stored_in_phase, transcripts_in_phase) = worker.join().map_err(|_| "sink panic")??;
        let summary = serde_json::json!({"phase":index,"public_process":pids[index%2],"stream":identity.stream_id,"capture":report,"actual_committed_sources":stored_in_phase,"elapsed_seconds":started.elapsed().as_secs_f64()});
        std::fs::write(
            folder.join(format!("phase-{index}.json")),
            serde_json::to_vec_pretty(&summary)?,
        )?;
        phases.push(summary);
        committed_chunks += stored_in_phase;
        transcript_commits += transcripts_in_phase;
        index += 1;
    }
    let count = db.read_view().query(|c| {
        c.query_row("SELECT count(*) FROM ing_sources", [], |r| {
            r.get::<_, u32>(0)
        })
    })?;
    let result = serde_json::json!({"actual_wasapi":true,"actual_appcontainer_silero_sensevoice":true,"requested_seconds":total,"wall_seconds":started.elapsed().as_secs_f64(),"phases":phases,"sources":count,"committed_chunks":committed_chunks,"transcript_commits":transcript_commits,"vad_model":vad.model_identity(),"asr_model":recognizer.capabilities().model_identity,"scope":"explicit public player process trees with per-phase new streams; original PCM/WAV stored encrypted; scalar/hash-only logs; benchmark authorization fixtures are not a production Root"});
    std::fs::write(
        folder.join("result.json"),
        serde_json::to_vec_pretty(&result)?,
    )?;
    vad.unload();
    asr.unload();
    println!("{result}");
    Ok(())
}
#[cfg(not(windows))]
fn main() {}

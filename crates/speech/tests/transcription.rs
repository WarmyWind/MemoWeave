mod common;
use common::*;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_model_gateway::*;
use memoweave_policy::UseScope;
use memoweave_speech::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[test]
fn provisional_final_and_time_revision_keep_one_utterance_and_stable_unit() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, speech) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let bytes = b"position-contract audio fixture, not ASR quality";
    let source = sources.accept(record(bytes), bytes).unwrap();
    let first = speech
        .record_recognition(
            &source,
            edit(&source, "周五请交预算表。"),
            "local-sensevoice",
        )
        .unwrap();
    let first_change = first.change.unwrap();
    assert!(first_change.creates_utterance);
    let mut final_edit = edit(&first.source, "下周五请交预算表。");
    final_edit.utterance_id = Some(first_change.utterance_id.clone());
    let final_result = speech
        .record_context_revision(&first.source, final_edit.clone(), "local-context-model")
        .unwrap();
    let change = final_result.change.unwrap();
    assert_eq!(change.utterance_id, first_change.utterance_id);
    assert!(!change.creates_utterance);
    assert!(change.text_changed);
    assert_eq!(final_result.document.utterances.len(), 1);
    assert_eq!(final_result.document.utterances[0].revisions.len(), 2);
    let mut time_edit = edit(&final_result.source, "下周五请交预算表。");
    time_edit.utterance_id = Some(change.utterance_id);
    time_edit.segment.core_start = 1700;
    let third = speech
        .record_context_revision(&final_result.source, time_edit, "local-context-model")
        .unwrap();
    let changed = third.change.unwrap();
    assert!(changed.time_changed);
    assert!(!changed.text_changed);
    assert!(!changed.creates_utterance);
    let view = sources.view(&source.source, &UseScope::LongTerm).unwrap();
    assert_eq!(view.units.len(), 1);
    assert_eq!(view.units[0].text, "下周五请交预算表。");
    // Replaying the original final job after later revisions emits no change.
    for _ in 0..10 {
        let replay = speech
            .record_context_revision(&first.source, final_edit.clone(), "local-context-model")
            .unwrap();
        assert!(replay.change.is_none());
    }
    assert_eq!(
        speech.read(&source).unwrap().utterances[0].revisions.len(),
        3
    );
    let mut stale = final_edit;
    stale.operation_id = JobId::new();
    assert!(matches!(
        speech.record_context_revision(&first.source, stale, "local-context-model"),
        Err(SpeechError::Conflict)
    ));
}

#[test]
fn human_correction_survives_old_model_and_restart_without_leaking_expired_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (db, sources, speech) = setup(temp.path(), allowed.clone());
    let bytes = b"protected-revision audio fixture";
    let source = sources.accept(record(bytes), bytes).unwrap();
    let first = speech
        .record_recognition(
            &source,
            edit(&source, "请王明核对预算。"),
            "local-sensevoice",
        )
        .unwrap();
    let id = first.document.utterances[0].utterance_id.clone();
    let text = "请王铭核对预算。";
    let witness = user_witness(&sources, text);
    let mut correction = edit(&first.source, text);
    correction.utterance_id = Some(id.clone());
    let user = speech
        .record_user_correction(&first.source, correction, witness.clone())
        .unwrap();
    let mut old = edit(&user.source, "请王明核对预算。");
    old.utterance_id = Some(id);
    old.segment.core_start = 1800;
    let old = speech
        .record_context_revision(&user.source, old, "local-old-interpretation")
        .unwrap();
    let head = old.document.utterances[0].revisions.last().unwrap();
    assert!(head.conflict && !head.applied && head.confirmed_by_user);
    assert_eq!(head.effective_text, text);
    assert_eq!(head.effective_stage, TranscriptStage::UserCorrected);
    assert!(!old.change.unwrap().time_changed);
    drop(speech);
    drop(sources);
    drop(db);
    let (_, sources, speech) = setup(temp.path(), allowed.clone());
    assert_eq!(
        speech.read(&source).unwrap().utterances[0].revisions.len(),
        3
    );
    allowed.store(false, Ordering::SeqCst);
    assert!(speech.read(&source).is_err());
    allowed.store(true, Ordering::SeqCst);
    sources
        .set_lifecycle(&witness.source, SourceLifecycle::Excluded)
        .unwrap();
    assert!(speech.read(&source).is_err());
    let current = sources.current(&source.source, &source.use_scope).unwrap();
    let reference = EvidenceRef {
        source: source.source.clone(),
        source_revision: current.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::TranscriptSegment {
                segment_zero_based: 0,
            },
            start_char: 0,
            end_char: 4,
        },
    };
    assert!(sources.resolve(&reference, &source.use_scope).is_err());
    assert_eq!(
        sources
            .raw_bytes(&source.source, &source.use_scope)
            .unwrap(),
        bytes
    );
    sources
        .set_lifecycle(&witness.source, SourceLifecycle::Active)
        .unwrap();
    let mut availability = sources
        .current(&source.source, &source.use_scope)
        .unwrap()
        .availability;
    availability.transcript = Availability::Unavailable {
        reason: UnavailableReason::Expired,
    };
    sources
        .set_availability(&source.source, availability)
        .unwrap();
    let view = sources.view(&source.source, &source.use_scope).unwrap();
    assert!(view.extensions.is_empty());
    assert!(view.units.is_empty());
    // Expiry cannot be bypassed by reading the producer sidecar.
    assert!(speech.read(&source).unwrap().utterances.is_empty());
}

struct FailedLocal {
    calls: Arc<AtomicUsize>,
}
struct SuccessfulLocal {
    calls: Arc<AtomicUsize>,
    wrong_revision: bool,
}
impl ModelProvider for SuccessfulLocal {
    fn capability(&self) -> Capability {
        Capability::Asr
    }
    fn model_identity(&self) -> &str {
        "contract-local-asr"
    }
    fn infer(&self, r: &InferenceRequest) -> Result<InferenceResult, InferenceError> {
        use base64::Engine;
        self.calls.fetch_add(1, Ordering::SeqCst);
        let InferenceInput::Audio {
            pcm_f32_base64,
            offset_ms,
            ..
        } = &r.input
        else {
            panic!("audio request")
        };
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(pcm_f32_base64)
            .unwrap();
        // 18000 context samples include only 14400 owned samples. Pads must not
        // enter the standalone ASR or a second downstream assignment.
        assert_eq!(bytes.len(), 14400 * 4);
        assert_eq!(*offset_ms, 100);
        let mut revision = r.input_revision.clone();
        if self.wrong_revision {
            revision.revision_id = RevisionId::new()
        }
        Ok(InferenceResult {
            request_id: r.request_id,
            model_identity: r.model_identity.clone(),
            input_revision: revision,
            epochs: r.epochs.clone(),
            use_scope: r.use_scope.clone(),
            output: InferenceOutput::Asr {
                segments: vec![TranscriptSegment {
                    start_ms: 100,
                    end_ms: 1000,
                    text: "请核对预算。".into(),
                    language: None,
                    confidence: None,
                }],
            },
            processing_ms: 1,
            warnings: vec!["contract_fixture".into()],
        })
    }
}
#[test]
fn actual_asr_port_contract_owns_core_only_replays_without_inference_and_rejects_wrong_identity() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, speech) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let bytes = b"core and context adapter fixture";
    let source = sources.accept(record(bytes), bytes).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let recognizer = SpeechRecognizer::new(
        Arc::new(SuccessfulLocal {
            calls: calls.clone(),
            wrong_revision: false,
        }),
        AsrCapabilities::sense_voice("contract-local-asr".into()),
    )
    .unwrap();
    let edit = edit(&source, "");
    let mut pcm = vec![0.0; 18000];
    let first = recognizer
        .transcribe_pcm(
            &speech,
            &source,
            edit.clone(),
            &pcm,
            &RecognitionOptions::default(),
        )
        .unwrap();
    for _ in 0..10 {
        assert!(
            recognizer
                .transcribe_pcm(
                    &speech,
                    &source,
                    edit.clone(),
                    &pcm,
                    &RecognitionOptions::default()
                )
                .unwrap()
                .change
                .is_none()
        )
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(first.document.utterances.len(), 1);
    pcm[1700] = 0.2;
    assert!(matches!(
        recognizer.transcribe_pcm(
            &speech,
            &source,
            edit.clone(),
            &pcm,
            &RecognitionOptions::default()
        ),
        Err(SpeechError::Conflict)
    ));
    let wrong = SpeechRecognizer::new(
        Arc::new(SuccessfulLocal {
            calls,
            wrong_revision: true,
        }),
        AsrCapabilities::sense_voice("contract-local-asr".into()),
    )
    .unwrap();
    let mut next = edit;
    next.operation_id = JobId::new();
    next.expected_source_revision = first.source.revision;
    assert!(matches!(
        wrong.transcribe_pcm(&speech, &source, next, &pcm, &RecognitionOptions::default()),
        Err(SpeechError::Conflict)
    ));
    assert_eq!(
        speech.read(&source).unwrap().utterances[0].revisions.len(),
        1
    );
}
struct ContextFixture {
    calls: Arc<AtomicUsize>,
}
impl ModelProvider for ContextFixture {
    fn capability(&self) -> Capability {
        Capability::StructuredGeneration
    }
    fn model_identity(&self) -> &str {
        "contract-local-context"
    }
    fn infer(&self, r: &InferenceRequest) -> Result<InferenceResult, InferenceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let InferenceInput::StructuredText { text, .. } = &r.input else {
            panic!("structured text")
        };
        assert!(text.contains("周五请交预算表"));
        Ok(InferenceResult {
            request_id: r.request_id,
            model_identity: r.model_identity.clone(),
            input_revision: r.input_revision.clone(),
            epochs: r.epochs.clone(),
            use_scope: r.use_scope.clone(),
            output: InferenceOutput::StructuredGeneration {
                data: serde_json::json!({"text":"下周五请交预算表。"}),
            },
            processing_ms: 1,
            warnings: vec![],
        })
    }
}
#[test]
fn neighboring_context_reviser_uses_one_stable_target_and_replay_has_no_new_model_call() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, speech) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let bytes = b"context revision port contract";
    let source = sources.accept(record(bytes), bytes).unwrap();
    let initial = speech
        .record_recognition(&source, edit(&source, "周五请交预算表。"), "local-asr")
        .unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let reviser = ContextReviser::new(Arc::new(ContextFixture {
        calls: calls.clone(),
    }))
    .unwrap();
    let operation_id = JobId::new();
    let make_request = || FinalizationRequest {
        operation_id,
        expected_source_revision: initial.source.revision.clone(),
        utterance_id: initial.document.utterances[0].utterance_id.clone(),
        neighboring_evidence: vec![],
    };
    let final_result = reviser.refine(&speech, &source, make_request()).unwrap();
    assert!(!final_result.change.unwrap().creates_utterance);
    for _ in 0..10 {
        assert!(
            reviser
                .refine(&speech, &source, make_request())
                .unwrap()
                .change
                .is_none()
        )
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        speech.read(&source).unwrap().utterances[0].revisions.len(),
        2
    );
}

#[test]
fn revoked_external_neighbor_cannot_leak_through_revised_transcript_or_sidecar_after_restart() {
    let temp = tempfile::tempdir().unwrap();
    let (db, sources, speech) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let source = sources
        .accept(record(b"audio origin"), b"audio origin")
        .unwrap();
    let first = speech
        .record_recognition(&source, edit(&source, "周五请交预算表。"), "local-asr")
        .unwrap();
    let neighbor = user_witness(&sources, "前面说的是下周五，不能据此声称已经交付。");
    let reviser = ContextReviser::new(Arc::new(ContextFixture {
        calls: Arc::new(AtomicUsize::new(0)),
    }))
    .unwrap();
    let result = reviser
        .refine(
            &speech,
            &first.source,
            FinalizationRequest {
                operation_id: JobId::new(),
                expected_source_revision: first.source.revision.clone(),
                utterance_id: first.document.utterances[0].utterance_id.clone(),
                neighboring_evidence: vec![neighbor.clone()],
            },
        )
        .unwrap();
    assert_eq!(
        result.document.utterances[0]
            .revisions
            .last()
            .unwrap()
            .context_evidence,
        vec![neighbor.clone()]
    );
    let view = sources.view(&source.source, &source.use_scope).unwrap();
    assert!(
        view.extensions
            .iter()
            .any(|e| e.dependencies.contains(&neighbor))
    );
    let quote = EvidenceRef {
        source: source.source.clone(),
        source_revision: result.source.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::TranscriptSegment {
                segment_zero_based: 0,
            },
            start_char: 0,
            end_char: 3,
        },
    };
    assert!(
        sources
            .resolve(&quote, &source.use_scope)
            .unwrap()
            .exact_text
            .is_some()
    );
    sources
        .set_lifecycle(&neighbor.source, SourceLifecycle::Excluded)
        .unwrap();
    assert!(sources.resolve(&quote, &source.use_scope).is_err());
    assert!(speech.read(&source).is_err());
    drop(speech);
    drop(sources);
    drop(db);
    let (_, sources, speech) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    assert!(sources.resolve(&quote, &source.use_scope).is_err());
    assert!(speech.read(&source).is_err());
}

#[test]
fn renewed_source_grant_does_not_revive_old_operation_stamp() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, _) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let generation = Arc::new(AtomicUsize::new(1));
    let expected = generation.load(Ordering::SeqCst);
    let live = generation.clone();
    let speech = TranscriptStore::new(
        sources.clone(),
        Arc::new(move |_, _| live.load(Ordering::SeqCst) == expected),
    );
    let bytes = b"lease-stamp contract fixture";
    let source = sources.accept(record(bytes), bytes).unwrap();
    // The source remains allowed, but the previous operation stamp is dead.
    generation.store(2, Ordering::SeqCst);
    generation.store(3, Ordering::SeqCst);
    assert!(sources.current(&source.source, &source.use_scope).is_ok());
    assert!(matches!(
        speech.record_recognition(&source, edit(&source, "已经过期的模型结果"), "local-model"),
        Err(SpeechError::Conflict)
    ));
    assert!(speech.read(&source).unwrap().utterances.is_empty());
}
impl ModelProvider for FailedLocal {
    fn capability(&self) -> Capability {
        Capability::Asr
    }
    fn model_identity(&self) -> &str {
        "local-failing-test-port"
    }
    fn infer(&self, _: &InferenceRequest) -> Result<InferenceResult, InferenceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err(InferenceError::Worker("local-crash".into()))
    }
}
#[test]
fn unsupported_alignment_and_hotwords_do_not_call_backend_and_failure_stays_pending() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, speech) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let bytes = b"pending source";
    let source = sources.accept(record(bytes), bytes).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let recognizer = SpeechRecognizer::new(
        Arc::new(FailedLocal {
            calls: calls.clone(),
        }),
        AsrCapabilities::sense_voice("local-failing-test-port".into()),
    )
    .unwrap();
    let pcm = vec![0.0; 18000];
    for options in [
        RecognitionOptions {
            hotwords: vec!["织记".into()],
            require_word_alignment: false,
        },
        RecognitionOptions {
            hotwords: vec![],
            require_word_alignment: true,
        },
    ] {
        assert!(matches!(
            recognizer.transcribe_pcm(&speech, &source, edit(&source, "ignored"), &pcm, &options),
            Err(SpeechError::Unsupported)
        ))
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(matches!(
        recognizer.transcribe_pcm(
            &speech,
            &source,
            edit(&source, "ignored"),
            &pcm,
            &RecognitionOptions::default()
        ),
        Err(SpeechError::Pending)
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        sources
            .current(&source.source, &source.use_scope)
            .unwrap()
            .processing,
        ProcessingState::Received
    );
    assert!(speech.read(&source).unwrap().utterances.is_empty());
    assert_eq!(
        sources
            .raw_bytes(&source.source, &source.use_scope)
            .unwrap(),
        bytes
    );
}

#[test]
fn run_only_transcript_and_history_never_persist_and_different_input_cannot_reuse_operation() {
    let temp = tempfile::tempdir().unwrap();
    let (db, sources, speech) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let bytes = b"ephemeral speech";
    let mut input = record(bytes);
    let run_id = RunId::new();
    input.use_scope = UseScope::RunOnly { run_id };
    input.purpose = ImportPurpose::ThisRun;
    let source = sources.accept(input, bytes).unwrap();
    let input = edit(&source, "仅本次核对。");
    let first = speech
        .record_recognition(&source, input.clone(), "local-asr")
        .unwrap();
    for _ in 0..10 {
        assert!(
            speech
                .record_recognition(&source, input.clone(), "local-asr")
                .unwrap()
                .change
                .is_none()
        );
    }
    let mut changed = input;
    changed.text = "另一段话".into();
    assert!(matches!(
        speech.record_recognition(&source, changed, "local-asr"),
        Err(SpeechError::Conflict)
    ));
    assert_eq!(db.memory_seq().unwrap(), 0);
    assert_eq!(first.document.utterances.len(), 1);
    assert_eq!(sources.end_run(run_id).unwrap(), 1);
    assert!(speech.read(&source).is_err());
}

#[test]
#[ignore = "requires the pinned local model and public PCM fixture; explicit real-adapter run"]
fn actual_local_asr_bytes_revisions_and_low_memory_failure() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(
        std::env::var_os("MEMOWEAVE_BASE_PYTHON").expect("base Python path"),
    );
    let bytes = std::fs::read(root.join(".local/spc-real.pcm")).unwrap();
    assert_eq!(bytes.len() % 4, 0);
    let pcm: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|x| f32::from_le_bytes(*x))
        .collect();
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, speech) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let mut public_input = record(&bytes);
    public_input.provenance=Some(SourceProvenance{public_source_url:Some("https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17/blob/2365baeacb507f821a0c8120fcee3d484dba7a07/test_wavs/zh.wav".into()),license:Some("LicenseRef-FunASR-1.1; publisher demonstration audio".into()),original_time:OccurrenceTime::Unknown{reason:UnknownTimeReason::NotProvided},simulation_override:Some(public_input.time.occurred.clone())});
    let source = sources.accept(public_input, &bytes).unwrap();
    let mut e = edit(&source, "");
    e.segment = AudioSegment {
        core_start: 0,
        core_end: pcm.len() as u64,
        input_start: 0,
        input_end: pcm.len() as u64,
        forced_split: false,
        quality: SegmentQuality::Normal,
    };
    e.audio_layout.samples_per_channel = pcm.len() as u64;
    let provider =
        Arc::new(LocalProvider::open(config_for_install(&root, python.clone(), "asr")).unwrap());
    let capabilities = AsrCapabilities::sense_voice(provider.model_identity().into());
    let recognizer = SpeechRecognizer::new(provider.clone(), capabilities).unwrap();
    let result = recognizer
        .transcribe_pcm(
            &speech,
            &source,
            e.clone(),
            &pcm,
            &RecognitionOptions::default(),
        )
        .unwrap();
    for _ in 0..10 {
        assert!(
            recognizer
                .transcribe_pcm(
                    &speech,
                    &source,
                    e.clone(),
                    &pcm,
                    &RecognitionOptions::default()
                )
                .unwrap()
                .change
                .is_none()
        )
    }
    assert!(
        !result.document.utterances[0].revisions[0]
            .effective_text
            .is_empty()
    );
    assert_eq!(
        result.document.utterances[0].audio_range,
        EvidenceLocator::Audio {
            start_sample: 0,
            end_sample: pcm.len() as u64,
            sample_rate: 16000,
            channel: 0
        }
    );
    provider.unload();
    let generation = Arc::new(
        LocalProvider::open(config_for_install(&root, python.clone(), "understanding")).unwrap(),
    );
    let reviser = ContextReviser::new(generation.clone()).unwrap();
    let finalized = reviser
        .refine(
            &speech,
            &result.source,
            FinalizationRequest {
                operation_id: JobId::new(),
                expected_source_revision: result.source.revision.clone(),
                utterance_id: result.document.utterances[0].utterance_id.clone(),
                neighboring_evidence: vec![],
            },
        )
        .unwrap();
    assert_eq!(finalized.document.utterances.len(), 1);
    assert_eq!(
        finalized.document.utterances[0]
            .revisions
            .last()
            .unwrap()
            .effective_stage,
        TranscriptStage::Final
    );
    generation.unload();
    let mut config = config_for_install(&root, python, "asr");
    config.memory_mb = 64;
    config.timeout = std::time::Duration::from_secs(20);
    let failing = Arc::new(LocalProvider::open(config).unwrap());
    let caps = AsrCapabilities::sense_voice(failing.model_identity().into());
    let failed = SpeechRecognizer::new(failing, caps).unwrap();
    let mut other = record(&bytes);
    other.provenance = source.provenance.clone();
    other.source.stream_id = StreamId::new();
    let pending = sources.accept(other, &bytes).unwrap();
    e.expected_source_revision = pending.revision.clone();
    e.operation_id = JobId::new();
    assert!(matches!(
        failed.transcribe_pcm(&speech, &pending, e, &pcm, &RecognitionOptions::default()),
        Err(SpeechError::Pending)
    ));
    assert_eq!(
        sources
            .current(&pending.source, &pending.use_scope)
            .unwrap()
            .processing,
        ProcessingState::Received
    );
    println!(
        "real_local_asr=passed actual_appcontainer_64MiB_failure=pending no_cloud_fallback_registered"
    );
}

use memoweave_domain::*;
use memoweave_model_gateway::*;
use memoweave_policy::UseScope;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}
fn python() -> PathBuf {
    let config = std::fs::read_to_string(root().join(".venv/pyvenv.cfg")).unwrap();
    PathBuf::from(
        config
            .lines()
            .find_map(|line| line.strip_prefix("home = "))
            .unwrap(),
    )
    .join("python.exe")
}
fn request(provider: &dyn ModelProvider, text: &str) -> InferenceRequest {
    InferenceRequest {
        schema_version: 1,
        request_id: JobId::new(),
        capability: provider.capability(),
        model_identity: provider.model_identity().into(),
        input_revision: RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        },
        source: SourceRef {
            device_id: DeviceId::new(),
            stream_id: StreamId::new(),
            sequence: 1,
        },
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        use_scope: UseScope::LongTerm,
        input: InferenceInput::TextBatch {
            texts: vec![text.into()],
            is_query: false,
        },
    }
}
fn fixture(temp: &Path, timeout: Duration) -> LocalProvider {
    let bytes = b"public fault fixture";
    std::fs::write(temp.join("model.bin"), bytes).unwrap();
    std::fs::write(temp.join("LICENSE"), b"authored evaluation fixture").unwrap();
    let file = |name: &str| {
        let bytes = std::fs::read(temp.join(name)).unwrap();
        ModelFile {
            path: name.into(),
            sha256: format!("{:x}", Sha256::digest(&bytes)),
            bytes: bytes.len() as u64,
        }
    };
    let manifest = ModelManifest {
        schema_version: 1,
        name: "fault-fixture".into(),
        capability: Capability::Embedding,
        source_url: "local-authored-fixture".into(),
        revision: "v1".into(),
        files: vec![file("model.bin")],
        license: ModelLicense {
            identifier: "CC0-1.0".into(),
            source_url: "local-authored-fixture".into(),
            attribution: "MemoWeave evaluation".into(),
            notice_files: vec![file("LICENSE")],
        },
        runtime: "protocol-fixture".into(),
        conversion_revision: "none".into(),
        preprocessing_revision: "fixture-v1".into(),
        tokenizer_revision: Some("fixture-v1".into()),
        sample_rate: None,
        output_dimension: Some(512),
        max_input_tokens: Some(512),
        local_only: true,
    };
    std::fs::write(
        temp.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let mut config = config_for_install(&root(), python(), "embedding");
    config.model_root = temp.to_path_buf();
    config.broker = root().join("evals/faults/fake_model_broker.py");
    config.timeout = timeout;
    LocalProvider::open(config).unwrap()
}

#[test]
fn only_valid_results_with_original_revision_epoch_and_dimension_are_accepted() {
    let temp = tempfile::tempdir().unwrap();
    let provider = fixture(temp.path(), Duration::from_secs(5));
    for mode in [
        "malformed",
        "schema",
        "old_epoch",
        "old_revision",
        "dimension",
    ] {
        assert!(provider.infer(&request(&provider, mode)).is_err(), "{mode}");
    }
    let result = provider.infer(&request(&provider, "valid")).unwrap();
    assert!(matches!(
        result.output,
        InferenceOutput::Embedding { dimension: 512, .. }
    ));
}

#[test]
fn crash_timeout_cancel_and_revocation_reset_transport_before_reuse() {
    let temp = tempfile::tempdir().unwrap();
    let provider = fixture(temp.path(), Duration::from_millis(400));
    assert!(provider.infer(&request(&provider, "crash")).is_err());
    let start = Instant::now();
    assert!(provider.infer(&request(&provider, "hang")).is_err());
    assert!(start.elapsed() < Duration::from_secs(2));
    let result = provider.infer(&request(&provider, "valid")).unwrap();
    assert!(result.processing_ms > 0);
    let cancel = Arc::new(AtomicBool::new(false));
    let copy = cancel.clone();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        copy.store(true, Ordering::Release);
    });
    let start = Instant::now();
    assert!(matches!(
        provider.infer_checked(&request(&provider, "hang"), &cancel, || true),
        Err(InferenceError::Cancelled)
    ));
    thread.join().unwrap();
    assert!(start.elapsed() < Duration::from_millis(500));
    assert!(
        provider
            .infer_checked(
                &request(&provider, "valid"),
                &AtomicBool::new(false),
                || false
            )
            .is_err()
    );
    assert!(provider.infer(&request(&provider, "valid")).is_ok());
}

#[test]
fn business_trait_adapter_uses_new_job_stamp_for_old_source_and_cannot_revive_cancelled_job() {
    let temp = tempfile::tempdir().unwrap();
    let local = Arc::new(fixture(temp.path(), Duration::from_secs(5)));
    let mut r = request(local.as_ref(), "valid");
    let captured = r.epochs.clone();
    let permit = ModelJobPermit {
        job: r.request_id,
        epochs: Epochs {
            policy: 2,
            deletion: 1,
        },
        use_scope: r.use_scope.clone(),
        inputs: vec![BoundModelInput {
            source: r.source.clone(),
            revision: r.input_revision.clone(),
        }],
    };
    let live = Arc::new(AtomicBool::new(true));
    let live_copy = live.clone();
    let bound = JobBoundLocalProvider::new(
        local.clone(),
        permit,
        Arc::new(AtomicBool::new(false)),
        Arc::new(move |_| live_copy.load(Ordering::Acquire)),
    )
    .unwrap();
    let business: &dyn ModelProvider = &bound;
    r.epochs = business.request_epochs(r.request_id, &captured);
    assert_eq!(r.epochs.policy, 2);
    assert_eq!(captured.policy, 1);
    assert_eq!(business.infer(&r).unwrap().epochs.policy, 2);
    let mut foreign = r.clone();
    foreign.source.stream_id = StreamId::new();
    assert!(business.infer(&foreign).is_err());
    let mut stale = r.clone();
    stale.epochs = captured;
    assert!(business.infer(&stale).is_err());
    r.input = InferenceInput::TextBatch {
        texts: vec!["hang".into()],
        is_query: false,
    };
    let copy = live.clone();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        copy.store(false, Ordering::Release);
    });
    let start = Instant::now();
    assert!(matches!(business.infer(&r), Err(InferenceError::Cancelled)));
    thread.join().unwrap();
    assert!(start.elapsed() < Duration::from_millis(500));
    live.store(true, Ordering::Release);
    r.input = InferenceInput::TextBatch {
        texts: vec!["valid".into()],
        is_query: false,
    };
    assert!(
        matches!(business.infer(&r), Err(InferenceError::Cancelled)),
        "regrant must not revive a terminal job"
    );
    assert!(
        local.infer(&request(local.as_ref(), "valid")).is_ok(),
        "worker transport can restart for a different live job"
    );
}

#[test]
#[ignore = "requires the deployed local embedding model and Windows AppContainer"]
fn real_embedding_can_be_cancelled_during_a_batch_then_restart() {
    let provider =
        Arc::new(LocalProvider::open(config_for_install(&root(), python(), "embedding")).unwrap());
    // The same consumer can switch from a recorded transport to the real
    // local operator without importing/changing business implementations.
    let consume = |adapter: &dyn ModelProvider| {
        let result = adapter
            .infer(&request(adapter, "预算核对工作依据"))
            .unwrap();
        let InferenceOutput::Embedding {
            vectors, dimension, ..
        } = result.output
        else {
            panic!("embedding contract");
        };
        assert_eq!(dimension, 512);
        assert_eq!(vectors[0].len(), 512);
    };
    let temp = tempfile::tempdir().unwrap();
    let recorded = fixture(temp.path(), Duration::from_secs(5));
    consume(&recorded);
    consume(provider.as_ref());
    recorded.unload();
    let mut batch = request(provider.as_ref(), "placeholder");
    batch.input = InferenceInput::TextBatch {
        texts: vec![
            "这是一段用于测试本地模型取消的虚构工作文本。".repeat(200);
            64
        ],
        is_query: false,
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let copy = cancel.clone();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(40));
        copy.store(true, Ordering::Release);
    });
    let start = Instant::now();
    let permit = ModelJobPermit {
        job: batch.request_id,
        epochs: batch.epochs.clone(),
        use_scope: batch.use_scope.clone(),
        inputs: vec![BoundModelInput {
            source: batch.source.clone(),
            revision: batch.input_revision.clone(),
        }],
    };
    let bound =
        JobBoundLocalProvider::new(provider.clone(), permit, cancel.clone(), Arc::new(|_| true))
            .unwrap();
    let result = (&bound as &dyn ModelProvider).infer(&batch);
    let milliseconds = start.elapsed().as_secs_f64() * 1000.0;
    thread.join().unwrap();
    assert!(
        matches!(result, Err(InferenceError::Cancelled)),
        "{result:?}"
    );
    assert!(milliseconds < 500.0);
    println!("actual_embedding_cancel_ms={milliseconds}");
    provider
        .infer(&request(provider.as_ref(), "重启后重新检索"))
        .unwrap();
    provider.unload();
}

#[test]
#[ignore = "requires the deployed local Qwen GGUF and Windows AppContainer"]
fn real_native_generation_uses_memory_pipes_and_returns_validated_json() {
    let provider =
        LocalProvider::open(config_for_install(&root(), python(), "understanding")).unwrap();
    let mut input = request(&provider, "unused");
    input.input=InferenceInput::StructuredText {text:"虚构材料：2026年11月13日，灯塔项目预算核对尚未开始。请抽取project和completed，不能推断已经完成。".into(),output_schema:serde_json::json!({"type":"object","properties":{"project":{"type":"string"},"completed":{"type":"boolean"}},"required":["project","completed"],"additionalProperties":false})};
    let result = provider.infer(&input).unwrap();
    if let InferenceOutput::StructuredGeneration { data } = result.output {
        assert_eq!(data["completed"], false);
        // Both are supported surface forms in the authored source. Entity
        // canonicalization belongs to UND/MEM, not the transport adapter.
        assert!(data["project"] == "灯塔" || data["project"] == "灯塔项目");
    } else {
        panic!("structured output required");
    }
    provider.unload();
}

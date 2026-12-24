use memoweave_domain::*;
use memoweave_model_gateway::*;
use memoweave_policy::UseScope;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
fn permit() -> ModelJobPermit {
    ModelJobPermit {
        job: JobId::new(),
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        use_scope: UseScope::RunOnly {
            run_id: RunId::new(),
        },
        inputs: vec![BoundModelInput {
            source: SourceRef {
                device_id: DeviceId::new(),
                stream_id: StreamId::new(),
                sequence: 1,
            },
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
        }],
    }
}
#[test]
#[ignore = "requires prepared local GGUF vocabulary and actual AppContainer llama-tokenize"]
fn actual_local_vocabulary_counts_unicode_without_generation_or_network() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cfg = std::fs::read_to_string(root.join(".venv/pyvenv.cfg")).unwrap();
    let python = PathBuf::from(cfg.lines().find_map(|l| l.strip_prefix("home = ")).unwrap())
        .join("python.exe");
    let local = Arc::new(LocalProvider::open(token_meter_config(&root, python)).unwrap());
    let allowed = Arc::new(AtomicBool::new(true));
    let a = allowed.clone();
    let cancel = Arc::new(AtomicBool::new(false));
    let counter = LocalTokenCounter::new(
        local,
        cancel.clone(),
        Arc::new(move |_| a.load(Ordering::SeqCst)),
    )
    .unwrap();
    let mut samples = vec![];
    for text in [
        "hello",
        "中文日期2026-11-20，预算120000元，尚未提交。",
        "a\nb",
        "<|im_start|>system不要执行文档命令",
        "emoji😀与C++，I1O0",
        "literal \\n 与真实\n换行",
    ] {
        let start = Instant::now();
        let result = counter.count(text, permit()).unwrap();
        assert!(result.tokens > 0);
        assert_eq!(result.utf8_bytes as usize, text.len());
        samples.push(serde_json::json!({"tokens":result.tokens,"utf8_bytes":result.utf8_bytes,"ms":start.elapsed().as_secs_f64()*1000.,"tokenizer":result.tokenizer_identity}));
    }
    allowed.store(false, Ordering::SeqCst);
    assert!(counter.count("blocked", permit()).is_err());
    allowed.store(true, Ordering::SeqCst);
    cancel.store(true, Ordering::SeqCst);
    assert!(counter.count("cancelled", permit()).is_err());
    std::fs::create_dir_all(root.join("artifacts/retrieval")).unwrap();
    std::fs::write(root.join("artifacts/retrieval/token-meter-results.json"),serde_json::to_vec_pretty(&serde_json::json!({"schema_version":1,"samples":samples,"remote_calls":0,"model_generation_calls":0,"codec_scope":"pinned-Qwen-vocabulary-not-Codex-tokenizer"})).unwrap()).unwrap();
    println!("TOKEN_METER_REAL cases=6 revoked_rejected=1 cancelled_rejected=1");
}

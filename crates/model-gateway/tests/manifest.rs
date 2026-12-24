use memoweave_model_gateway::*;
fn manifest() -> ModelManifest {
    let file = ModelFile {
        path: "model.onnx".into(),
        sha256: "a".repeat(64),
        bytes: 100,
    };
    ModelManifest {
        schema_version: 1,
        name: "test".into(),
        capability: Capability::Embedding,
        source_url: "https://huggingface.co/BAAI/bge-small-zh-v1.5".into(),
        revision: "pinned-revision".into(),
        files: vec![file.clone()],
        license: ModelLicense {
            identifier: "MIT".into(),
            source_url: "https://opensource.org/license/mit".into(),
            attribution: "fixture".into(),
            notice_files: vec![file],
        },
        runtime: "onnxruntime_cpu".into(),
        conversion_revision: "source-export-1".into(),
        preprocessing_revision: "bge-cls-l2-v1".into(),
        tokenizer_revision: Some("tokenizer-1".into()),
        sample_rate: None,
        output_dimension: Some(512),
        max_input_tokens: Some(512),
        local_only: true,
    }
}
#[test]
fn manifest_missing_hash_license_or_dimensions_is_not_ready() {
    let m = manifest();
    m.validate().unwrap();
    let mut bad = m.clone();
    bad.files[0].sha256.clear();
    assert!(bad.validate().is_err());
    let mut bad = m.clone();
    bad.license.identifier.clear();
    assert!(bad.validate().is_err());
    let mut bad = m.clone();
    bad.output_dimension = None;
    assert!(bad.validate().is_err());
    let mut bad = m.clone();
    bad.files[0].path = "../outside/model.onnx".into();
    assert!(bad.validate().is_err());
    assert!(
        m.verify_files(std::path::Path::new("nonexistent-model-root"))
            .is_err()
    );
}
#[test]
fn weight_and_conversion_change_the_vector_space_identity() {
    let m = manifest();
    let mut weights = m.clone();
    weights.files[0].sha256 = "b".repeat(64);
    assert_ne!(m.identity().unwrap(), weights.identity().unwrap());
    let mut conversion = m.clone();
    conversion.conversion_revision = "export-2".into();
    assert_ne!(m.identity().unwrap(), conversion.identity().unwrap());
    let mut tokenizer = m.clone();
    tokenizer.tokenizer_revision = Some("tokenizer-2".into());
    assert_ne!(m.identity().unwrap(), tokenizer.identity().unwrap());
}

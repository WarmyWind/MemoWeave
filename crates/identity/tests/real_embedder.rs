//! Probe fixture quality values are controlled admission inputs, not measured
//! SNR/overlap accuracy. Acoustic identity calibration belongs to IDN-003.
use memoweave_domain::*;
use memoweave_identity::*;
use memoweave_ingestion::*;
use memoweave_model_gateway::*;
use std::sync::Arc;

#[test]
#[ignore = "requires actual pinned CAM++ AppContainer and explicit public probe fixture"]
fn actual_camplus_feature_port_and_conservative_unknown_quality() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let source: SourceRecord = serde_json::from_slice(
        &std::fs::read(root.join("artifacts/identity/probe-source.json")).unwrap(),
    )
    .unwrap();
    source.validate().unwrap();
    let bytes = std::fs::read(root.join(".local/identity-probe.pcm")).unwrap();
    let pcm: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|x| f32::from_le_bytes(*x))
        .collect();
    let provider = Arc::new(
        LocalProvider::open(config_for_install(
            &root,
            std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap()),
            "speaker",
        ))
        .unwrap(),
    );
    let embedder = SpeakerEmbedder::new(provider.clone(), 192).unwrap();
    let mut segment = SpeakerSegment {
        cluster: SpeakerClusterId {
            recording_id: RunId::new(),
            cluster_id: EntityId::new(),
        },
        evidence: EvidenceRef {
            source: source.source.clone(),
            source_revision: source.revision.clone(),
            locator: EvidenceLocator::Audio {
                start_sample: 0,
                end_sample: pcm.len() as u64,
                sample_rate: 16000,
                channel: 0,
            },
        },
        recording_device: source.source.device_id,
        quality: VoiceQuality {
            voiced_ms: 3000,
            snr_db: None,
            overlap: None,
            clipped_fraction: 0.,
        },
    };
    let gate: IdentityJobGate = Arc::new(|_, _, _| true); // explicit probe only, not OPS wiring
    assert!(matches!(
        embedder
            .extract(&source, &segment, &pcm, JobId::new(), &gate)
            .unwrap(),
        EmbeddingOutcome::Rejected(VoiceRejection::QualityUnknown)
    ));
    // Controlled fixture admission opens the embedding port. It does not claim
    // an automatic acoustic quality estimator has been implemented or validated.
    segment.quality.snr_db = Some(20.);
    segment.quality.overlap = Some(false);
    let mut times = vec![];
    let mut previous = None;
    for _ in 0..3 {
        let start = std::time::Instant::now();
        let EmbeddingOutcome::Ready(feature) = embedder
            .extract(&source, &segment, &pcm, JobId::new(), &gate)
            .unwrap()
        else {
            panic!("probe unexpectedly refused")
        };
        times.push(start.elapsed().as_secs_f64());
        assert_eq!(feature.values.len(), 192);
        feature.validate().unwrap();
        if let Some(old) = previous.as_ref() {
            assert!(cosine(&feature, old).unwrap() > 0.99999)
        }
        previous = Some(feature);
    }
    let mut changed = previous.as_ref().unwrap().clone();
    changed
        .space
        .model_identity
        .push_str("-changed-preprocessing");
    assert!(matches!(
        cosine(previous.as_ref().unwrap(), &changed),
        Err(IdentityError::IncompatibleSpace)
    ));
    let report = serde_json::json!({"provider":"actual local CAM++ via AppContainer byte IPC","space":embedder.space(),"audio_samples":pcm.len(),"audio_seconds":pcm.len() as f64/16000.,"feature_dimension":192,"normalized":true,"identical_input_cosine_gt":0.99999,"seconds":times,"quality_unknown_refused":true,"cross_space_refused":true,"fixture_quality_admission":"SNR=20 and overlap=false supplied as controlled probe inputs; not measured acoustic quality truth.","limits":"No human identity, open-set threshold or enrollment accuracy claim. Public demo source recording time unknown; probe occurrence explicitly simulated."});
    std::fs::write(
        root.join("artifacts/identity/embedder-probe.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    provider.unload();
}

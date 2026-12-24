//! Public research matching runner; caller-authored profiles/policy are not enrolled by this tool.
use memoweave_domain::*;
use memoweave_identity::*;
use memoweave_model_gateway::ModelManifest;
use serde_json::{Value, json};
fn main() {
    run().unwrap()
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.len() != 4 {
        return Err("corpus embeddings policy output".into());
    }
    let corpus: Value = serde_json::from_slice(&std::fs::read(&args[0])?)?;
    let embeddings: Value = serde_json::from_slice(&std::fs::read(&args[1])?)?;
    let manifest: ModelManifest = serde_json::from_value(embeddings["manifest"].clone())?;
    let space = FeatureSpace {
        model_identity: manifest.identity()?,
        dimension: 192,
        sample_rate: 16000,
        normalization: "unit_l2".into(),
    };
    let mut policy: MatchingPolicy = serde_json::from_slice(&std::fs::read(&args[2])?)?;
    policy.space = space.clone();
    let vectors = embeddings["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["id"].as_str().unwrap().to_owned(),
                serde_json::from_value::<Vec<f32>>(r["vector"].clone()).unwrap(),
            )
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    let known = corpus["known_people"].as_array().unwrap();
    let mut people = std::collections::BTreeMap::new();
    let mut profiles = Vec::new();
    for person in known {
        let name = person.as_str().unwrap();
        let person = PersonRef {
            entity_id: EntityId::new(),
        };
        people.insert(name.to_owned(), person);
        let id = EntityId::new();
        let rows = corpus["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["split"] == "enroll" && r["person"] == name)
            .collect::<Vec<_>>();
        // Explicit research centroids from publisher-labelled enrollment excerpts. This does not bypass EnrollmentStore in production.
        let features = rows
            .iter()
            .map(|r| VoiceFeature {
                space: space.clone(),
                values: vectors[r["id"].as_str().unwrap()].clone(),
            })
            .collect::<Vec<_>>();
        profiles.push(VoiceProfileVersion {
            profile_id: id,
            person,
            revision: RevisionRef {
                entity_id: id,
                revision_id: RevisionId::new(),
                number: 1,
            },
            space: space.clone(),
            enrollment_sample_ids: features.iter().map(|_| EntityId::new()).collect(),
            features,
            enabled: true,
        });
    }
    let mut output = Vec::new();
    for row in corpus["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["split"] != "enroll")
    {
        let feature = VoiceFeature {
            space: space.clone(),
            values: vectors[row["id"].as_str().unwrap()].clone(),
        };
        let quality: VoiceQuality = serde_json::from_value(row["quality"].clone())?;
        let cluster = SpeakerClusterId {
            recording_id: RunId::new(),
            cluster_id: EntityId::new(),
        };
        let actual = match_open_set(
            cluster,
            &quality,
            &feature,
            &profiles,
            row["domain"].as_str().unwrap(),
            &policy,
        )?;
        // Acoustic-only diagnostic separates scorer performance from known VAD/noise admission limits.
        let diagnostic = match_open_set(
            cluster,
            &VoiceQuality {
                voiced_ms: 4000,
                snr_db: Some(20.),
                overlap: Some(false),
                clipped_fraction: 0.,
            },
            &feature,
            &profiles,
            row["domain"].as_str().unwrap(),
            &policy,
        )?;
        let selected = |decision: &AcousticDecision| {
            decision.identity.person.and_then(|p| {
                people
                    .iter()
                    .find(|(_, v)| **v == p)
                    .map(|(name, _)| name.clone())
            })
        };
        let scores=diagnostic.identity.candidates.iter().map(|c|json!({"person":people.iter().find(|(_,p)|**p==c.person).unwrap().0,"cosine":c.cosine})).collect::<Vec<_>>();
        output.push(json!({"id":row["id"],"split":row["split"],"known":row["known"],"truth":row["person"],"quality":quality,"production_quality_status":actual.identity.status,"production_quality_person":selected(&actual),"quality_rejection":actual.identity.rejection,"acoustic_only_status":diagnostic.identity.status,"acoustic_only_person":selected(&diagnostic),"acoustic_only_scores":scores}));
    }
    std::fs::write(
        &args[3],
        serde_json::to_vec_pretty(
            &json!({"policy":policy,"rows":output,"scope":"Actual Rust open-set scorer using real local CAM++ features. Research centroid construction uses publisher speaker labels, not an EnrollmentStore/consent/runtime proof. Acoustic-only diagnostics explicitly override quality for scorer isolation; they are never production quality passes."}),
        )?,
    )?;
    println!(
        "IDN_RESEARCH actual_cam_features=true actual_rust_matcher=true cases={} production_quality_bypass=false separate_acoustic_diagnostic=true",
        output.len()
    );
    Ok(())
}

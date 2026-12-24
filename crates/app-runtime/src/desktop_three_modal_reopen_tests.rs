//! Independently reopen the real text/audio/image GUI profile, without a parser.
use super::*;
use serde_json::json;
use sha2::{Digest, Sha256};

#[test]
#[ignore = "Run the genuine three-modal native GUI actor first; public Root/SourceStore cold-reopen verification, no model inference"]
fn actual_three_modal_reopen_preserves_originals_and_respects_memory_revocation() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let evidence = workspace.join("artifacts/uiw/three-modal");
    let actor: serde_json::Value =
        serde_json::from_slice(&std::fs::read(evidence.join("native.json")).unwrap()).unwrap();
    assert_eq!(actor["checks"].as_array().unwrap().len(), 7);
    assert!(actor["errors"].as_array().unwrap().is_empty());
    let folder = workspace
        .join(actor["folder"].as_str().unwrap())
        .canonicalize()
        .unwrap();
    assert_eq!(
        folder.parent().unwrap(),
        workspace.join(".local").canonicalize().unwrap()
    );
    let root = DesktopRoot::open(&folder.join("profile"), None).unwrap();
    assert!(root.drops.snapshot().unwrap().selections.is_empty());
    let batches = actor["metrics"]["R2_batches"].as_array().unwrap();
    assert_eq!(batches.len(), 3);
    // The GUI ended with memory disabled. Retained originals are not readable
    // merely because the profile was reopened or the caller knows a SourceRef.
    for batch in batches {
        let source: SourceRef =
            serde_json::from_value(batch["items"][0]["source"].clone()).unwrap();
        assert!(
            root.modules
                .sources
                .display_raw_bytes(&source, &UseScope::LongTerm)
                .is_err()
        );
    }
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action: DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: root.profile.policy().cache_stamp().unwrap().epochs.policy,
        },
    })
    .unwrap();
    let mut verified = vec![];
    for input in actor["metrics"]["input_manifest"].as_array().unwrap() {
        let expected = input["sha256"].as_str().unwrap();
        let mut matches = vec![];
        for batch in batches {
            let id = serde_json::from_value(batch["id"].clone()).unwrap();
            let journal = root.imports.batch(id).unwrap();
            assert_eq!(journal.items.len(), 1);
            let source = &journal.items[0].source;
            let record = root
                .modules
                .sources
                .current(source, &UseScope::LongTerm)
                .unwrap();
            let bytes = root
                .modules
                .sources
                .display_raw_bytes(source, &UseScope::LongTerm)
                .unwrap();
            if format!("{:x}", Sha256::digest(&bytes)) == expected {
                matches.push(json!({"source":source,"revision":record.revision,"batch":id}));
            }
        }
        assert_eq!(
            matches.len(),
            1,
            "retained exact original did not match {input:?}"
        );
        verified.push(json!({"name":input["name"],"modality":input["modality"],"sha256":expected,"matches":matches}));
    }
    // Restore the same user-visible policy state after the explicit read check.
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action: DesktopAction::SetMemorySettings {
            enabled: false,
            expected_policy: root.profile.policy().cache_stamp().unwrap().epochs.policy,
        },
    })
    .unwrap();
    for batch in batches {
        let source: SourceRef =
            serde_json::from_value(batch["items"][0]["source"].clone()).unwrap();
        assert!(
            root.modules
                .sources
                .display_raw_bytes(&source, &UseScope::LongTerm)
                .is_err()
        );
    }
    let exports = folder.join("profile/exports");
    assert!(!exports.exists() || std::fs::read_dir(exports).unwrap().next().is_none());
    std::fs::write(
        evidence.join("actual-root-reopen.json"),
        serde_json::to_vec_pretty(&json!({
            "actual_default_Root_reopen":true,"public_SourceStore_and_policy_actions_only":true,
            "parser_and_model_calls":0,"verified_originals":verified,
            "denied_before_explicit_memory_enable_and_after_disable":true,
            "pending_OS_deliveries_restored":0,"exports_created":0,"MVP_complete":false
        }))
        .unwrap(),
    )
    .unwrap();
}

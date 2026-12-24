//! Reopen actual native OLE output through public Root/ING ports.
use super::*;
use serde_json::json;
use sha2::{Digest, Sha256};

#[test]
#[ignore = "Actual OLE WebView actor must finish first; reopen its real profile and independently verify retained original bytes"]
fn native_drop_actual_profile_reopen_keeps_exact_long_term_originals() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let evidence = workspace.join("artifacts/uiw/native-drop");
    let actor: serde_json::Value =
        serde_json::from_slice(&std::fs::read(evidence.join("native.json")).unwrap()).unwrap();
    assert_eq!(actor["checks"].as_array().unwrap().len(), 6);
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
    let mut verified = vec![];
    for document in actor["metrics"]["derived_documents"].as_array().unwrap() {
        let expected = document["sha256"].as_str().unwrap();
        let batch = actor["metrics"]["R2_batches"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| {
                b["items"][0]["name"] == document["name"]
                    || b["items"][0]["metadata"]["name"] == document["name"]
            });
        // Match by actual public source bytes, independent of UI label layout.
        let mut found = None;
        for b in actor["metrics"]["R2_batches"].as_array().unwrap() {
            let source: SourceRef =
                serde_json::from_value(b["items"][0]["source"].clone()).unwrap();
            let record = root
                .modules
                .sources
                .current(&source, &UseScope::LongTerm)
                .unwrap();
            let bytes = root
                .modules
                .sources
                .display_raw_bytes(&source, &UseScope::LongTerm)
                .unwrap();
            if format!("{:x}", Sha256::digest(&bytes)) == expected {
                found = Some((source, record.revision));
                break;
            }
        }
        assert!(
            found.is_some(),
            "retained source bytes did not match {document:?}; metadata candidate {batch:?}"
        );
        verified
            .push(json!({"name":document["name"],"sha256":expected,"source_and_revision":found}));
    }
    let exports = folder.join("profile/exports");
    assert!(!exports.exists() || std::fs::read_dir(exports).unwrap().next().is_none());
    std::fs::write(evidence.join("actual-root-reopen.json"),serde_json::to_vec_pretty(&json!({"actual_default_Root_reopen":true,"public_SourceStore_only":true,"verified_originals":verified,"pending_OS_deliveries_restored":0,"exports_created":0,"MVP_complete":false})).unwrap()).unwrap();
}

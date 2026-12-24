//! Real package files and broker, no substituted model-quality claim.
use memoweave_agent_host::{skills::*, *};
use memoweave_domain::{Epochs, RunId};
use memoweave_policy::session_permissions::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, sync::Arc};

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn bytes() -> Vec<u8> {
    include_bytes!("../../../resources/agent-skills/bundle.json").to_vec()
}
fn modified(mut f: impl FnMut(&mut Value)) -> Vec<u8> {
    let mut value: Value = serde_json::from_slice(&bytes()).unwrap();
    f(&mut value);
    serde_json::to_vec(&value).unwrap()
}
fn epoch() -> Epochs {
    Epochs {
        policy: 1,
        deletion: 1,
    }
}

#[test]
fn builtin_skills_have_pinned_content_explicit_missing_tools_and_closed_native_loading() {
    let package = Arc::new(SkillPackage::builtin().unwrap());
    assert_eq!(package.skills.len(), 7);
    assert!(package.skills.iter().any(|skill| skill.name == "work-report"));
    assert!(package.skills.iter().any(|skill| skill.name == "workspace-control"));
    let catalog = package.catalog(&BTreeSet::new());
    assert!(
        catalog["skills"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["available"] == false && !s["missing_tools"].as_array().unwrap().is_empty())
    );
    let broker = ToolBroker::new(
        package.tools(BTreeSet::new(), Arc::new(|_, _, _| true)),
        Arc::new(|| Some(epoch())),
    )
    .unwrap();
    let session = RunId::new();
    broker
        .open_session(
            session,
            BTreeSet::from([resource()]),
            BackendToolControl::CoreMediated,
        )
        .unwrap();
    for (index, skill) in package.skills.iter().enumerate() {
        let args = json!({"name":skill.name});
        let p = broker
            .prepare(
                session,
                RunId::new(),
                "read_agent_skill",
                args,
                index as u64 * 10 + 1,
            )
            .unwrap();
        assert!(!p.needs_approval);
        let value = broker
            .execute(session, p.ticket, index as u64 * 10 + 2, &|| false)
            .unwrap();
        assert_eq!(value["sha256"], sha(skill.instructions.as_bytes()));
        assert_eq!(value["permissions_granted"], false);
        assert!(!value["missing_tools"].as_array().unwrap().is_empty());
    }
    for bad in [
        json!({"name":"../outside"}),
        json!({"name":"file-draft","approved":true}),
        json!({"name":"file-draft","command":"npm install -g anything"}),
    ] {
        assert!(
            broker
                .prepare(session, RunId::new(), "read_agent_skill", bad, 3)
                .is_err()
        );
    }
    assert!(
        broker
            .prepare(session, RunId::new(), "install_agent_skill", json!({}), 3)
            .is_err()
    );
}

#[test]
fn tampering_missing_license_unknown_install_fields_and_duplicate_versions_preserve_active_package()
{
    let dir = tempfile::tempdir().unwrap();
    let original = bytes();
    let original_sha = sha(&original);
    let missing = modified(|v| {
        v.as_object_mut().unwrap().remove("license_text");
    });
    let command = modified(|v| v["install_command"] = json!("npm install -g must-never-run"));
    let duplicate = modified(|v| v["source_revision"] = json!("different-content-same-version"));
    let next = modified(|v| v["version"] = json!("1.1.1"));
    let pins = [&original, &missing, &command, &duplicate, &next]
        .into_iter()
        .map(|b| sha(b))
        .collect();
    let path = dir.path().join("private-skills");
    let store = SkillStore::open(&path, pins).unwrap();
    let first = store.install(&original, &original_sha, None).unwrap();
    let before = std::fs::read(path.join("active.json")).unwrap();
    let mut tampered = original.clone();
    tampered[20] ^= 1;
    assert_eq!(
        store
            .install(&tampered, &original_sha, Some(&original_sha))
            .err(),
        Some(SkillError::Changed)
    );
    for candidate in [&missing, &command] {
        assert_eq!(
            store
                .install(candidate, &sha(candidate), Some(&original_sha))
                .err(),
            Some(SkillError::Invalid)
        );
    }
    assert_eq!(
        store
            .install(&duplicate, &sha(&duplicate), Some(&original_sha))
            .err(),
        Some(SkillError::DuplicateVersion)
    );
    assert_eq!(
        store.install(&next, &sha(&next), None).err(),
        Some(SkillError::Stale)
    );
    assert_eq!(std::fs::read(path.join("active.json")).unwrap(), before);
    assert_eq!(store.current().unwrap().unwrap().0.sha256, first.sha256);
    let upgraded = store
        .install(&next, &sha(&next), Some(&original_sha))
        .unwrap();
    assert_eq!(upgraded.version, "1.1.1");
    drop(store);
    let reopened = SkillStore::open(&path, BTreeSet::from([original_sha, sha(&next)])).unwrap();
    assert_eq!(
        reopened.current().unwrap().unwrap().0.sha256,
        upgraded.sha256
    );
    let archive = path.join(format!("{}.json", upgraded.sha256));
    std::fs::write(archive, b"changed after installation").unwrap();
    assert_eq!(reopened.current().err(), Some(SkillError::Changed));
}

#[test]
fn private_installation_uses_only_native_owned_directory_and_rejects_an_unreviewed_pointer() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("agent-skills");
    let first = SkillStore::builtin_for_profile(dir.path()).unwrap();
    assert_eq!(first.skills.len(), 7);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    let active = root.join("active.json");
    let mut value: Value = serde_json::from_slice(&std::fs::read(&active).unwrap()).unwrap();
    value["sha256"] = json!("../arbitrary-path-not-a-reviewed-hash");
    std::fs::write(active, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(matches!(
        SkillStore::builtin_for_profile(dir.path()),
        Err(SkillError::Changed)
    ));
    assert!(matches!(
        SkillStore::open(
            std::path::Path::new("relative"),
            BTreeSet::from([sha(&bytes())])
        ),
        Err(SkillError::Invalid)
    ));
}

#[test]
#[cfg(windows)]
fn actual_atomic_pointer_replace_failure_keeps_the_previous_package_usable() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("private-skills");
    let old = bytes();
    let next = modified(|v| v["version"] = json!("1.1.1"));
    let store = SkillStore::open(&root, BTreeSet::from([sha(&old), sha(&next)])).unwrap();
    store.install(&old, &sha(&old), None).unwrap();
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(root.join("active.json"))
        .unwrap();
    assert_eq!(
        store.install(&next, &sha(&next), Some(&sha(&old))).err(),
        Some(SkillError::Storage)
    );
    drop(lock);
    assert_eq!(store.current().unwrap().unwrap().0.sha256, sha(&old));
    assert!(std::fs::read_dir(root).unwrap().all(|e| {
        !e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("pending-")
    }));
}

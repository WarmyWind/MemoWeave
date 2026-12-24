use memoweave_model_gateway::llm_settings::*;
use memoweave_storage::ProfileKey;
fn choice(endpoint: &str, route: LlmRoute) -> LlmChoice {
    LlmChoice {
        provider: LlmProvider::OpenaiCompatible,
        endpoint: endpoint.into(),
        model: "explicit-local-model".into(),
        route,
        ..Default::default()
    }
}
fn store(path: &std::path::Path) -> LlmSettingsStore {
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([13; 16]), [17; 32]);
    LlmSettingsStore::open(
        key.protected_document(path.join("llm.aead"), "MDL-LLM-v1")
            .unwrap(),
    )
    .unwrap()
}
#[test]
fn encrypted_configuration_restores_without_exposing_key_in_snapshot_or_debug() {
    let dir = tempfile::tempdir().unwrap();
    let canary = "explicit-llm-secret-canary-not-a-real-key";
    let config = store(dir.path());
    let c = choice("http://127.0.0.1:19301/v1", LlmRoute::Loopback);
    let r = config
        .save(
            1,
            c.clone(),
            CredentialChange::Replace {
                secret: canary.into(),
            },
        )
        .unwrap();
    assert!(r.has_credential);
    assert!(!format!("{r:?}").contains(canary));
    assert!(!serde_json::to_string(&r).unwrap().contains(canary));
    let bytes = std::fs::read(dir.path().join("llm.aead")).unwrap();
    assert!(!bytes.windows(canary.len()).any(|b| b == canary.as_bytes()));
    assert!(
        !format!(
            "{:?}",
            CredentialChange::Replace {
                secret: canary.into()
            }
        )
        .contains(canary)
    );
    drop(config);
    let cold = store(dir.path());
    assert_eq!(cold.snapshot().unwrap().choice, Some(c));
    assert!(cold.snapshot().unwrap().has_credential);
    let mut pipe = vec![];
    cold.write_connection_probe(2, &mut pipe).unwrap();
    let p: serde_json::Value = serde_json::from_slice(&pipe).unwrap();
    assert_eq!(p["api_key"], canary);
    assert!(p.get("text").is_none() && p.get("tools").is_none());
}
#[test]
fn changed_origin_drops_credential_and_stale_or_bad_updates_preserve_old_configuration() {
    let dir = tempfile::tempdir().unwrap();
    let config = store(dir.path());
    let local = choice("http://127.0.0.1:19301/v1", LlmRoute::Loopback);
    config
        .save(
            1,
            local.clone(),
            CredentialChange::Replace {
                secret: "explicit-canary".into(),
            },
        )
        .unwrap();
    assert_eq!(
        config
            .save(1, local.clone(), CredentialChange::Clear)
            .unwrap_err(),
        LlmSettingsError::Changed
    );
    assert!(
        config
            .save(
                2,
                local.clone(),
                CredentialChange::Replace {
                    secret: "invalid\r\nheader".into()
                }
            )
            .is_err()
    );
    assert_eq!(config.snapshot().unwrap().revision, 2);
    let kept = config
        .save(2, local.clone(), CredentialChange::Keep)
        .unwrap();
    assert!(kept.has_credential);
    let remote = config
        .save(
            3,
            choice("https://example.invalid/v1", LlmRoute::ExternalHttps),
            CredentialChange::Keep,
        )
        .unwrap();
    assert!(!remote.has_credential);
    assert!(config.write_connection_probe(3, vec![]).is_err());
    let c = store(dir.path()).snapshot().unwrap();
    assert_eq!(c.revision, 4);
    assert_eq!(c.choice.unwrap().route, LlmRoute::ExternalHttps);
}
#[test]
fn url_credentials_query_redirect_targets_and_noncanonical_endpoints_are_rejected() {
    for endpoint in [
        "https://127.0.0.1/v1",
        "http://localhost:19301/v1",
        "http://127.1:19301/v1",
        "http://2130706433:19301/v1",
        "http://127.0.0.1:0/v1",
        "http://user:secret@127.0.0.1/v1",
        "http://127.0.0.1/v1?key=secret",
        "http://127.0.0.1/v1#secret",
        "http://127.0.0.1/a/../v1",
        "file:///v1",
        "http://127.0.0.1\\v1",
    ] {
        assert!(
            choice(endpoint, LlmRoute::Loopback).validate().is_err(),
            "{endpoint}"
        );
    }
    assert!(
        choice("http://example.invalid/v1", LlmRoute::ExternalHttps)
            .validate()
            .is_err()
    );
    assert!(
        choice("https://example.invalid/v1", LlmRoute::ExternalHttps)
            .validate()
            .is_ok()
    );
    assert!(
        choice("http://[::1]:19301/v1", LlmRoute::Loopback)
            .validate()
            .is_ok()
    );
}
#[test]
fn corrupted_protected_configuration_is_not_reset_or_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let config = store(dir.path());
    config
        .save(
            1,
            choice("http://127.0.0.1:19301/v1", LlmRoute::Loopback),
            CredentialChange::Clear,
        )
        .unwrap();
    drop(config);
    let path = dir.path().join("llm.aead");
    let mut raw = std::fs::read(&path).unwrap();
    let last = raw.len() - 1;
    raw[last] ^= 1;
    std::fs::write(&path, &raw).unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([13; 16]), [17; 32]);
    assert!(
        LlmSettingsStore::open(key.protected_document(path.clone(), "MDL-LLM-v1").unwrap())
            .is_err()
    );
    assert_eq!(std::fs::read(path).unwrap(), raw);
}
#[test]
fn live_pi_runtime_catalog_detect_and_oauth_missing_client() {
    use memoweave_model_gateway::{pi_oauth::*, pi_probe::PiProbeClient};
    use std::{path::Path, sync::Arc, time::Duration};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let node = root.join(".tools/agent-node/node.exe");
    if !node.is_file() {
        return;
    }
    let client = PiProbeClient::open(&root, &node).unwrap();
    let catalog = client.list_providers().unwrap();
    assert_eq!(catalog["pi_version"], "1.10.0");
    assert_eq!(catalog["providers"].as_array().unwrap().len(), 46);
    assert_eq!(catalog["oauthProviders"].as_array().unwrap().len(), 10);
    let auth = client.detect_local_auth().unwrap();
    assert_eq!(auth["schema_version"], 1);
    let dir = tempfile::tempdir().unwrap();
    let cfg = Arc::new(store(dir.path()));
    let mgr = PiOauthManager::new();
    let started = mgr.start(&client, cfg.clone(), "google-ai-ultra", PiOauthStartOptions::default()).unwrap();
    assert!(started.session_id.is_some());
    let mut final_status = mgr.status();
    for _ in 0..40 {
        final_status = mgr.status();
        if final_status.status == PiOauthState::ClientCredentialsRequired
            || final_status.status == PiOauthState::Failed
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if std::env::var_os("PI_GOOGLE_AI_ULTRA_CLIENT").is_none() {
        assert_eq!(final_status.status, PiOauthState::ClientCredentialsRequired);
    }
    let _ = mgr.cancel(None);
}

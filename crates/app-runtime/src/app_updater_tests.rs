use super::*;
use memoweave_sync::ed25519_dalek::{Signer, SigningKey};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
};

fn spawn_one_shot_http(status_line: &str, content_type: &str, body: Vec<u8>) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let status = status_line.to_owned();
    let ct = content_type.to_owned();
    let handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut req_buf = [0u8; 2048];
            let _ = stream.read(&mut req_buf);
            let header = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&body);
            let _ = stream.flush();
        }
    });
    (format!("http://127.0.0.1:{}/latest.json", addr.port()), handle)
}

#[test]
fn ed25519_signed_manifest_verifies_newer_rejects_tamper_and_handles_equal_older() {
    let signing = SigningKey::from_bytes(&[0x42u8; 32]);
    let pubkey_bytes = signing.verifying_key().to_bytes();
    let cfg = UpdaterConfig {
        pubkey_bytes: Some(pubkey_bytes),
        feed_url: None,
    };
    let dl_url = "https://releases.example.com/MemoWeave_0.2.0_x64-setup.exe";
    let sha = "a".repeat(64);
    let payload = canonical_manifest_payload("0.2.0", &sha, dl_url);
    let sig_b64 = STANDARD.encode(signing.sign(payload.as_bytes()).to_bytes());

    // 1. Valid newer version passes with signature_verified=true
    let body_ok = serde_json::to_vec(&serde_json::json!({
        "version": "0.2.0",
        "notes": "Phase VII release",
        "pub_date": "2026-12-20T00:00:00Z",
        "url": dl_url,
        "sha256": sha,
        "signature": sig_b64
    }))
    .unwrap();
    let (url1, h1) = spawn_one_shot_http("200 OK", "application/json", body_ok);
    let res1 = check_app_update_with_config("0.1.40", &cfg, Some(&url1)).unwrap();
    h1.join().unwrap();
    assert!(res1.update_available);
    assert!(res1.signature_verified);
    assert!(res1.updater_configured);
    assert_eq!(res1.latest_version.as_deref(), Some("0.2.0"));
    assert_eq!(res1.sha256.as_deref(), Some(sha.as_str()));

    // 2. Tampered manifest (changed url with original signature) is rejected!
    let body_tampered = serde_json::to_vec(&serde_json::json!({
        "version": "0.2.0",
        "url": "https://evil.example.com/trojan.exe",
        "sha256": sha,
        "signature": sig_b64
    }))
    .unwrap();
    let (url2, h2) = spawn_one_shot_http("200 OK", "application/json", body_tampered);
    let err = check_app_update_with_config("0.1.40", &cfg, Some(&url2)).unwrap_err();
    h2.join().unwrap();
    assert_eq!(err.code, "invalid_update_signature");

    // 3. Equal/older signed version returns update_available=false, signature_verified=true
    let eq_payload = canonical_manifest_payload("0.1.40", &sha, dl_url);
    let eq_sig = STANDARD.encode(signing.sign(eq_payload.as_bytes()).to_bytes());
    let body_eq = serde_json::to_vec(&serde_json::json!({
        "version": "0.1.40",
        "url": dl_url,
        "sha256": sha,
        "signature": eq_sig
    }))
    .unwrap();
    let (url3, h3) = spawn_one_shot_http("200 OK", "application/json", body_eq);
    let res3 = check_app_update_with_config("0.1.40", &cfg, Some(&url3)).unwrap();
    h3.join().unwrap();
    assert!(!res3.update_available);
    assert!(res3.signature_verified);
}

#[test]
fn download_and_install_update_verifies_sha256_and_deletes_mismatch() {
    use sha2::{Digest, Sha256};
    let tmp = tempfile::tempdir().unwrap();
    let payload = b"MZ-signed-installer-payload-bytes-1234567890".to_vec();
    let good_sha = format!("{:x}", Sha256::digest(&payload));

    // 1. Valid download (launch_installer=false) succeeds
    let (url_ok, h_ok) = spawn_one_shot_http("200 OK", "application/octet-stream", payload.clone());
    let res = download_and_install_update_into(tmp.path(), &url_ok, &good_sha, false).unwrap();
    h_ok.join().unwrap();
    assert!(!res.launched);
    assert_eq!(res.sha256, good_sha);
    assert!(!res.installer_path.starts_with(r"\\?\"));
    assert!(Path::new(&res.installer_path).is_file());

    // 2. SHA-256 mismatch rejects and deletes .part file
    let bad_sha = "f".repeat(64);
    let (url_bad, h_bad) = spawn_one_shot_http("200 OK", "application/octet-stream", payload);
    let err = download_and_install_update_into(tmp.path(), &url_bad, &bad_sha, false).unwrap_err();
    h_bad.join().unwrap();
    assert_eq!(err.code, "sha256_mismatch");
    let part = tmp.path().join(format!("memoweave-update-{}.exe.part", &bad_sha[..12]));
    assert!(!part.exists());
}


#[test]
fn sign_update_manifest_cli_round_trip_verifies_in_rust_and_rejects_tamper() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir.parent().unwrap().parent().unwrap();
    let script = repo_root.join("tools/release/sign_update_manifest.py");
    assert!(script.is_file(), "missing {}", script.display());
    let venv_py = repo_root.join(".venv/Scripts/python.exe");
    let py = if venv_py.is_file() {
        venv_py
    } else {
        PathBuf::from("python")
    };

    let tmp = tempfile::tempdir().unwrap();
    let keys_dir = tmp.path().join("keys");
    let installer = tmp.path().join("MemoWeave_0.9.0_x64-setup.exe");
    fs::write(&installer, b"MZ-real-signed-installer-payload-roundtrip-36a").unwrap();
    let out_manifest = tmp.path().join("latest.json");

    let keygen_out = Command::new(&py)
        .args([script.to_str().unwrap(), "keygen", "--out-dir", keys_dir.to_str().unwrap()])
        .output()
        .expect("run keygen");
    assert!(keygen_out.status.success(), "keygen failed: {}", String::from_utf8_lossy(&keygen_out.stderr));

    let priv_path = keys_dir.join("ed25519-private.b64");
    let pub_path = keys_dir.join("ed25519-public.b64");
    let dl_url = "https://releases.memoweave.local/MemoWeave_0.9.0_x64-setup.exe";

    let signed = Command::new(&py)
        .args([
            script.to_str().unwrap(),
            "sign",
            "--private-key",
            priv_path.to_str().unwrap(),
            "--version",
            "0.9.0",
            "--installer",
            installer.to_str().unwrap(),
            "--url",
            dl_url,
            "--notes",
            "Round-trip Ed25519 release",
            "--out",
            out_manifest.to_str().unwrap(),
        ])
        .output()
        .expect("run sign");
    assert!(signed.status.success(), "sign failed: {}", String::from_utf8_lossy(&signed.stderr));

    let ver_ok = Command::new(&py)
        .args([
            script.to_str().unwrap(),
            "verify",
            "--public-key",
            pub_path.to_str().unwrap(),
            "--manifest",
            out_manifest.to_str().unwrap(),
        ])
        .output()
        .expect("run verify");
    assert!(ver_ok.status.success(), "verify failed: {}", String::from_utf8_lossy(&ver_ok.stderr));

    let pub_b64 = fs::read_to_string(&pub_path).unwrap();
    let pk = decode_ed25519_pubkey(&pub_b64).expect("decode generated ed25519 pubkey");
    let cfg = UpdaterConfig {
        pubkey_bytes: Some(pk),
        feed_url: None,
    };
    let manifest_bytes = fs::read(&out_manifest).unwrap();
    let (feed_url, h1) = spawn_one_shot_http("200 OK", "application/json", manifest_bytes);
    let checked = check_app_update_with_config("0.1.44", &cfg, Some(&feed_url)).unwrap();
    h1.join().unwrap();
    assert!(checked.signature_verified);
    assert!(checked.update_available);
    assert_eq!(checked.latest_version.as_deref(), Some("0.9.0"));

    // Flip 1 byte in manifest version and verify BOTH CLI and Rust reject tamper!
    let mut val: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&out_manifest).unwrap()).unwrap();
    val["version"] = serde_json::json!("0.9.1");
    let tampered_path = tmp.path().join("latest-tampered.json");
    let tampered_bytes = serde_json::to_vec_pretty(&val).unwrap();
    fs::write(&tampered_path, &tampered_bytes).unwrap();

    let ver_bad = Command::new(&py)
        .args([
            script.to_str().unwrap(),
            "verify",
            "--public-key",
            pub_b64.trim(),
            "--manifest",
            tampered_path.to_str().unwrap(),
        ])
        .output()
        .expect("run verify tampered");
    assert!(!ver_bad.status.success(), "tampered manifest must fail CLI verify");

    let (bad_url, h2) = spawn_one_shot_http("200 OK", "application/json", tampered_bytes);
    let err = check_app_update_with_config("0.1.44", &cfg, Some(&bad_url)).unwrap_err();
    h2.join().unwrap();
    assert_eq!(err.code, "invalid_update_signature");
}

#[test]
fn current_app_version_matches_tauri_conf_and_prevents_self_update_loop() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let tauri_conf = manifest_dir.join("../../apps/windows/src-tauri/tauri.conf.json");
    let raw = fs::read_to_string(&tauri_conf).expect("read tauri.conf.json");
    let val: serde_json::Value = serde_json::from_str(&raw).expect("parse tauri.conf.json");
    let expected = val["version"]
        .as_str()
        .expect("tauri.conf.json version")
        .trim();
    let cur = current_app_version();
    assert!(!cur.is_empty(), "current_app_version must not be empty");
    assert_eq!(
        cur, expected,
        "current_app_version must match apps/windows/src-tauri/tauri.conf.json"
    );

    let signing = SigningKey::from_bytes(&[0x55u8; 32]);
    let cfg = UpdaterConfig {
        pubkey_bytes: Some(signing.verifying_key().to_bytes()),
        feed_url: None,
    };
    let dl_url = format!("https://releases.example.com/MemoWeave_{cur}_x64-setup.exe");
    let sha = "b".repeat(64);
    let payload = canonical_manifest_payload(&cur, &sha, &dl_url);
    let sig_b64 = STANDARD.encode(signing.sign(payload.as_bytes()).to_bytes());
    let body = serde_json::to_vec(&serde_json::json!({
        "version": cur,
        "url": dl_url,
        "sha256": sha,
        "signature": sig_b64
    }))
    .unwrap();
    let (feed_url, handle) = spawn_one_shot_http("200 OK", "application/json", body);
    let res = check_app_update_with_config(&cur, &cfg, Some(&feed_url)).unwrap();
    handle.join().unwrap();
    assert_eq!(res.current_version, expected);
    assert_eq!(res.latest_version.as_deref(), Some(expected));
    assert!(res.signature_verified);
    assert!(
        !res.update_available,
        "same-version release feed must not trigger self-update loop"
    );
}

#[test]
fn generate_release_feed_cli_ephemeral_key_verifies_in_rust_app_updater() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir.parent().unwrap().parent().unwrap();
    let script = repo_root.join("tools/release/generate_release_feed.py");
    assert!(script.is_file(), "missing {}", script.display());
    let venv_py = repo_root.join(".venv/Scripts/python.exe");
    let py = if venv_py.is_file() {
        venv_py
    } else {
        PathBuf::from("python")
    };

    let tmp = tempfile::tempdir().unwrap();
    let full_exe = tmp.path().join("MemoWeave_0.9.50_x64-setup.exe");
    let slim_exe = tmp.path().join("MemoWeave_0.9.50_x64-slim-setup.exe");
    fs::write(&full_exe, b"MZ-track26a-full-installer-payload").unwrap();
    fs::write(&slim_exe, b"MZ-track26a-slim-installer-payload").unwrap();
    let feed_path = tmp.path().join("latest.json");
    let summary_path = tmp.path().join("summary.json");

    let out = Command::new(&py)
        .args([
            script.to_str().unwrap(),
            "--version",
            "0.9.50",
            "--installer",
            full_exe.to_str().unwrap(),
            "--slim-installer",
            slim_exe.to_str().unwrap(),
            "--download-base-url",
            "https://releases.memoweave.local/windows/x86_64",
            "--output-feed",
            feed_path.to_str().unwrap(),
            "--summary-out",
            summary_path.to_str().unwrap(),
            "--ephemeral-test-key",
        ])
        .output()
        .expect("run generate_release_feed.py");
    assert!(
        out.status.success(),
        "generate_release_feed.py failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let summary: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&summary_path).unwrap()).unwrap();
    assert_eq!(summary["signature_verified"], true);
    let pub_b64 = summary["public_key_b64"].as_str().unwrap();
    let pk = decode_ed25519_pubkey(pub_b64).expect("decode ephemeral pubkey");
    let cfg = UpdaterConfig {
        pubkey_bytes: Some(pk),
        feed_url: None,
    };
    let feed_bytes = fs::read(&feed_path).unwrap();
    let (feed_url, handle) = spawn_one_shot_http("200 OK", "application/json", feed_bytes);
    let res = check_app_update_with_config("0.1.45", &cfg, Some(&feed_url)).unwrap();
    handle.join().unwrap();
    assert!(res.signature_verified);
    assert!(res.update_available);
    assert_eq!(res.latest_version.as_deref(), Some("0.9.50"));
}

#[test]
fn github_releases_api_payload_parses_windows_installer_and_sha256_digest() {
    let sha = "c".repeat(64);
    let body = serde_json::to_vec(&serde_json::json!({
        "tag_name": "v0.2.5",
        "body": "## What's New\n- Precision Aero\n- Auto-update push",
        "published_at": "2026-12-24T08:00:00Z",
        "html_url": "https://github.com/WarmyWind/MemoWeave/releases/tag/v0.2.5",
        "assets": [
            {
                "name": "app-arm64-v8a-release.apk",
                "browser_download_url": "https://github.com/WarmyWind/MemoWeave/releases/download/v0.2.5/app-arm64-v8a-release.apk"
            },
            {
                "name": "MemoWeave_0.2.5_x64-slim-setup.exe",
                "browser_download_url": "https://github.com/WarmyWind/MemoWeave/releases/download/v0.2.5/MemoWeave_0.2.5_x64-slim-setup.exe",
                "digest": format!("sha256:{}", "d".repeat(64))
            },
            {
                "name": "MemoWeave_0.2.5_x64-setup.exe",
                "browser_download_url": "https://github.com/WarmyWind/MemoWeave/releases/download/v0.2.5/MemoWeave_0.2.5_x64-setup.exe",
                "digest": format!("sha256:{sha}")
            }
        ]
    }))
    .unwrap();
    let (url, handle) = spawn_one_shot_http("200 OK", "application/json", body);
    let res = check_app_update_with_config("0.1.65", &UpdaterConfig::default(), Some(&url)).unwrap();
    handle.join().unwrap();
    assert!(res.update_available);
    assert_eq!(res.latest_version.as_deref(), Some("0.2.5"));
    assert_eq!(
        res.download_url.as_deref(),
        Some("https://github.com/WarmyWind/MemoWeave/releases/download/v0.2.5/MemoWeave_0.2.5_x64-setup.exe")
    );
    assert_eq!(res.sha256.as_deref(), Some(sha.as_str()));
    assert!(res.release_notes.as_deref().unwrap_or("").contains("Auto-update push"));
}

#[test]
fn production_update_dispatch_pins_verified_update_rejects_http_and_uses_nsis_update_relaunch_args() {
    assert_eq!(NSIS_SILENT_UPDATE_ARGS, &["/S", "/UPDATE", "/R"]);

    let tmp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(tmp.path(), None).unwrap();
    let sha = "e".repeat(64);
    let https_url = "https://github.com/WarmyWind/MemoWeave/releases/download/v0.2.9/MemoWeave_0.2.9_x64-setup.exe";

    // 1. Production IPC dispatch rejects non-HTTPS http:// URL (even loopback) immediately.
    let http_err = root
        .handle(&IpcRequest {
            schema_version: 1,
            request_id: memoweave_domain::RunId::new(),
            action: DesktopAction::DownloadAndInstallUpdate {
                download_url: "http://127.0.0.1:8080/setup.exe".into(),
                expected_sha256: sha.clone(),
                launch_installer: Some(false),
            },
        })
        .unwrap_err();
    assert_eq!(http_err.code, "invalid_update_url");

    // 2. Without a prior signature-verified CheckAppUpdate, BOTH launch_installer=false AND true are rejected!
    for launch_opt in [Some(false), None, Some(true)] {
        let unverified_err = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: memoweave_domain::RunId::new(),
                action: DesktopAction::DownloadAndInstallUpdate {
                    download_url: https_url.into(),
                    expected_sha256: sha.clone(),
                    launch_installer: launch_opt,
                },
            })
            .unwrap_err();
        assert_eq!(
            unverified_err.code, "update_signature_unverified",
            "unpinned DownloadAndInstallUpdate must be rejected for launch_installer={launch_opt:?}"
        );
        assert_eq!(
            unverified_err.message,
            "更新包未通过官方签名校验，已拒绝自动安装，请前往 GitHub Releases 手动下载。"
        );
    }

    // 3. Recording a signature-verified CheckAppUpdate pins (url, sha256) in DesktopRoot.
    root.sync_verified_update_from_check(&AppUpdateCheckResult {
        current_version: "0.1.68".into(),
        latest_version: Some("0.2.9".into()),
        update_available: true,
        signature_verified: true,
        updater_configured: true,
        pub_date: None,
        release_notes: None,
        download_url: Some(https_url.into()),
        sha256: Some(sha.clone()),
        mirror_node_label: None,
        message: "发现新版本".into(),
    });
    let pinned = root.verified_update_candidate().expect("verified update pinned");
    assert_eq!(pinned.version, "0.2.9");
    assert!(validate_production_update_install(Some(&pinned), https_url, &sha, false).is_ok());
    assert!(validate_production_update_install(Some(&pinned), https_url, &sha, true).is_ok());

    // An unverified candidate struct (signature_verified == false) MUST also be rejected even for launch_installer=false.
    let mut unverified_candidate = pinned.clone();
    unverified_candidate.signature_verified = false;
    assert_eq!(
        validate_production_update_install(Some(&unverified_candidate), https_url, &sha, false)
            .unwrap_err()
            .code,
        "update_signature_unverified"
    );

    // Mismatched URL or SHA-256 against Core-pinned candidate MUST be rejected for BOTH launch_installer=false and true!
    for launch_opt in [Some(false), Some(true)] {
        let mismatch_url = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: memoweave_domain::RunId::new(),
                action: DesktopAction::DownloadAndInstallUpdate {
                    download_url: "https://evil.example.com/fake.exe".into(),
                    expected_sha256: sha.clone(),
                    launch_installer: launch_opt,
                },
            })
            .unwrap_err();
        assert_eq!(mismatch_url.code, "update_signature_unverified");

        let mismatch_sha = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: memoweave_domain::RunId::new(),
                action: DesktopAction::DownloadAndInstallUpdate {
                    download_url: https_url.into(),
                    expected_sha256: "f".repeat(64),
                    launch_installer: launch_opt,
                },
            })
            .unwrap_err();
        assert_eq!(mismatch_sha.code, "update_signature_unverified");
    }

    // 4. An unsigned CheckAppUpdate result MUST clear previously pinned verified_update!
    root.sync_verified_update_from_check(&AppUpdateCheckResult {
        current_version: "0.1.68".into(),
        latest_version: Some("0.2.10".into()),
        update_available: true,
        signature_verified: false,
        updater_configured: true,
        pub_date: None,
        release_notes: None,
        download_url: Some(https_url.into()),
        sha256: Some(sha.clone()),
        mirror_node_label: None,
        message: "未签名".into(),
    });
    assert!(root.verified_update_candidate().is_none());
    assert_eq!(
        validate_production_update_install(None, https_url, &sha, false)
            .unwrap_err()
            .code,
        "update_signature_unverified"
    );
    assert_eq!(
        validate_production_update_install(None, https_url, &sha, true)
            .unwrap_err()
            .code,
        "update_signature_unverified"
    );
}

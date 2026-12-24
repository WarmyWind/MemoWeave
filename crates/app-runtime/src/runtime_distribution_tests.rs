use super::*;
use memoweave_storage::zip_extract::sha256_file;

fn crc32_test(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let m = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & m);
        }
    }
    !crc
}

/// Build a minimal valid ZIP (Stored method=0) for unit testing hydration & zip-slip guards.
fn build_test_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let off = out.len() as u32;
        let crc = crc32_test(data);
        let nb = name.as_bytes();
        // Local File Header
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // stored
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(nb);
        out.extend_from_slice(data);
        // Central Directory Header
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&off.to_le_bytes());
        central.extend_from_slice(nb);
    }
    let cd_off = out.len() as u32;
    let cd_len = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_len.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[test]
fn distribution_status_detects_slim_and_valid_hydration_and_rejects_tamper_and_zipslip() {
    let install = tempfile::tempdir().unwrap();
    let runtimes = tempfile::tempdir().unwrap();
    let archives = tempfile::tempdir().unwrap();

    fs::write(
        install.path().join("local-workers.json"),
        r#"{"schema_version":3,"distribution_mode":"slim"}"#,
    )
    .unwrap();
    fs::write(
        install.path().join("windows-updater.json"),
        r#"{"plugins":{"updater":{"pubkey":"REPLACE_IN_CI_WITH_TAURI_SIGNING_PUBLIC_KEY"}}}"#,
    )
    .unwrap();
    let initial = inspect_distribution_status(install.path(), runtimes.path(), None);
    assert_eq!(initial.distribution_mode, "slim");
    assert!(initial.needs_hydration);
    assert!(!initial.updater_configured);
    assert!(initial.components.iter().all(|c| !c.installed && !c.verified));

    // 1. Valid archive hydration succeeds and marks component installed + verified.
    let valid_zip = archives.path().join("pi-runtime.zip");
    fs::write(
        &valid_zip,
        build_test_zip(&[
            ("node.exe", b"MZ-node-stub"),
            ("workers/agent/index.mjs", b"export const ok = true;\n"),
        ]),
    )
    .unwrap();
    let (valid_sha, _) = sha256_file(&valid_zip).unwrap();
    let hydrated =
        hydrate_component_into(runtimes.path(), "pi-runtime", &valid_zip, &valid_sha).unwrap();
    assert!(hydrated.installed && hydrated.verified);
    assert!(runtimes.path().join("pi-runtime/node.exe").is_file());
    assert!(runtimes.path().join("pi-runtime/.verified.json").is_file());

    let after = inspect_distribution_status(install.path(), runtimes.path(), None);
    let pi = after.components.iter().find(|c| c.id == "pi-runtime").unwrap();
    assert!(pi.installed && pi.verified);
    assert!(after.needs_hydration, "local-runtime still missing so needs_hydration remains true");

    // 1b. Hydrating the second component flips needs_hydration to false.
    let local_zip = archives.path().join("local-runtime.zip");
    fs::write(&local_zip, build_test_zip(&[("python/python.exe", b"MZ-py-stub")])).unwrap();
    let (local_sha, _) = sha256_file(&local_zip).unwrap();
    hydrate_component_into(runtimes.path(), "local-runtime", &local_zip, &local_sha).unwrap();
    let all_ready = inspect_distribution_status(install.path(), runtimes.path(), None);
    assert!(!all_ready.needs_hydration);
    fs::remove_dir_all(runtimes.path().join("local-runtime")).unwrap();

    // 2. SHA-256 mismatch is cleanly rejected and leaves target untouched.
    let wrong_sha = "0".repeat(64);
    let err_sha =
        hydrate_component_into(runtimes.path(), "local-runtime", &valid_zip, &wrong_sha).unwrap_err();
    assert_eq!(err_sha.code, "sha256_mismatch");
    assert!(!runtimes.path().join("local-runtime").exists());

    // 3. Zip-slip traversal (`../evil.txt`) is cleanly rejected and writes nothing outside.
    let evil_zip = archives.path().join("evil.zip");
    fs::write(&evil_zip, build_test_zip(&[("../evil.txt", b"pwned")])).unwrap();
    let (evil_sha, _) = sha256_file(&evil_zip).unwrap();
    let err_slip =
        hydrate_component_into(runtimes.path(), "local-runtime", &evil_zip, &evil_sha).unwrap_err();
    assert_eq!(err_slip.code, "unsafe_archive_path");
    assert!(!runtimes.path().join("evil.txt").exists());
    assert!(!runtimes.path().join("local-runtime").exists());
}

#[test]
fn bundled_distribution_uses_manifest_and_falls_back_to_dir_size_and_digest() {
    let install = tempfile::tempdir().unwrap();
    let runtimes = tempfile::tempdir().unwrap();

    fs::write(install.path().join("local-workers.json"), r#"{"schema_version":2}"#).unwrap();
    let local_dir = install.path().join("local-runtime");
    fs::create_dir_all(local_dir.join("python")).unwrap();
    fs::write(local_dir.join("python/python.exe"), vec![b'P'; 1200]).unwrap();
    fs::write(local_dir.join("manifest.json"), br#"{"runtime":"local-v1"}"#).unwrap();

    let pi_dir = install.path().join("pi-runtime");
    fs::create_dir_all(&pi_dir).unwrap();
    fs::write(pi_dir.join("node.exe"), vec![b'N'; 2400]).unwrap();

    // 1. Without runtime-components.json, fallback computes real non-zero bytes & 64-hex SHA-256.
    let fallback = inspect_distribution_status(install.path(), runtimes.path(), None);
    assert_eq!(fallback.distribution_mode, "bundled");
    assert!(!fallback.needs_hydration);
    let local_fb = fallback.components.iter().find(|c| c.id == "local-runtime").unwrap();
    let pi_fb = fallback.components.iter().find(|c| c.id == "pi-runtime").unwrap();
    assert!(local_fb.installed && local_fb.verified);
    assert_eq!(local_fb.bytes, 1200 + 22);
    assert_eq!(local_fb.sha256.as_deref().map(str::len), Some(64));
    assert!(pi_fb.installed && pi_fb.verified);
    assert_eq!(pi_fb.bytes, 2400);
    assert_eq!(pi_fb.sha256.as_deref().map(str::len), Some(64));

    // 2. With runtime-components.json present, manifest bytes & SHA-256 take precedence.
    let local_sha = "a".repeat(64);
    let pi_sha = "b".repeat(64);
    let manifest = serde_json::json!({
        "schema_version": 1,
        "app_version": "0.1.41",
        "distribution_mode": "bundled",
        "components": [
            {
                "id": "local-runtime",
                "label": "本地语音/OCR/向量模型与 Python 运行时",
                "version": "py3.11.11-models3",
                "sha256": local_sha,
                "bytes": 987654321u64,
                "url_template": "https://releases.memoweave.local/v{{app_version}}/{{id}}-{{version}}.zip"
            },
            {
                "id": "pi-runtime",
                "label": "内置 Agent (Node.js + Pi) 运行时",
                "version": "pi0.67.68-node22",
                "sha256": pi_sha,
                "bytes": 123456789u64,
                "url_template": "https://releases.memoweave.local/v0.1.41/pi-runtime.zip"
            }
        ]
    });
    fs::write(
        install.path().join("runtime-components.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    let populated = inspect_distribution_status(install.path(), runtimes.path(), None);
    assert_eq!(populated.app_version, "0.1.41");
    let local_pop = populated.components.iter().find(|c| c.id == "local-runtime").unwrap();
    let pi_pop = populated.components.iter().find(|c| c.id == "pi-runtime").unwrap();
    assert_eq!(local_pop.bytes, 987654321);
    assert_eq!(local_pop.sha256.as_deref(), Some(local_sha.as_str()));
    assert_eq!(
        local_pop.url_template.as_deref(),
        Some("https://releases.memoweave.local/v0.1.41/local-runtime-py3.11.11-models3.zip")
    );
    assert_eq!(pi_pop.bytes, 123456789);
    assert_eq!(pi_pop.sha256.as_deref(), Some(pi_sha.as_str()));
    assert_eq!(
        pi_pop.url_template.as_deref(),
        Some("https://releases.memoweave.local/v0.1.41/pi-runtime.zip")
    );
}


#[test]
fn resumable_http_206_download_hydrates_component_and_cleans_part_file() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    let runtimes = tempfile::tempdir().unwrap();
    let zip_bytes = build_test_zip(&[
        ("node.exe", b"MZ-node-resumed-binary"),
        ("workers/agent/index.mjs", b"export const resumed = true;\n"),
    ]);
    let expected_sha = {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(&zip_bytes))
    };
    // Pre-seed first 40 bytes into .downloads/pi-runtime.zip.part to prove Range HTTP 206 resume!
    let split = 40usize;
    let dl_dir = runtimes.path().join(".downloads");
    fs::create_dir_all(&dl_dir).unwrap();
    let part = dl_dir.join("pi-runtime.zip.part");
    fs::write(&part, &zip_bytes[..split]).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let seen_range = Arc::new(Mutex::new(String::new()));
    let seen_range_srv = seen_range.clone();
    let total = zip_bytes.len();
    let tail_bytes = zip_bytes[split..].to_vec();
    let srv = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 2048];
        let n = stream.read(&mut buf).unwrap_or(0);
        let req_txt = String::from_utf8_lossy(&buf[..n]);
        for line in req_txt.lines() {
            if line.to_ascii_lowercase().starts_with("range:") {
                *seen_range_srv.lock().unwrap() = line.trim().to_owned();
            }
        }
        let resp_hdr = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {split}-{}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            total - 1,
            tail_bytes.len()
        );
        stream.write_all(resp_hdr.as_bytes()).unwrap();
        stream.write_all(&tail_bytes).unwrap();
        stream.flush().unwrap();
    });

    let progress = Arc::new(Mutex::new(RuntimeHydrationProgress::default()));
    let cancel = Arc::new(AtomicBool::new(false));
    let url = format!("http://127.0.0.1:{}/pi-runtime.zip", addr.port());
    let status = download_and_hydrate_component_into(
        runtimes.path(),
        "pi-runtime",
        &url,
        &expected_sha,
        &progress,
        &cancel,
    )
    .unwrap();
    srv.join().unwrap();

    assert!(seen_range.lock().unwrap().contains(&format!("bytes={split}-")));
    assert!(status.installed && status.verified);
    assert!(runtimes.path().join("pi-runtime/node.exe").is_file());
    assert!(!part.exists(), ".part file must be removed after atomic hydration");
    let final_prog = progress.lock().unwrap().clone();
    assert_eq!(final_prog.state, "done");
    assert_eq!(final_prog.percent, 100);
    assert_eq!(final_prog.downloaded_bytes, total as u64);
}


#[test]
fn cancel_mid_download_stops_promptly_keeps_part_and_resumes_to_done() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    let runtimes = tempfile::tempdir().unwrap();
    let big_body = vec![b'Z'; 192 * 1024];
    let zip_bytes = build_test_zip(&[("node.exe", &big_body)]);
    let expected_sha = {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(&zip_bytes))
    };
    let total = zip_bytes.len();
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_trigger = cancel.clone();
    let cancelled_at: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
    let cancelled_at_srv = cancelled_at.clone();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let payload_1 = zip_bytes.clone();
    let srv = std::thread::spawn(move || {
        // Request 1: stream chunks slowly; cancel triggers after 2 chunks.
        if let Ok((mut s, _)) = listener.accept() {
            let mut req = [0u8; 2048];
            let _ = s.read(&mut req);
            let hdr = format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n");
            let _ = s.write_all(hdr.as_bytes());
            for (idx, chunk) in payload_1.chunks(16 * 1024).enumerate() {
                if s.write_all(chunk).is_err() {
                    break;
                }
                let _ = s.flush();
                if idx == 1 {
                    *cancelled_at_srv.lock().unwrap() = Some(Instant::now());
                    cancel_trigger.store(true, Ordering::Release);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        // Request 2: serve HTTP 206 resume from Range offset.
        if let Ok((mut s, _)) = listener.accept() {
            let mut req = [0u8; 2048];
            let n = s.read(&mut req).unwrap_or(0);
            let txt = String::from_utf8_lossy(&req[..n]);
            let start = txt
                .lines()
                .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                .and_then(|l| l.split('=').nth(1))
                .and_then(|v| v.split('-').next())
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(0);
            let tail = &payload_1[start..];
            let hdr = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                total - 1,
                tail.len()
            );
            let _ = s.write_all(hdr.as_bytes());
            let _ = s.write_all(tail);
            let _ = s.flush();
        }
    });

    let progress = Arc::new(Mutex::new(RuntimeHydrationProgress::default()));
    let url = format!("http://127.0.0.1:{}/pi-runtime.zip", addr.port());
    let err = download_and_hydrate_component_into(
        runtimes.path(),
        "pi-runtime",
        &url,
        &expected_sha,
        &progress,
        &cancel,
    )
    .unwrap_err();
    let stopped_at = Instant::now();
    assert_eq!(err.code, "hydration_cancelled");
    let cancel_latency = cancelled_at
        .lock()
        .unwrap()
        .map(|t| stopped_at.saturating_duration_since(t))
        .expect("cancel signal recorded");
    assert!(cancel_latency < Duration::from_millis(200), "cancel latency {cancel_latency:?} >= 200ms");
    let part = runtimes.path().join(".downloads/pi-runtime.zip.part");
    let part_len = fs::metadata(&part).unwrap().len();
    assert!(part_len > 0 && (part_len as usize) < total);
    assert_eq!(progress.lock().unwrap().state, "cancelled");

    cancel.store(false, Ordering::Release);
    let status = download_and_hydrate_component_into(
        runtimes.path(),
        "pi-runtime",
        &url,
        &expected_sha,
        &progress,
        &cancel,
    )
    .unwrap();
    srv.join().unwrap();
    assert!(status.installed && status.verified);
    assert!(!part.exists());
    assert_eq!(progress.lock().unwrap().state, "done");
}

#[test]
fn production_component_dispatch_pins_manifest_sha256_and_enforces_trusted_download_hosts() {
    let install = tempfile::tempdir().unwrap();
    let pinned_local_sha = "1".repeat(64);
    let pinned_pi_sha = "2".repeat(64);
    let manifest = serde_json::json!({
        "schema_version": 1,
        "app_version": "0.1.68",
        "distribution_mode": "slim",
        "components": [
            {
                "id": "local-runtime",
                "label": "本地运行时",
                "version": "py3.11.11",
                "sha256": pinned_local_sha,
                "bytes": 1024,
                "url_template": "https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.68/MemoWeave_0.1.68_local-runtime-win64.zip"
            },
            {
                "id": "pi-runtime",
                "label": "内置 Agent 运行时",
                "version": "node22",
                "sha256": pinned_pi_sha,
                "bytes": 512,
                "url_template": "https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.68/MemoWeave_0.1.68_pi-runtime-win64.zip"
            }
        ]
    });
    fs::write(
        install.path().join("runtime-components.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();

    let approved = vec![
        "https://edgeone.gh-proxy.org/".to_owned(),
        "https://dl.memoweave.cn/releases/".to_owned(),
    ];

    // 1. Canonical GitHub URL, objects.githubusercontent.com, and approved mirror URLs pass with pinned hash.
    let gh_url = "https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.68/MemoWeave_0.1.68_local-runtime-win64.zip";
    assert!(
        validate_production_component_download(install.path(), "local-runtime", gh_url, &pinned_local_sha, &approved)
            .is_ok()
    );
    let obj_url = "https://objects.githubusercontent.com/github-production-release-asset/local-runtime.zip";
    assert!(
        validate_production_component_download(install.path(), "local-runtime", obj_url, &pinned_local_sha, &approved)
            .is_ok()
    );
    let mirror_gh = format!("https://edgeone.gh-proxy.org/{gh_url}");
    assert!(
        validate_production_component_download(install.path(), "local-runtime", &mirror_gh, &pinned_local_sha, &approved)
            .is_ok()
    );
    let release_mirror = "https://dl.memoweave.cn/releases/v0.1.68/MemoWeave_0.1.68_local-runtime-win64.zip";
    assert!(
        validate_production_component_download(install.path(), "local-runtime", release_mirror, &pinned_local_sha, &approved)
            .is_ok()
    );

    // 2. Mismatched SHA-256 against runtime-components.json MUST be rejected (both online & local)!
    let wrong_sha = "9".repeat(64);
    assert_eq!(
        validate_production_component_download(install.path(), "local-runtime", gh_url, &wrong_sha, &approved)
            .unwrap_err()
            .code,
        "manifest_sha256_mismatch"
    );
    assert_eq!(
        validate_production_component_local_hydrate(install.path(), "pi-runtime", &wrong_sha)
            .unwrap_err()
            .code,
        "manifest_sha256_mismatch"
    );

    // 3. Untrusted third-party HTTPS URL, open-proxy mirror abuse, and HTTP URLs MUST be rejected!
    assert_eq!(
        validate_production_component_download(
            install.path(),
            "local-runtime",
            "https://evil.attacker.example/local-runtime.zip",
            &pinned_local_sha,
            &approved,
        )
        .unwrap_err()
        .code,
        "untrusted_component_url"
    );
    assert_eq!(
        validate_production_component_download(
            install.path(),
            "local-runtime",
            "https://edgeone.gh-proxy.org/https://evil.attacker.example/local-runtime.zip",
            &pinned_local_sha,
            &approved,
        )
        .unwrap_err()
        .code,
        "untrusted_component_url"
    );
    assert_eq!(
        validate_production_component_download(
            install.path(),
            "local-runtime",
            "http://127.0.0.1:8080/local-runtime.zip",
            &pinned_local_sha,
            &approved,
        )
        .unwrap_err()
        .code,
        "untrusted_component_url"
    );

    // 4. End-to-end DesktopRoot IPC dispatch rejects untrusted third-party URL cleanly.
    let profile = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(profile.path(), None).unwrap();
    let ipc_err = root
        .handle(&IpcRequest {
            schema_version: 1,
            request_id: memoweave_domain::RunId::new(),
            action: DesktopAction::DownloadAndHydrateRuntimeComponent {
                component_id: "local-runtime".into(),
                download_url: "https://evil.attacker.example/trojan.zip".into(),
                expected_sha256: pinned_local_sha,
            },
        })
        .unwrap_err();
    assert_eq!(ipc_err.code, "untrusted_component_url");
}

use super::*;
use crate::desktop_root::DesktopRoot;
use memoweave_desktop::{DesktopAction, DesktopCore, DesktopView, IpcRequest};
use memoweave_domain::RunId;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
};

fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
}

fn enable_memory(root: &DesktopRoot) {
    let DesktopView::MemorySettings { settings } =
        ask(root, DesktopAction::GetMemorySettings {}).unwrap()
    else {
        panic!("expected MemorySettings");
    };
    ask(
        root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: settings.policy_revision,
        },
    )
    .unwrap();
}

#[test]
fn encrypted_backup_export_verify_tamper_restore_and_db_health_roundtrip() {
    let profile_dir = tempfile::tempdir().unwrap();
    let work_dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
    enable_memory(&root);

    // Seed a real timeline entry so we prove the snapshot preserves live data.
    ask(
        &root,
        DesktopAction::KbCreateTimelineEntry {
            input: KbCreateTimelineEntryInput {
                entry_type: "note".into(),
                title: "机密测试代号-天枢9981".into(),
                body: "端到端备份恢复验证正文".into(),
                occurred_date: "2026-12-19".into(),
                occurred_time: "15:30".into(),
                tags: vec!["备份验证".into()],
                project_id: None,
                person_ids: vec![],
                todo_status: None,
            },
        },
    )
    .unwrap();

    // 1. Export encrypted .mwbackup with auto-generated recovery key.
    let backup_path = work_dir.path().join("snapshot.mwbackup");
    let DesktopView::EncryptedBackupCreated { backup } = ask(
        &root,
        DesktopAction::CreateEncryptedBackup {
            output_path: backup_path.to_string_lossy().into_owned(),
            recovery_key: None,
        },
    )
    .unwrap() else {
        panic!()
    };
    assert!(backup.recovery_key.starts_with("MW-"));
    assert_eq!(backup.recovery_key.len(), 32);
    assert!(backup.archive_bytes > 64);
    assert!(backup.file_count >= 2);

    // Ciphertext must NOT leak plaintext SQLite header or user note text.
    let raw_archive = fs::read(&backup_path).unwrap();
    assert!(raw_archive.starts_with(BACKUP_MAGIC_BYTES));
    assert!(!raw_archive.windows(15).any(|w| w == b"SQLite format 3"));
    assert!(!raw_archive
        .windows("天枢9981".len())
        .any(|w| w == "天枢9981".as_bytes()));

    // 2. Verify valid key.
    let DesktopView::EncryptedBackupVerified { verification: ok_v } = ask(
        &root,
        DesktopAction::VerifyEncryptedBackup {
            path: backup.path.clone(),
            recovery_key: backup.recovery_key.clone(),
        },
    )
    .unwrap() else {
        panic!()
    };
    assert!(ok_v.valid);
    assert!(ok_v.db_integrity_ok);
    assert_eq!(ok_v.backup_id.as_deref(), Some(backup.backup_id.as_str()));
    assert!(ok_v.error.is_none());

    // 3. Verify wrong key -> valid=false without panic.
    let DesktopView::EncryptedBackupVerified { verification: bad_k } = ask(
        &root,
        DesktopAction::VerifyEncryptedBackup {
            path: backup.path.clone(),
            recovery_key: "MW-AAAA-BBBB-CCCC-DDDD-EEEE-FFFF".into(),
        },
    )
    .unwrap() else {
        panic!()
    };
    assert!(!bad_k.valid);
    assert!(!bad_k.db_integrity_ok);
    assert_eq!(bad_k.error.as_deref(), Some("恢复密钥错误或备份文件已损坏"));

    // 4. Tampered byte -> valid=false.
    let tampered_path = work_dir.path().join("tampered.mwbackup");
    let mut tampered = raw_archive.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 0xFF;
    fs::write(&tampered_path, &tampered).unwrap();
    let DesktopView::EncryptedBackupVerified { verification: bad_t } = ask(
        &root,
        DesktopAction::VerifyEncryptedBackup {
            path: tampered_path.to_string_lossy().into_owned(),
            recovery_key: backup.recovery_key.clone(),
        },
    )
    .unwrap() else {
        panic!()
    };
    assert!(!bad_t.valid);
    assert_eq!(bad_t.error.as_deref(), Some("恢复密钥错误或备份文件已损坏"));

    // 5. Restore refuses non-empty target dir, succeeds on fresh target dir.
    let non_empty = work_dir.path().join("non-empty");
    fs::create_dir_all(&non_empty).unwrap();
    fs::write(non_empty.join("existing.txt"), b"keep").unwrap();
    let err = ask(
        &root,
        DesktopAction::RestoreEncryptedBackup {
            path: backup.path.clone(),
            recovery_key: backup.recovery_key.clone(),
            target_profile_dir: Some(non_empty.to_string_lossy().into_owned()),
        },
    )
    .unwrap_err();
    assert_eq!(err.code, "target_not_empty");

    let restored_dir = work_dir.path().join("restored-profile");
    let DesktopView::EncryptedBackupRestored { restore } = ask(
        &root,
        DesktopAction::RestoreEncryptedBackup {
            path: backup.path.clone(),
            recovery_key: backup.recovery_key.clone(),
            target_profile_dir: Some(restored_dir.to_string_lossy().into_owned()),
        },
    )
    .unwrap() else {
        panic!()
    };
    assert!(restore.db_integrity_ok);
    assert!(!restore.requires_restart);
    assert!(!backup.path.starts_with(r"\\?\"), "backup.path must not expose verbatim prefix");
    assert!(!restore.restored_dir.starts_with(r"\\?\"), "restored_dir must not expose verbatim prefix");
    assert!(restored_dir.join("main.db").is_file());
    assert!(restored_dir.join("profile-key.dpapi").is_file());

    // 6. Verify DB health & maintenance.
    let DesktopView::DbHealth { health } =
        ask(&root, DesktopAction::GetDbHealth {}).unwrap()
    else {
        panic!()
    };
    assert!(health.integrity_ok);
    assert!(health.db_bytes > 0);
    assert!(health.last_backup_ms.is_some());

    let DesktopView::DbMaintenanceCompleted { result: maint } =
        ask(&root, DesktopAction::RunDbMaintenance {}).unwrap()
    else {
        panic!()
    };
    assert!(maint.integrity_ok);
    assert_eq!(maint.after_wal_bytes, 0);
    assert!(maint.summary.contains("WAL"));

    // 7. In-place restore stages verified copy + rollback dir and flags requires_restart=true.
    let DesktopView::EncryptedBackupRestored { restore: inplace } = ask(
        &root,
        DesktopAction::RestoreEncryptedBackup {
            path: backup.path.clone(),
            recovery_key: backup.recovery_key.clone(),
            target_profile_dir: None,
        },
    )
    .unwrap() else {
        panic!()
    };
    assert!(inplace.requires_restart);
    assert!(!inplace.restored_dir.starts_with(r"\\?\"), "in-place restored_dir must not expose verbatim prefix");
    assert!(profile_dir.path().join(".pending-restore.json").is_file());
}

#[derive(Default)]
struct MockDavCapture {
    options_seen: bool,
    put_path: Option<String>,
    put_auth: Option<String>,
    put_body: Vec<u8>,
}

fn spawn_mock_webdav() -> (String, Arc<Mutex<MockDavCapture>>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let cap = Arc::new(Mutex::new(MockDavCapture::default()));
    let cap_bg = cap.clone();
    let handle = thread::spawn(move || {
        for _ in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let mut header_end = None;
            let mut content_len = 0usize;
            while header_end.is_none() {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    header_end = Some(pos + 4);
                    let hdr = String::from_utf8_lossy(&buf[..pos]);
                    for line in hdr.lines() {
                        if let Some((k, v)) = line.split_once(':')
                            && k.trim().eq_ignore_ascii_case("content-length")
                        {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
            }
            let Some(hend) = header_end else { continue };
            while buf.len() < hend + content_len {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            let hdr_str = String::from_utf8_lossy(&buf[..hend - 4]).into_owned();
            let first = hdr_str.lines().next().unwrap_or("");
            let mut parts = first.split_whitespace();
            let method = parts.next().unwrap_or("");
            let path = parts.next().unwrap_or("").to_owned();
            let auth = hdr_str
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.trim().eq_ignore_ascii_case("authorization").then(|| v.trim().to_owned())
                });
            let body = buf[hend..buf.len().min(hend + content_len)].to_vec();
            let mut guard = cap_bg.lock().unwrap();
            if method == "OPTIONS" {
                guard.options_seen = true;
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nAllow: OPTIONS, HEAD, PUT\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            } else if method == "PUT" {
                guard.put_path = Some(path);
                guard.put_auth = auth;
                guard.put_body = body;
                let _ = stream.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            } else {
                let _ = stream.write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        }
    });
    (format!("http://127.0.0.1:{}/dav", addr.port()), cap, handle)
}

#[test]
fn remote_webdav_rejects_plaintext_http_and_uploads_e2ee_ciphertext() {
    let profile_dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
    enable_memory(&root);

    // Reject plaintext non-loopback http://
    let bad = ask(
        &root,
        DesktopAction::SaveRemoteBackupConfig {
            enabled: true,
            provider_kind: "webdav".into(),
            endpoint_url: "http://remote.example.com/dav".into(),
            username: Some("alice".into()),
            secret: Some("super-secret-password".into()),
            clear_secret: None,
            path_prefix: Some("mw".into()),
            region: None,
            bucket: None,
            backup_passphrase: None,
            clear_backup_passphrase: None,
            auto_interval_hours: 24,
        },
    )
    .unwrap_err();
    assert_eq!(bad.code, "insecure_remote_url");

    let (endpoint, cap, handle) = spawn_mock_webdav();
    let DesktopView::RemoteBackupConfig { config: saved } = ask(
        &root,
        DesktopAction::SaveRemoteBackupConfig {
            enabled: true,
            provider_kind: "webdav".into(),
            endpoint_url: endpoint.clone(),
            username: Some("alice".into()),
            secret: Some("s3cr3t-pass".into()),
            clear_secret: None,
            path_prefix: Some("backups".into()),
            region: None,
            bucket: None,
            backup_passphrase: None,
            clear_backup_passphrase: None,
            auto_interval_hours: 12,
        },
    )
    .unwrap() else {
        panic!()
    };
    assert!(saved.enabled);
    assert!(saved.has_secret);
    let json = serde_json::to_string(&saved).unwrap();
    assert!(!json.contains("s3cr3t-pass"));

    let DesktopView::RemoteBackupConnectionTested { result: test_res } =
        ask(&root, DesktopAction::TestRemoteBackupConnection {}).unwrap()
    else {
        panic!()
    };
    assert!(test_res.reachable);
    assert_eq!(test_res.status_code, Some(200));

    let DesktopView::RemoteBackupUploaded { upload } = ask(
        &root,
        DesktopAction::UploadEncryptedBackupRemote { recovery_key: None },
    )
    .unwrap() else {
        panic!()
    };
    handle.join().unwrap();
    let captured = cap.lock().unwrap();
    assert!(captured.options_seen);
    assert!(captured.put_path.as_deref().unwrap().starts_with("/dav/backups/"));
    assert!(captured.put_path.as_deref().unwrap().ends_with(".mwbackup"));
    assert!(captured.put_auth.as_deref().unwrap().starts_with("Basic "));
    assert!(captured.put_body.starts_with(BACKUP_MAGIC_BYTES));
    assert!(!captured.put_body.windows(15).any(|w| w == b"SQLite format 3"));
    assert_eq!(captured.put_body.len() as u64, upload.archive_bytes);

    // Verify uploaded ciphertext can be opened & verified with returned recovery_key.
    let dl = tempfile::tempdir().unwrap();
    let dl_path = dl.path().join("downloaded.mwbackup");
    fs::write(&dl_path, &captured.put_body).unwrap();
    let DesktopView::EncryptedBackupVerified { verification } = ask(
        &root,
        DesktopAction::VerifyEncryptedBackup {
            path: dl_path.to_string_lossy().into_owned(),
            recovery_key: upload.recovery_key,
        },
    )
    .unwrap() else {
        panic!()
    };
    assert!(verification.valid && verification.db_integrity_ok);
}

#[test]
fn startup_inplace_restore_applies_cleanly_and_auto_rolls_back_on_corrupt_swap() {
    let profile_dir = tempfile::tempdir().unwrap();
    let work_dir = tempfile::tempdir().unwrap();
    let backup_path = work_dir.path().join("clean-snap.mwbackup");
    let recovery_key: String;
    let backup_id: String;
    {
        let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
        enable_memory(&root);
        ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "project".into(),
                    title: "备份基准节点-Alpha".into(),
                    summary: "快照前已存在".into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        )
        .unwrap();
        let DesktopView::EncryptedBackupCreated { backup } = ask(
            &root,
            DesktopAction::CreateEncryptedBackup {
                output_path: backup_path.to_string_lossy().into_owned(),
                recovery_key: None,
            },
        )
        .unwrap() else {
            panic!()
        };
        recovery_key = backup.recovery_key;
        backup_id = backup.backup_id;
        // Mutate profile AFTER snapshot
        ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "project".into(),
                    title: "快照后新增节点-Beta".into(),
                    summary: "恢复后应被回退".into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        )
        .unwrap();
        let DesktopView::EncryptedBackupRestored { restore } = ask(
            &root,
            DesktopAction::RestoreEncryptedBackup {
                path: backup_path.to_string_lossy().into_owned(),
                recovery_key: recovery_key.clone(),
                target_profile_dir: None,
            },
        )
        .unwrap() else {
            panic!()
        };
        assert!(restore.requires_restart);
    }
    // Reopen profile: startup applier runs BEFORE SQLite opens main.db
    {
        let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
        assert!(!profile_dir.path().join(".pending-restore.json").exists());
        let DesktopView::DbHealth { health } =
            ask(&root, DesktopAction::GetDbHealth {}).unwrap()
        else {
            panic!()
        };
        assert!(health.integrity_ok);
        let notice = health.last_restore_notice.expect("expected restore notice");
        assert!(!notice.rolled_back);
        assert_eq!(notice.backup_id, backup_id);
        let DesktopView::RestoreNoticeDismissed { dismissed } =
            ask(&root, DesktopAction::DismissRestoreNotice {}).unwrap()
        else {
            panic!()
        };
        assert!(dismissed);
        let DesktopView::DbHealth { health: h2 } =
            ask(&root, DesktopAction::GetDbHealth {}).unwrap()
        else {
            panic!()
        };
        assert!(h2.last_restore_notice.is_none());
        let DesktopView::KbGraph { snapshot: g1 } = ask(
            &root,
            DesktopAction::KbListGraph { query: KbGraphQuery::default() },
        )
        .unwrap() else { panic!() };
        assert!(g1.nodes.iter().any(|n| n.label == "备份基准节点-Alpha"));
        assert!(!g1.nodes.iter().any(|n| n.label == "快照后新增节点-Beta"));

        // Now add Gamma, stage restore, inject post-swap corruption marker, and verify auto-rollback!
        ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "project".into(),
                    title: "回滚保护节点-Gamma".into(),
                    summary: "切换损坏时必须自动回滚保留".into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        )
        .unwrap();
        ask(
            &root,
            DesktopAction::RestoreEncryptedBackup {
                path: backup_path.to_string_lossy().into_owned(),
                recovery_key: recovery_key.clone(),
                target_profile_dir: None,
            },
        )
        .unwrap();
        let pending_dir = profile_dir.path().join(format!(".pending-restore-{backup_id}"));
        fs::write(pending_dir.join(".simulate-swap-corrupt"), b"1").unwrap();
    }
    // Reopen after corrupt swap: MUST auto-rollback to Gamma profile intact!
    let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
    assert!(!profile_dir.path().join(".pending-restore.json").exists());
    let DesktopView::DbHealth { health } = ask(&root, DesktopAction::GetDbHealth {}).unwrap() else {
        panic!()
    };
    assert!(health.integrity_ok);
    let notice = health.last_restore_notice.expect("expected rollback notice");
    assert!(notice.rolled_back);
    let DesktopView::KbGraph { snapshot: g2 } = ask(
        &root,
        DesktopAction::KbListGraph { query: KbGraphQuery::default() },
    )
    .unwrap() else { panic!() };
    assert!(g2.nodes.iter().any(|n| n.label == "回滚保护节点-Gamma"));
}

fn read_http_request(stream: &mut std::net::TcpStream) -> Option<(String, String, String, Vec<u8>)> {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let mut header_end = None;
    let mut content_len = 0usize;
    while header_end.is_none() {
        let n = stream.read(&mut tmp).unwrap_or(0);
        if n == 0 { break; }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = Some(pos + 4);
            let hdr = String::from_utf8_lossy(&buf[..pos]);
            for line in hdr.lines() {
                if let Some((k, v)) = line.split_once(':')
                    && k.trim().eq_ignore_ascii_case("content-length")
                {
                    content_len = v.trim().parse().unwrap_or(0);
                }
            }
        }
    }
    let hend = header_end?;
    while buf.len() < hend + content_len {
        let n = stream.read(&mut tmp).unwrap_or(0);
        if n == 0 { break; }
        buf.extend_from_slice(&tmp[..n]);
    }
    let hdr_str = String::from_utf8_lossy(&buf[..hend - 4]).into_owned();
    let mut parts = hdr_str.lines().next().unwrap_or("").split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let path = parts.next().unwrap_or("").to_owned();
    let body = buf[hend..buf.len().min(hend + content_len)].to_vec();
    Some((method, path, hdr_str, body))
}

#[test]
fn s3_sigv4_head_put_list_get_and_scheduled_backup_roundtrip() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let objects: Arc<Mutex<std::collections::BTreeMap<String, Vec<u8>>>> =
        Arc::new(Mutex::new(Default::default()));
    let sig_log: Arc<Mutex<Vec<(String, String, String)>>> = Arc::new(Mutex::new(vec![]));
    let obj_bg = objects.clone();
    let sig_bg = sig_log.clone();
    let srv = thread::spawn(move || {
        for _ in 0..8 {
            let Ok((mut s, _)) = listener.accept() else { break };
            let Some((method, target, hdrs, body)) = read_http_request(&mut s) else { continue };
            let auth = hdrs
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.trim().eq_ignore_ascii_case("authorization").then(|| v.trim().to_owned())
                })
                .unwrap_or_default();
            sig_bg.lock().unwrap().push((method.clone(), target.clone(), auth.clone()));
            if !auth.starts_with("AWS4-HMAC-SHA256 Credential=AKTEST/") || !auth.contains("Signature=") {
                let _ = s.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue;
            }
            if method == "HEAD" {
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            } else if method == "PUT" {
                let key = target.trim_start_matches("/mw-bkt/").to_owned();
                obj_bg.lock().unwrap().insert(key, body);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nETag: \"e1\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            } else if method == "GET" && target.contains("list-type=2") {
                let mut xml = String::from(r#"<?xml version="1.0" encoding="UTF-8"?><ListBucketResult>"#);
                for (k, v) in obj_bg.lock().unwrap().iter() {
                    xml.push_str(&format!(
                        "<Contents><Key>{k}</Key><LastModified>2026-12-19T12:00:00Z</LastModified><ETag>\"e1\"</ETag><Size>{}</Size></Contents>",
                        v.len()
                    ));
                }
                xml.push_str("</ListBucketResult>");
                let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{xml}", xml.len());
                let _ = s.write_all(resp.as_bytes());
            } else if method == "GET" {
                let key = target.trim_start_matches("/mw-bkt/");
                let data = obj_bg.lock().unwrap().get(key).cloned();
                if let Some(bytes) = data {
                    let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len());
                    let _ = s.write_all(head.as_bytes());
                    let _ = s.write_all(&bytes);
                } else {
                    let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                }
            }
        }
    });

    let profile_dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
    enable_memory(&root);
    let ep = format!("http://127.0.0.1:{}", addr.port());

    // 1. Missing passphrase on scheduled backup sets clear notice and NEVER uploads
    ask(
        &root,
        DesktopAction::SaveRemoteBackupConfig {
            enabled: true,
            provider_kind: "s3_compatible".into(),
            endpoint_url: ep.clone(),
            username: Some("AKTEST".into()),
            secret: Some("SKSECRETKEY123".into()),
            clear_secret: None,
            path_prefix: Some("daily".into()),
            region: Some("us-west-2".into()),
            bucket: Some("mw-bkt".into()),
            backup_passphrase: None,
            clear_backup_passphrase: None,
            auto_interval_hours: 6,
        },
    )
    .unwrap();
    assert_eq!(root.run_scheduled_remote_backup_if_due(None), ScheduledBackupOutcome::MissingPassphrase);
    let DesktopView::RemoteBackupConfig { config: c_err } =
        ask(&root, DesktopAction::GetRemoteBackupConfig {}).unwrap()
    else { panic!() };
    assert!(!c_err.has_backup_passphrase);
    assert!(c_err.last_error.as_deref().unwrap().contains("持久化备份口令"));
    assert!(objects.lock().unwrap().is_empty());

    // 2. Save passphrase (>=12 chars) -> never leaked in public config
    let pass = "My-Strong-Passphrase-2026!";
    let DesktopView::RemoteBackupConfig { config: saved } = ask(
        &root,
        DesktopAction::SaveRemoteBackupConfig {
            enabled: true,
            provider_kind: "s3_compatible".into(),
            endpoint_url: ep,
            username: Some("AKTEST".into()),
            secret: None,
            clear_secret: None,
            path_prefix: Some("daily".into()),
            region: Some("us-west-2".into()),
            bucket: Some("mw-bkt".into()),
            backup_passphrase: Some(pass.into()),
            clear_backup_passphrase: None,
            auto_interval_hours: 6,
        },
    )
    .unwrap() else { panic!() };
    assert!(saved.has_backup_passphrase);
    assert!(!serde_json::to_string(&saved).unwrap().contains(pass));

    // 3. Test S3 SigV4 HEAD connection
    let DesktopView::RemoteBackupConnectionTested { result: tr } =
        ask(&root, DesktopAction::TestRemoteBackupConnection {}).unwrap()
    else { panic!() };
    assert!(tr.reachable && tr.status_code == Some(200));

    // 4. Scheduled run uploads encrypted backup (1st PUT), unchanged skips, overdue+changed uploads (2nd PUT)
    assert_eq!(root.run_scheduled_remote_backup_if_due(None), ScheduledBackupOutcome::Uploaded);
    assert_eq!(root.run_scheduled_remote_backup_if_due(None), ScheduledBackupOutcome::SkippedNotDue);
    let future_ms = now_ms() + 7 * 3_600_000;
    assert_eq!(root.run_scheduled_remote_backup_if_due(Some(future_ms)), ScheduledBackupOutcome::SkippedUnchanged);
    // Mutate DB -> now overdue + changed triggers 2nd upload!
    ask(&root, DesktopAction::KbCreateNode {
        input: KbCreateNodeInput {
            kind: "topic".into(), title: "触发定时备份变更".into(), summary: "新增数据".into(),
            tags: vec![], aliases: vec![], project_id: None, role: None, identity: None, evidence_ids: vec![],
        },
    }).unwrap();
    assert_eq!(root.run_scheduled_remote_backup_if_due(Some(future_ms)), ScheduledBackupOutcome::Uploaded);

    // 5. ListRemoteBackups via S3 ListObjectsV2 + DownloadRemoteBackup via S3 GET + verify with passphrase!
    let DesktopView::RemoteBackupsListed { items } =
        ask(&root, DesktopAction::ListRemoteBackups {}).unwrap()
    else { panic!() };
    assert_eq!(items.len(), 2);
    let dl_dir = tempfile::tempdir().unwrap();
    let dl_file = dl_dir.path().join("from-s3.mwbackup");
    let DesktopView::RemoteBackupDownloaded { local_path, bytes, sha256, .. } = ask(
        &root,
        DesktopAction::DownloadRemoteBackup {
            remote_path: items[0].remote_path.clone(),
            output_path: dl_file.to_string_lossy().into_owned(),
        },
    )
    .unwrap() else { panic!() };
    assert!(bytes > 64 && sha256.len() == 64);
    let DesktopView::EncryptedBackupVerified { verification } = ask(
        &root,
        DesktopAction::VerifyEncryptedBackup { path: local_path, recovery_key: pass.into() },
    )
    .unwrap() else { panic!() };
    assert!(verification.valid && verification.db_integrity_ok);
    // Shut down mock server cleanly (5 requests served: HEAD, PUT, PUT, LIST, GET; send 1 extra HEAD)
    let _ = ask(&root, DesktopAction::TestRemoteBackupConnection {});
    srv.join().unwrap();
    assert!(sig_log.lock().unwrap().iter().all(|(_, _, a)| a.contains("AWS4-HMAC-SHA256")));
}

#[test]
fn webdav_propfind_list_and_get_download_roundtrip() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stored: Arc<Mutex<Option<(String, Vec<u8>)>>> = Arc::new(Mutex::new(None));
    let st_bg = stored.clone();
    let srv = thread::spawn(move || {
        for _ in 0..3 {
            let Ok((mut s, _)) = listener.accept() else { break };
            let Some((method, target, _hdrs, body)) = read_http_request(&mut s) else { continue };
            if method == "PUT" {
                *st_bg.lock().unwrap() = Some((target, body));
                let _ = s.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            } else if method == "PROPFIND" {
                let (path, len) = st_bg
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|(p, b)| (p.clone(), b.len()))
                    .unwrap();
                let xml = format!(
                    r#"<?xml version="1.0" encoding="utf-8"?><d:multistatus xmlns:d="DAV:"><d:response><d:href>{path}</d:href><d:propstat><d:prop><d:getcontentlength>{len}</d:getcontentlength><d:getlastmodified>Sat, 19 Dec 2026 15:00:00 GMT</d:getlastmodified><d:getetag>"w1"</d:getetag></d:prop></d:propstat></d:response></d:multistatus>"#
                );
                let resp = format!("HTTP/1.1 207 Multi-Status\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{xml}", xml.len());
                let _ = s.write_all(resp.as_bytes());
            } else if method == "GET" {
                let bytes = st_bg.lock().unwrap().as_ref().unwrap().1.clone();
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len());
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(&bytes);
            }
        }
    });

    let profile_dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
    enable_memory(&root);
    ask(
        &root,
        DesktopAction::SaveRemoteBackupConfig {
            enabled: true,
            provider_kind: "webdav".into(),
            endpoint_url: format!("http://127.0.0.1:{}/dav", addr.port()),
            username: Some("bob".into()),
            secret: Some("pass-123".into()),
            clear_secret: None,
            path_prefix: Some("mw".into()),
            region: None,
            bucket: None,
            backup_passphrase: None,
            clear_backup_passphrase: None,
            auto_interval_hours: 0,
        },
    )
    .unwrap();
    let DesktopView::RemoteBackupUploaded { upload } =
        ask(&root, DesktopAction::UploadEncryptedBackupRemote { recovery_key: None }).unwrap()
    else { panic!() };
    let DesktopView::RemoteBackupsListed { items } =
        ask(&root, DesktopAction::ListRemoteBackups {}).unwrap()
    else { panic!() };
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].size_bytes, upload.archive_bytes);
    let dl = tempfile::tempdir().unwrap();
    let out = dl.path().join("dav-dl.mwbackup");
    let DesktopView::RemoteBackupDownloaded { local_path, bytes, .. } = ask(
        &root,
        DesktopAction::DownloadRemoteBackup {
            remote_path: items[0].remote_path.clone(),
            output_path: out.to_string_lossy().into_owned(),
        },
    )
    .unwrap() else { panic!() };
    assert_eq!(bytes, upload.archive_bytes);
    srv.join().unwrap();
    let DesktopView::EncryptedBackupVerified { verification } = ask(
        &root,
        DesktopAction::VerifyEncryptedBackup { path: local_path, recovery_key: upload.recovery_key },
    )
    .unwrap() else { panic!() };
    assert!(verification.valid && verification.db_integrity_ok);
}

#[test]
fn cross_profile_inplace_restore_removes_stale_aead_and_opens_cleanly() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let work_dir = tempfile::tempdir().unwrap();
    let backup_path = work_dir.path().join("profile-a.mwbackup");

    // 1. Create Profile A with a distinct KB node (and NO saved-proofs.aead / backup-remote.aead).
    let (recovery_key, backup_id) = {
        let root_a = DesktopRoot::open(dir_a.path(), None).unwrap();
        enable_memory(&root_a);
        ask(
            &root_a,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "project".into(),
                    title: "跨资料库恢复源节点-ProfileA".into(),
                    summary: "来自资料库A".into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        )
        .unwrap();
        assert!(!dir_a.path().join("saved-proofs.aead").exists());
        let DesktopView::EncryptedBackupCreated { backup } = ask(
            &root_a,
            DesktopAction::CreateEncryptedBackup {
                output_path: backup_path.to_string_lossy().into_owned(),
                recovery_key: None,
            },
        )
        .unwrap() else {
            panic!()
        };
        (backup.recovery_key, backup.backup_id)
    };

    // 2. Create Profile B with its own key + extra saved-proofs.aead & backup-remote.aead sealed under Profile B's key!
    {
        let root_b = DesktopRoot::open(dir_b.path(), None).unwrap();
        enable_memory(&root_b);
        ask(
            &root_b,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "project".into(),
                    title: "目标资料库原节点-ProfileB".into(),
                    summary: "将被覆盖".into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        )
        .unwrap();
        // Seal extra .aead files under Profile B's key that do NOT exist in Profile A's backup.
        root_b
            .profile()
            .protected_document("saved-proofs.aead", "OPS-saved-proofs-v1")
            .unwrap()
            .write(b"{}")
            .unwrap();
        root_b
            .profile()
            .protected_document("backup-remote.aead", "OPS-backup-remote-v1")
            .unwrap()
            .write(b"{}")
            .unwrap();
        fs::write(dir_b.path().join("stale-extra.json"), b"{\"old\":true}").unwrap();
        assert!(dir_b.path().join("saved-proofs.aead").is_file());
        assert!(dir_b.path().join("backup-remote.aead").is_file());

        // Stage in-place restore of Profile A onto Profile B.
        let DesktopView::EncryptedBackupRestored { restore } = ask(
            &root_b,
            DesktopAction::RestoreEncryptedBackup {
                path: backup_path.to_string_lossy().into_owned(),
                recovery_key: recovery_key.clone(),
                target_profile_dir: None,
            },
        )
        .unwrap() else {
            panic!()
        };
        assert!(restore.requires_restart);
        assert!(dir_b.path().join(".pending-restore.json").is_file());
    }

    // 3. Reopen Profile B: startup applier must delete stale Profile B .aead/.json files,
    //    verify Profile A's DB + .aead files under Profile A's key, and open DesktopRoot cleanly!
    let reopened = DesktopRoot::open(dir_b.path(), None)
        .expect("cross-profile in-place restore must open cleanly without stale .aead bricking");
    assert!(!dir_b.path().join(".pending-restore.json").exists());
    assert!(
        !dir_b.path().join("saved-proofs.aead").exists(),
        "stale saved-proofs.aead sealed under Profile B's key must be removed"
    );
    assert!(
        !dir_b.path().join("backup-remote.aead").exists(),
        "stale backup-remote.aead sealed under Profile B's key must be removed"
    );
    assert!(
        !dir_b.path().join("stale-extra.json").exists(),
        "stale extra .json companion must be removed"
    );
    let DesktopView::DbHealth { health } =
        ask(&reopened, DesktopAction::GetDbHealth {}).unwrap()
    else {
        panic!()
    };
    assert!(health.integrity_ok);
    let notice = health.last_restore_notice.expect("expected restore notice");
    assert!(!notice.rolled_back);
    assert_eq!(notice.backup_id, backup_id);

    let DesktopView::KbGraph { snapshot } = ask(
        &reopened,
        DesktopAction::KbListGraph {
            query: KbGraphQuery::default(),
        },
    )
    .unwrap() else {
        panic!()
    };
    assert!(
        snapshot
            .nodes
            .iter()
            .any(|n| n.label == "跨资料库恢复源节点-ProfileA")
    );
    assert!(
        !snapshot
            .nodes
            .iter()
            .any(|n| n.label == "目标资料库原节点-ProfileB")
    );
}

#[test]
fn corrupt_aead_after_swap_triggers_automatic_rollback_and_preserves_original_profile() {
    let profile_dir = tempfile::tempdir().unwrap();
    let work_dir = tempfile::tempdir().unwrap();
    let backup_path = work_dir.path().join("base.mwbackup");
    let (recovery_key, backup_id) = {
        let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
        enable_memory(&root);
        let DesktopView::EncryptedBackupCreated { backup } = ask(
            &root,
            DesktopAction::CreateEncryptedBackup {
                output_path: backup_path.to_string_lossy().into_owned(),
                recovery_key: None,
            },
        )
        .unwrap() else {
            panic!()
        };
        // Mutate profile after backup and seal a valid saved-proofs.aead under the current key.
        ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "project".into(),
                    title: "AEAD校验失败回滚保留节点".into(),
                    summary: "必须回滚保留".into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        )
        .unwrap();
        root.profile()
            .protected_document("saved-proofs.aead", "OPS-saved-proofs-v1")
            .unwrap()
            .write(b"{}")
            .unwrap();
        ask(
            &root,
            DesktopAction::RestoreEncryptedBackup {
                path: backup_path.to_string_lossy().into_owned(),
                recovery_key: backup.recovery_key.clone(),
                target_profile_dir: None,
            },
        )
        .unwrap();
        let pending_dir = profile_dir
            .path()
            .join(format!(".pending-restore-{}", backup.backup_id));
        fs::write(pending_dir.join(".simulate-swap-corrupt-aead"), b"1").unwrap();
        (backup.recovery_key, backup.backup_id)
    };
    let _ = recovery_key;

    let root = DesktopRoot::open(profile_dir.path(), None)
        .expect("rollback after corrupt .aead must recover original profile cleanly");
    assert!(!profile_dir.path().join(".pending-restore.json").exists());
    let DesktopView::DbHealth { health } = ask(&root, DesktopAction::GetDbHealth {}).unwrap() else {
        panic!()
    };
    assert!(health.integrity_ok);
    let notice = health.last_restore_notice.expect("expected rollback notice");
    assert!(notice.rolled_back);
    assert_eq!(notice.backup_id, backup_id);
    // Original valid saved-proofs.aead must be restored intact on rollback.
    assert!(profile_dir.path().join("saved-proofs.aead").is_file());
    let DesktopView::KbGraph { snapshot } = ask(
        &root,
        DesktopAction::KbListGraph {
            query: KbGraphQuery::default(),
        },
    )
    .unwrap() else {
        panic!()
    };
    assert!(
        snapshot
            .nodes
            .iter()
            .any(|n| n.label == "AEAD校验失败回滚保留节点")
    );
}

#[test]
fn blobs_subtree_is_preserved_across_backup_verify_and_both_restore_modes() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let work_dir = tempfile::tempdir().unwrap();
    let backup_path = work_dir.path().join("with-blobs.mwbackup");
    let blob_payload = b"MWBLB01\0synthetic-encrypted-blob-payload-for-backup-roundtrip-2026";

    // 1. Seed Profile A with blobs/ab/test.mwb, export encrypted backup, and verify.
    let recovery_key = {
        let root_a = DesktopRoot::open(dir_a.path(), None).unwrap();
        enable_memory(&root_a);
        let blob_dir = dir_a.path().join("blobs").join("ab");
        fs::create_dir_all(&blob_dir).unwrap();
        fs::write(blob_dir.join("test.mwb"), blob_payload).unwrap();

        let DesktopView::EncryptedBackupCreated { backup } = ask(
            &root_a,
            DesktopAction::CreateEncryptedBackup {
                output_path: backup_path.to_string_lossy().into_owned(),
                recovery_key: None,
            },
        )
        .unwrap() else {
            panic!()
        };

        let DesktopView::EncryptedBackupVerified { verification } = ask(
            &root_a,
            DesktopAction::VerifyEncryptedBackup {
                path: backup.path.clone(),
                recovery_key: backup.recovery_key.clone(),
            },
        )
        .unwrap() else {
            panic!()
        };
        assert!(verification.valid);
        assert!(verification.db_integrity_ok);

        // 2. Restore into a fresh target directory and assert blobs/ab/test.mwb matches byte-for-byte.
        let fresh_target = work_dir.path().join("fresh-restored");
        let DesktopView::EncryptedBackupRestored { restore } = ask(
            &root_a,
            DesktopAction::RestoreEncryptedBackup {
                path: backup.path.clone(),
                recovery_key: backup.recovery_key.clone(),
                target_profile_dir: Some(fresh_target.to_string_lossy().into_owned()),
            },
        )
        .unwrap() else {
            panic!()
        };
        assert!(restore.db_integrity_ok);
        assert!(!restore.requires_restart);
        let restored_blob = fresh_target.join("blobs").join("ab").join("test.mwb");
        assert!(restored_blob.is_file(), "fresh restore must preserve blobs/ab/test.mwb");
        assert_eq!(fs::read(&restored_blob).unwrap(), blob_payload);
        backup.recovery_key
    };

    // 3. Also verify in-place cross-profile restore preserves blobs/ab/test.mwb on restart.
    {
        let root_b = DesktopRoot::open(dir_b.path(), None).unwrap();
        enable_memory(&root_b);
        assert!(!dir_b.path().join("blobs").join("ab").join("test.mwb").exists());
        let DesktopView::EncryptedBackupRestored { restore } = ask(
            &root_b,
            DesktopAction::RestoreEncryptedBackup {
                path: backup_path.to_string_lossy().into_owned(),
                recovery_key,
                target_profile_dir: None,
            },
        )
        .unwrap() else {
            panic!()
        };
        assert!(restore.requires_restart);
    }
    let _reopened_b = DesktopRoot::open(dir_b.path(), None).unwrap();
    let inplace_blob = dir_b.path().join("blobs").join("ab").join("test.mwb");
    assert!(inplace_blob.is_file(), "in-place restore must preserve blobs/ab/test.mwb");
    assert_eq!(fs::read(&inplace_blob).unwrap(), blob_payload);
}

#[test]
fn restore_path_validation_rejects_traversal_reserved_and_key_overwrite_paths() {
    assert!(is_safe_restore_rel_path("main.db"));
    assert!(is_safe_restore_rel_path("blobs/ab/test.mwb"));
    assert!(is_safe_restore_rel_path(
        "primary-activation/op-1/scope-1/blobs/ab/test.mwb"
    ));

    for bad in [
        "../escape.db",
        "blobs/../../escape.mwb",
        "/etc/passwd",
        r"blobs\ab\test.mwb",
        "C:/Windows/win.ini",
        "profile-key.dpapi",
        "profile.lock",
        ".pending-restore.json",
        "blobs/.hidden.mwb",
        "blobs/CON/test.mwb",
        "blobs/ab/nul.mwb",
    ] {
        assert!(
            !is_safe_restore_rel_path(bad),
            "expected unsafe restore path to be rejected: {bad}"
        );
    }
}

#[test]
fn fallback_rollback_snapshot_preserves_sqlite_wal_and_shm_sidecars_across_failed_swap() {
    let profile_dir = tempfile::tempdir().unwrap();
    let work_dir = tempfile::tempdir().unwrap();
    let backup_path = work_dir.path().join("wal-snap.mwbackup");
    let backup_id = {
        let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
        enable_memory(&root);
        let DesktopView::EncryptedBackupCreated { backup } = ask(
            &root,
            DesktopAction::CreateEncryptedBackup {
                output_path: backup_path.to_string_lossy().into_owned(),
                recovery_key: None,
            },
        )
        .unwrap() else {
            panic!()
        };
        ask(
            &root,
            DesktopAction::RestoreEncryptedBackup {
                path: backup_path.to_string_lossy().into_owned(),
                recovery_key: backup.recovery_key,
                target_profile_dir: None,
            },
        )
        .unwrap();
        backup.backup_id
    };

    // Force ensure_rollback_snapshot to take the fallback path (no pre-existing rollback_dir),
    // with SQLite WAL/SHM sidecars present on disk before clear_sqlite_sidecars runs.
    let marker_path = profile_dir.path().join(".pending-restore.json");
    let mut marker: serde_json::Value =
        serde_json::from_slice(&fs::read(&marker_path).unwrap()).unwrap();
    marker["rollback_dir"] = serde_json::json!("");
    fs::write(&marker_path, serde_json::to_vec_pretty(&marker).unwrap()).unwrap();

    let wal_bytes = b"synthetic-wal-sidecar-bytes-for-rollback-check";
    let shm_bytes = b"synthetic-shm-sidecar-bytes-for-rollback-check";
    fs::write(profile_dir.path().join("main.db-wal"), wal_bytes).unwrap();
    fs::write(profile_dir.path().join("main.db-shm"), shm_bytes).unwrap();

    // Trigger post-swap corruption so rollback restores from the fallback snapshot.
    let pending_dir = profile_dir
        .path()
        .join(format!(".pending-restore-{backup_id}"));
    fs::write(pending_dir.join(".simulate-swap-corrupt"), b"1").unwrap();

    scheduler::apply_pending_restore_if_present(profile_dir.path());

    assert!(!marker_path.exists());
    assert_eq!(
        fs::read(profile_dir.path().join("main.db-wal")).unwrap(),
        wal_bytes,
        "rollback must restore main.db-wal saved before clear_sqlite_sidecars"
    );
    assert_eq!(
        fs::read(profile_dir.path().join("main.db-shm")).unwrap(),
        shm_bytes,
        "rollback must restore main.db-shm saved before clear_sqlite_sidecars"
    );
    let notice = scheduler::read_last_restore_notice(profile_dir.path())
        .expect("expected rollback notice");
    assert!(notice.rolled_back);
}

#[test]
fn inplace_restore_rollback_restores_original_blobs_and_removes_foreign_blobs() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let dir_c = tempfile::tempdir().unwrap();
    let work_dir = tempfile::tempdir().unwrap();
    let backup_a_path = work_dir.path().join("profile-a-with-blobs.mwbackup");
    let backup_c_path = work_dir.path().join("profile-c-no-blobs.mwbackup");

    let orig_b_bytes = b"MWBLB01\0profile-b-original-ciphertext-must-survive-rollback";
    let foreign_overwrite_bytes = b"MWBLB01\0profile-a-different-ciphertext-for-aa-orig";
    let foreign_only_bytes = b"MWBLB01\0profile-a-foreign-blob-bb-must-be-cleaned";

    // 1. Seed Profile A with blobs/aa/orig.mwb (different ciphertext) + blobs/bb/foreign.mwb and export backup.
    let (key_a, backup_a_id) = {
        let root_a = DesktopRoot::open(dir_a.path(), None).unwrap();
        enable_memory(&root_a);
        fs::create_dir_all(dir_a.path().join("blobs").join("aa")).unwrap();
        fs::create_dir_all(dir_a.path().join("blobs").join("bb")).unwrap();
        fs::write(
            dir_a.path().join("blobs").join("aa").join("orig.mwb"),
            foreign_overwrite_bytes,
        )
        .unwrap();
        fs::write(
            dir_a.path().join("blobs").join("bb").join("foreign.mwb"),
            foreign_only_bytes,
        )
        .unwrap();
        let DesktopView::EncryptedBackupCreated { backup } = ask(
            &root_a,
            DesktopAction::CreateEncryptedBackup {
                output_path: backup_a_path.to_string_lossy().into_owned(),
                recovery_key: None,
            },
        )
        .unwrap() else {
            panic!()
        };
        (backup.recovery_key, backup.backup_id)
    };

    // 2. Seed Profile B with its own blobs/aa/orig.mwb, stage in-place restore of Profile A,
    //    and inject post-swap corruption so automatic rollback executes.
    {
        let root_b = DesktopRoot::open(dir_b.path(), None).unwrap();
        enable_memory(&root_b);
        fs::create_dir_all(dir_b.path().join("blobs").join("aa")).unwrap();
        fs::write(
            dir_b.path().join("blobs").join("aa").join("orig.mwb"),
            orig_b_bytes,
        )
        .unwrap();

        let DesktopView::EncryptedBackupRestored { restore } = ask(
            &root_b,
            DesktopAction::RestoreEncryptedBackup {
                path: backup_a_path.to_string_lossy().into_owned(),
                recovery_key: key_a.clone(),
                target_profile_dir: None,
            },
        )
        .unwrap() else {
            panic!()
        };
        assert!(restore.requires_restart);

        let pending_dir = dir_b.path().join(format!(".pending-restore-{backup_a_id}"));
        fs::write(pending_dir.join(".simulate-swap-corrupt"), b"1").unwrap();
    }

    // 3. Reopen Profile B: rollback MUST restore exact original blobs/aa/orig.mwb AND remove blobs/bb/foreign.mwb!
    {
        let reopened_b = DesktopRoot::open(dir_b.path(), None)
            .expect("rollback after corrupt swap with blobs must reopen cleanly");
        let DesktopView::DbHealth { health } =
            ask(&reopened_b, DesktopAction::GetDbHealth {}).unwrap()
        else {
            panic!()
        };
        assert!(health.integrity_ok);
        let notice = health.last_restore_notice.expect("expected rollback notice");
        assert!(notice.rolled_back);
        assert_eq!(notice.backup_id, backup_a_id);
        assert_eq!(
            fs::read(dir_b.path().join("blobs").join("aa").join("orig.mwb")).unwrap(),
            orig_b_bytes,
            "rollback must restore Profile B's exact original blobs/aa/orig.mwb"
        );
        assert!(
            !dir_b.path().join("blobs").join("bb").join("foreign.mwb").exists(),
            "rollback must remove foreign blobs/bb/foreign.mwb left by failed swap"
        );
        assert!(
            !dir_b.path().join("blobs").join("bb").exists(),
            "rollback must remove foreign blobs/bb directory left by failed swap"
        );

        // 4. Also exercise ensure_rollback_snapshot fallback path (empty rollback_dir in marker)!
        ask(
            &reopened_b,
            DesktopAction::RestoreEncryptedBackup {
                path: backup_a_path.to_string_lossy().into_owned(),
                recovery_key: key_a,
                target_profile_dir: None,
            },
        )
        .unwrap();
    }
    let marker_path = dir_b.path().join(".pending-restore.json");
    let mut marker: serde_json::Value =
        serde_json::from_slice(&fs::read(&marker_path).unwrap()).unwrap();
    marker["rollback_dir"] = serde_json::json!("");
    fs::write(&marker_path, serde_json::to_vec_pretty(&marker).unwrap()).unwrap();
    let pending_dir = dir_b.path().join(format!(".pending-restore-{backup_a_id}"));
    fs::write(pending_dir.join(".simulate-swap-corrupt"), b"1").unwrap();

    {
        let reopened_b = DesktopRoot::open(dir_b.path(), None)
            .expect("fallback rollback snapshot must preserve blobs and recover cleanly");
        let notice = scheduler::read_last_restore_notice(dir_b.path())
            .expect("expected rollback notice");
        assert!(notice.rolled_back);
        assert_eq!(
            fs::read(dir_b.path().join("blobs").join("aa").join("orig.mwb")).unwrap(),
            orig_b_bytes,
            "fallback ensure_rollback_snapshot must preserve Profile B's original blobs/aa/orig.mwb"
        );
        assert!(
            !dir_b.path().join("blobs").join("bb").join("foreign.mwb").exists(),
            "fallback rollback must remove foreign blobs/bb/foreign.mwb"
        );

        // 5. Finally, verify clean cross-profile restore from Profile C (with NO blobs) removes Profile B's stale blobs!
        let key_c = {
            let root_c = DesktopRoot::open(dir_c.path(), None).unwrap();
            enable_memory(&root_c);
            let DesktopView::EncryptedBackupCreated { backup } = ask(
                &root_c,
                DesktopAction::CreateEncryptedBackup {
                    output_path: backup_c_path.to_string_lossy().into_owned(),
                    recovery_key: None,
                },
            )
            .unwrap() else {
                panic!()
            };
            backup.recovery_key
        };
        ask(
            &reopened_b,
            DesktopAction::RestoreEncryptedBackup {
                path: backup_c_path.to_string_lossy().into_owned(),
                recovery_key: key_c,
                target_profile_dir: None,
            },
        )
        .unwrap();
    }
    let _reopened_clean = DesktopRoot::open(dir_b.path(), None).unwrap();
    let notice = scheduler::read_last_restore_notice(dir_b.path()).expect("expected restore notice");
    assert!(!notice.rolled_back);
    assert!(
        !dir_b.path().join("blobs").join("aa").join("orig.mwb").exists(),
        "successful cross-profile restore without blobs must remove stale foreign-key-encrypted blobs/aa/orig.mwb"
    );
    assert!(
        !dir_b.path().join("blobs").join("aa").exists(),
        "successful cross-profile restore without blobs must remove stale blobs/aa subdir"
    );
    if dir_b.path().join("blobs").is_dir() {
        assert!(
            fs::read_dir(dir_b.path().join("blobs"))
                .unwrap()
                .next()
                .is_none(),
            "blobs/ directory recreated by BlobStore::new must contain zero stale files"
        );
    }
}

#[test]
fn phase4_fast_manifest_verification_rejects_bitrot_and_truncated_download_without_kdf_stall() {
    let profile_dir = tempfile::tempdir().unwrap();
    let work_dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
    enable_memory(&root);

    let backup_path = work_dir.path().join("fast-check.mwbackup");
    let DesktopView::EncryptedBackupCreated { backup } = ask(
        &root,
        DesktopAction::CreateEncryptedBackup {
            output_path: backup_path.to_string_lossy().into_owned(),
            recovery_key: None,
        },
    )
    .unwrap() else {
        panic!()
    };

    // 1. Streaming manifest check verifies valid archive and matches exact SHA-256 & byte length.
    let fast = verify_archive_fast_manifest(&backup_path).unwrap();
    assert!(fast.ciphertext_verified);
    assert_eq!(fast.header.backup_id, backup.backup_id);
    assert_eq!(fast.archive_bytes, backup.archive_bytes);
    assert_eq!(fast.archive_sha256, backup.sha256);

    // 2. Truncated archive fails VerifyEncryptedBackup in milliseconds without running PBKDF2!
    let raw = fs::read(&backup_path).unwrap();
    let trunc_path = work_dir.path().join("truncated.mwbackup");
    fs::write(&trunc_path, &raw[..raw.len() - 7]).unwrap();
    let t0 = std::time::Instant::now();
    let DesktopView::EncryptedBackupVerified { verification } = ask(
        &root,
        DesktopAction::VerifyEncryptedBackup {
            path: trunc_path.to_string_lossy().into_owned(),
            recovery_key: backup.recovery_key.clone(),
        },
    )
    .unwrap() else {
        panic!()
    };
    let elapsed_ms = t0.elapsed().as_millis();
    assert!(!verification.valid);
    assert_eq!(
        verification.error.as_deref(),
        Some("恢复密钥错误或备份文件已损坏")
    );
    assert!(
        elapsed_ms < 500,
        "fast manifest pre-check must reject truncated archive without PBKDF2 stall (took {elapsed_ms}ms)"
    );

    // 3. Truncated remote WebDAV download (starts with valid MWBK0001 magic, cut off mid-payload)
    //    must be rejected BEFORE overwriting the local target path!
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let truncated_payload = raw[..raw.len() / 2].to_vec();
    let srv = thread::spawn(move || {
        if let Ok((mut s, _)) = listener.accept() {
            let _ = read_http_request(&mut s);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                truncated_payload.len()
            );
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(&truncated_payload);
        }
    });
    ask(
        &root,
        DesktopAction::SaveRemoteBackupConfig {
            enabled: true,
            provider_kind: "webdav".into(),
            endpoint_url: format!("http://127.0.0.1:{}/dav", addr.port()),
            username: Some("u".into()),
            secret: Some("p".into()),
            clear_secret: None,
            path_prefix: Some("mw".into()),
            region: None,
            bucket: None,
            backup_passphrase: None,
            clear_backup_passphrase: None,
            auto_interval_hours: 0,
        },
    )
    .unwrap();
    let out_file = work_dir.path().join("must-not-exist.mwbackup");
    let err = ask(
        &root,
        DesktopAction::DownloadRemoteBackup {
            remote_path: "mw/truncated-remote.mwbackup".into(),
            output_path: out_file.to_string_lossy().into_owned(),
        },
    )
    .unwrap_err();
    srv.join().unwrap();
    assert_eq!(err.code, "backup_invalid");
    assert!(
        !out_file.exists(),
        "truncated remote download must NEVER commit to destination path"
    );
}

#[test]
fn phase4_local_backup_and_rollback_rotation_preserves_newest_and_active_pending_restore() {
    use memoweave_storage::backup_crypto::generate_recovery_key;

    let backup_dir = tempfile::tempdir().unwrap();
    let key = generate_recovery_key();
    let sample_files = vec![
        BundleFile {
            rel_path: "_meta/backup-manifest.json".into(),
            bytes: br#"{"schema_version":1}"#.to_vec(),
        },
        BundleFile {
            rel_path: "main.db".into(),
            bytes: vec![0x42u8; 48 * 1024],
        },
    ];

    // Write 5 valid backups with strictly increasing created_at_ms timestamps.
    for idx in 1..=5i64 {
        let p = backup_dir.path().join(format!("snap-{idx}.mwbackup"));
        write_encrypted_archive(
            &p,
            &format!("bk-{idx}"),
            1_766_600_000_000 + idx * 10_000,
            "0.2.0",
            &key,
            &sample_files,
        )
        .unwrap();
    }
    // Add 2 corrupt/truncated `.mwbackup` files + 1 stale `.dl-tmp` temp file.
    fs::write(backup_dir.path().join("corrupt-trunc.mwbackup"), b"MWBK0001\0\0\0\x10bad").unwrap();
    fs::write(backup_dir.path().join("corrupt-junk.mwbackup"), b"not-a-backup").unwrap();
    fs::write(backup_dir.path().join(".orphan.dl-tmp"), b"stale-download-temp").unwrap();

    // Rotate keeping newest 3 valid backups with generous byte budget:
    // corrupt files MUST NOT displace healthy backups!
    let report = scheduler::rotate_local_backups_with_ages(
        backup_dir.path(),
        3,
        100 * 1024 * 1024,
        std::time::Duration::ZERO,
        std::time::Duration::ZERO,
    );
    assert_eq!(report.kept, 3);
    assert_eq!(report.removed, 2);
    assert_eq!(report.corrupt_removed, 2);
    assert_eq!(report.temp_removed, 1);
    assert!(report.reclaimed_bytes > 0);
    assert!(!backup_dir.path().join("snap-1.mwbackup").exists());
    assert!(!backup_dir.path().join("snap-2.mwbackup").exists());
    assert!(backup_dir.path().join("snap-3.mwbackup").is_file());
    assert!(backup_dir.path().join("snap-4.mwbackup").is_file());
    assert!(backup_dir.path().join("snap-5.mwbackup").is_file());
    assert!(!backup_dir.path().join("corrupt-trunc.mwbackup").exists());
    assert!(!backup_dir.path().join("corrupt-junk.mwbackup").exists());
    assert!(!backup_dir.path().join(".orphan.dl-tmp").exists());

    // Even when max_total_bytes = 1 byte, rotation MUST ALWAYS preserve the single newest valid backup!
    let tiny_budget = scheduler::rotate_local_backups_with_ages(
        backup_dir.path(),
        3,
        1,
        std::time::Duration::ZERO,
        std::time::Duration::ZERO,
    );
    assert_eq!(tiny_budget.kept, 1);
    assert_eq!(tiny_budget.removed, 2);
    assert!(backup_dir.path().join("snap-5.mwbackup").is_file());

    // Verify rollback snapshot pruning protects `.pending-restore.json`'s active rollback_dir!
    let profile_dir = tempfile::tempdir().unwrap();
    for ts in [1000i64, 2000, 3000, 4000, 5000] {
        let rb = profile_dir.path().join(format!(".pre-restore-{ts}"));
        fs::create_dir_all(&rb).unwrap();
        fs::write(rb.join("main.db"), vec![0x11u8; 4096]).unwrap();
    }
    fs::write(profile_dir.path().join(".main.db.restore-tmp"), b"orphan-tmp").unwrap();
    // Mark the OLDEST rollback `.pre-restore-1000` as actively referenced by `.pending-restore.json`.
    fs::write(
        profile_dir.path().join(".pending-restore.json"),
        serde_json::to_vec(&serde_json::json!({
            "backup_id": "bk-pending",
            "staged_dir": ".pending-restore-bk-pending",
            "rollback_dir": ".pre-restore-1000"
        }))
        .unwrap(),
    )
    .unwrap();

    let rb_report = scheduler::prune_old_rollback_snapshots_with_temp_age(
        profile_dir.path(),
        2,
        std::time::Duration::ZERO,
    );
    assert_eq!(rb_report.kept, 2);
    assert_eq!(rb_report.removed, 3);
    assert_eq!(rb_report.temp_removed, 1);
    assert!(
        profile_dir.path().join(".pre-restore-1000").is_dir(),
        "rollback dir referenced by .pending-restore.json MUST NEVER be pruned"
    );
    assert!(
        profile_dir.path().join(".pre-restore-5000").is_dir(),
        "newest unprotected rollback dir must be kept"
    );
    assert!(!profile_dir.path().join(".pre-restore-2000").exists());
    assert!(!profile_dir.path().join(".pre-restore-3000").exists());
    assert!(!profile_dir.path().join(".pre-restore-4000").exists());
    assert!(!profile_dir.path().join(".main.db.restore-tmp").exists());
}

#[test]
fn phase4_scheduled_remote_backup_rotation_prunes_excess_oldest_snapshots_concurrent_with_kb_writes() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _ = listener.set_nonblocking(true);
    let addr = listener.local_addr().unwrap();
    let stop_srv = Arc::new(AtomicBool::new(false));
    let stop_bg = stop_srv.clone();
    let store: Arc<Mutex<std::collections::BTreeMap<String, (Vec<u8>, String)>>> =
        Arc::new(Mutex::new(Default::default()));
    let deleted_paths: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let store_bg = store.clone();
    let deleted_bg = deleted_paths.clone();

    // Seed 3 pre-existing older remote backups with older HTTP Last-Modified dates.
    {
        let mut guard = store.lock().unwrap();
        guard.insert(
            "/dav/mw/old-1.mwbackup".into(),
            (b"MWBK0001old1".to_vec(), "Mon, 14 Dec 2026 10:00:00 GMT".into()),
        );
        guard.insert(
            "/dav/mw/old-2.mwbackup".into(),
            (b"MWBK0001old2".to_vec(), "Tue, 15 Dec 2026 10:00:00 GMT".into()),
        );
        guard.insert(
            "/dav/mw/old-3.mwbackup".into(),
            (b"MWBK0001old3".to_vec(), "Wed, 16 Dec 2026 10:00:00 GMT".into()),
        );
    }

    let srv = thread::spawn(move || {
        let mut upload_seq = 0usize;
        while !stop_bg.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((mut s, _)) => {
                    let _ = s.set_nonblocking(false);
                    let Some((method, target, _hdrs, body)) = read_http_request(&mut s) else {
                        continue;
                    };
                    if method == "PUT" {
                        upload_seq += 1;
                        let day = 17 + upload_seq;
                        let lm = format!("Thu, {day:02} Dec 2026 10:00:00 GMT");
                        store_bg.lock().unwrap().insert(target, (body, lm));
                        let _ = s.write_all(
                            b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                    } else if method == "PROPFIND" {
                        let mut xml = String::from(
                            r#"<?xml version="1.0" encoding="utf-8"?><d:multistatus xmlns:d="DAV:">"#,
                        );
                        for (path, (bytes, lm)) in store_bg.lock().unwrap().iter() {
                            xml.push_str(&format!(
                                r#"<d:response><d:href>{path}</d:href><d:propstat><d:prop><d:getcontentlength>{}</d:getcontentlength><d:getlastmodified>{lm}</d:getlastmodified><d:getetag>"t"</d:getetag></d:prop></d:propstat></d:response>"#,
                                bytes.len()
                            ));
                        }
                        xml.push_str("</d:multistatus>");
                        let resp = format!(
                            "HTTP/1.1 207 Multi-Status\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{xml}",
                            xml.len()
                        );
                        let _ = s.write_all(resp.as_bytes());
                    } else if method == "DELETE" {
                        store_bg.lock().unwrap().remove(&target);
                        deleted_bg.lock().unwrap().push(target);
                        let _ = s.write_all(
                            b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                    } else {
                        let _ = s.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    let profile_dir = tempfile::tempdir().unwrap();
    let root = Arc::new(DesktopRoot::open(profile_dir.path(), None).unwrap());
    enable_memory(&root);
    ask(
        &root,
        DesktopAction::SaveRemoteBackupConfig {
            enabled: true,
            provider_kind: "webdav".into(),
            endpoint_url: format!("http://127.0.0.1:{}/dav", addr.port()),
            username: Some("sync-user".into()),
            secret: Some("sync-secret".into()),
            clear_secret: None,
            path_prefix: Some("mw".into()),
            region: None,
            bucket: None,
            backup_passphrase: Some("Phase4-Rotation-Passphrase-2026!".into()),
            clear_backup_passphrase: None,
            auto_interval_hours: 1,
        },
    )
    .unwrap();

    // Concurrently run interactive KB writes & graph queries while the scheduled backup
    // + remote retention rotation (keep_latest = 2) executes in the background!
    let root_bg = root.clone();
    let writer_handle = thread::spawn(move || {
        let mut max_op_ms = 0u128;
        for i in 0..8 {
            let t0 = std::time::Instant::now();
            ask(
                &root_bg,
                DesktopAction::KbCreateNode {
                    input: KbCreateNodeInput {
                        kind: "topic".into(),
                        title: format!("并发交互节点-{i}"),
                        summary: "验证备份轮转期间不阻塞交互写入".into(),
                        tags: vec!["并发验证".into()],
                        aliases: vec![],
                        project_id: None,
                        role: None,
                        identity: None,
                        evidence_ids: vec![],
                    },
                },
            )
            .unwrap();
            let _ = ask(
                &root_bg,
                DesktopAction::KbListGraph {
                    query: KbGraphQuery::default(),
                },
            )
            .unwrap();
            max_op_ms = max_op_ms.max(t0.elapsed().as_millis());
        }
        max_op_ms
    });

    // Scheduled upload with keep_latest = 2: 3 old + 1 new = 4 -> MUST prune oldest 2!
    let outcome = root.run_scheduled_remote_backup_with_retention(None, 2);
    assert_eq!(outcome, ScheduledBackupOutcome::Uploaded);
    let max_ui_ms = writer_handle.join().unwrap();
    assert!(
        max_ui_ms < 5_000,
        "interactive KB writes must never stall during scheduled backup + rotation (max={max_ui_ms}ms)"
    );

    stop_srv.store(true, Ordering::Release);
    srv.join().unwrap();

    let remaining = store.lock().unwrap();
    assert_eq!(
        remaining.len(),
        2,
        "remote retention keep_latest=2 must leave exactly 2 newest snapshots (got {:?})",
        remaining.keys().collect::<Vec<_>>()
    );
    assert!(
        remaining.contains_key("/dav/mw/old-3.mwbackup"),
        "newest pre-existing backup old-3 should remain alongside the freshly uploaded backup"
    );
    let deleted = deleted_paths.lock().unwrap();
    assert!(deleted.contains(&"/dav/mw/old-1.mwbackup".to_owned()));
    assert!(deleted.contains(&"/dav/mw/old-2.mwbackup".to_owned()));
}

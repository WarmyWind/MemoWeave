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
        for _ in 0..6 {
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

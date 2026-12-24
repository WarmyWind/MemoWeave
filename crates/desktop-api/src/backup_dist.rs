//! DTOs for Track 4A (Encrypted Backup/Recovery, SQLite Health, E2EE Remote Backup)
//! and Track 4B (Runtime Distribution & Component Hydration).
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptedBackupReceipt {
    pub path: String,
    pub backup_id: String,
    pub recovery_key: String,
    pub key_fingerprint: String,
    pub created_at_ms: i64,
    pub file_count: u32,
    pub archive_bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptedBackupVerification {
    pub valid: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    pub file_count: u32,
    pub total_bytes: u64,
    pub db_integrity_ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptedBackupRestoreResult {
    pub restored_dir: String,
    pub backup_id: String,
    pub file_count: u32,
    pub db_integrity_ok: bool,
    pub requires_restart: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreNotice {
    pub backup_id: String,
    pub restored_at_ms: i64,
    pub rolled_back: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbHealthStatus {
    pub db_bytes: u64,
    pub wal_bytes: u64,
    pub shm_bytes: u64,
    pub page_count: u64,
    pub freelist_pages: u64,
    pub integrity_ok: bool,
    pub integrity_message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_check_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_checkpoint_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_backup_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_restore_notice: Option<RestoreNotice>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbMaintenanceResult {
    pub before_wal_bytes: u64,
    pub after_wal_bytes: u64,
    pub before_db_bytes: u64,
    pub after_db_bytes: u64,
    pub wal_bytes: u64,
    pub db_bytes: u64,
    pub integrity_ok: bool,
    pub integrity_message: String,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteBackupConfig {
    pub enabled: bool,
    pub provider_kind: String,
    pub endpoint_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bucket: Option<String>,
    pub auto_interval_hours: u32,
    pub has_secret: bool,
    #[serde(default)]
    pub has_backup_passphrase: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_upload_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_upload_backup_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteBackupItem {
    pub name: String,
    pub remote_path: String,
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteBackupTestResult {
    pub reachable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_code: Option<u16>,
    pub endpoint_url: String,
    pub latency_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteBackupUploadResult {
    pub backup_id: String,
    pub recovery_key: String,
    pub key_fingerprint: String,
    pub remote_url: String,
    pub archive_bytes: u64,
    pub uploaded_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeComponentStatus {
    pub id: String,
    pub label: String,
    pub version: String,
    pub installed: bool,
    pub verified: bool,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url_template: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_path: Option<String>,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeDistributionStatus {
    pub app_version: String,
    pub distribution_mode: String,
    #[serde(default)]
    pub needs_hydration: bool,
    pub updater_configured: bool,
    pub update_channel: String,
    pub runtimes_dir: String,
    pub components: Vec<RuntimeComponentStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeHydrationProgress {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component_id: Option<String>,
    /// `"idle" | "downloading" | "verifying" | "extracting" | "done" | "cancelled" | "error"`.
    pub state: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl Default for RuntimeHydrationProgress {
    fn default() -> Self {
        Self {
            component_id: None,
            state: "idle".into(),
            downloaded_bytes: 0,
            total_bytes: 0,
            percent: 0,
            detail: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppUpdateCheckResult {
    pub current_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub signature_verified: bool,
    pub updater_configured: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pub_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror_node_label: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppUpdateInstallResult {
    pub installer_path: String,
    pub sha256: String,
    pub launched: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror_node_label: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadMirrorNodeStatus {
    pub id: String,
    pub label: String,
    pub region: String,
    pub kind: String,
    pub prefix: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reachable: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadMirrorStatus {
    /// `"auto" | "direct" | "node:<id>" | "custom"`.
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_prefix: Option<String>,
    pub active_node_id: String,
    pub active_node_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_latency_ms: Option<u64>,
    pub china_hint: bool,
    pub mirrors_source: String,
    pub nodes: Vec<DownloadMirrorNodeStatus>,
}

#[cfg(test)]
mod tests {
    use crate::*;
    use memoweave_domain::RunId;

    struct DummyCore;
    impl DesktopCore for DummyCore {
        fn handle(&self, _request: &IpcRequest) -> Result<DesktopView, UiError> {
            Ok(DesktopView::ExternalUrlOpened { opened: true })
        }
    }

    fn send(action: DesktopAction) -> Result<DesktopView, UiError> {
        dispatch(
            &DummyCore,
            "main",
            "http://tauri.localhost",
            &IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action,
            },
        )
    }

    #[test]
    fn backup_and_distribution_actions_serialize_and_validate_in_dispatch() {
        let req = serde_json::json!({
            "schema_version": 1,
            "request_id": RunId::new(),
            "action": {
                "kind": "create_encrypted_backup",
                "output_path": "D:\\tmp\\snap.mwbackup"
            }
        });
        let parsed: IpcRequest = serde_json::from_value(req).unwrap();
        assert!(dispatch(&DummyCore, "main", "http://tauri.localhost", &parsed).is_ok());

        // Rejects empty output_path
        assert_eq!(
            send(DesktopAction::CreateEncryptedBackup {
                output_path: "   ".into(),
                recovery_key: None,
            })
            .unwrap_err()
            .code,
            "invalid_request"
        );
        // Rejects unsupported remote backup provider_kind
        assert_eq!(
            send(DesktopAction::SaveRemoteBackupConfig {
                enabled: true,
                provider_kind: "ftp".into(),
                endpoint_url: "https://example.com/dav".into(),
                username: None,
                secret: None,
                clear_secret: None,
                path_prefix: None,
                region: None,
                bucket: None,
                backup_passphrase: None,
                clear_backup_passphrase: None,
                auto_interval_hours: 24,
            })
            .unwrap_err()
            .code,
            "invalid_request"
        );
        assert!(send(DesktopAction::DismissRestoreNotice {}).is_ok());
        assert!(send(DesktopAction::ListRemoteBackups {}).is_ok());
        assert_eq!(
            send(DesktopAction::DownloadRemoteBackup {
                remote_path: "../evil.mwbackup".into(),
                output_path: "D:\\tmp\\a.mwbackup".into(),
            })
            .unwrap_err()
            .code,
            "invalid_request"
        );
        assert!(send(DesktopAction::DownloadRemoteBackup {
            remote_path: "backups/snap.mwbackup".into(),
            output_path: "D:\\tmp\\a.mwbackup".into(),
        })
        .is_ok());
        // Rejects unknown component_id and bad SHA-256 hex in HydrateRuntimeComponent
        assert_eq!(
            send(DesktopAction::HydrateRuntimeComponent {
                component_id: "evil-runtime".into(),
                archive_path: "D:\\a.zip".into(),
                expected_sha256: "a".repeat(64),
            })
            .unwrap_err()
            .code,
            "invalid_request"
        );
        assert_eq!(
            send(DesktopAction::HydrateRuntimeComponent {
                component_id: "pi-runtime".into(),
                archive_path: "D:\\a.zip".into(),
                expected_sha256: "not-a-sha256".into(),
            })
            .unwrap_err()
            .code,
            "invalid_request"
        );
        assert!(send(DesktopAction::HydrateRuntimeComponent {
            component_id: "pi-runtime".into(),
            archive_path: "D:\\a.zip".into(),
            expected_sha256: "a".repeat(64),
        })
        .is_ok());
        assert!(send(DesktopAction::GetRuntimeHydrationProgress {}).is_ok());
        assert!(send(DesktopAction::CancelRuntimeHydration {}).is_ok());
        assert!(send(DesktopAction::DownloadAndHydrateRuntimeComponent {
            component_id: "local-runtime".into(),
            download_url: "https://example.com/local.zip".into(),
            expected_sha256: "b".repeat(64),
        })
        .is_ok());
        assert!(send(DesktopAction::CheckAppUpdate { feed_url: None }).is_ok());
        assert!(send(DesktopAction::DownloadAndInstallUpdate {
            download_url: "https://example.com/setup.exe".into(),
            expected_sha256: "c".repeat(64),
            launch_installer: Some(false),
        })
        .is_ok());
        assert!(send(DesktopAction::GetDownloadMirrorStatus { probe_now: Some(false) }).is_ok());
        assert!(send(DesktopAction::SaveDownloadMirrorConfig {
            mode: "auto".into(),
            custom_prefix: None,
            probe_now: Some(false),
        })
        .is_ok());
        assert_eq!(
            send(DesktopAction::SaveDownloadMirrorConfig {
                mode: "custom".into(),
                custom_prefix: Some("http://evil.example.com/".into()),
                probe_now: Some(false),
            })
            .unwrap_err()
            .code,
            "invalid_request"
        );
        assert_eq!(
            crate::SystemErgonomicsSettings::default().quick_search_shortcut,
            "Ctrl+Shift+Space"
        );
        assert_eq!(
            crate::SystemErgonomicsSettings::default().close_behavior,
            crate::WindowCloseBehavior::Ask
        );
        assert!(send(DesktopAction::GetSystemErgonomics {}).is_ok());
        assert!(send(DesktopAction::SaveSystemErgonomics {
            launch_at_login: false,
            shortcuts_enabled: true,
            quick_search_shortcut: "Ctrl+Shift+Space".into(),
            toggle_perception_shortcut: "Ctrl+Shift+M".into(),
            post_meeting_summary_enabled: true,
            close_behavior: Some(crate::WindowCloseBehavior::MinimizeToTray),
        })
        .is_ok());
        assert!(send(DesktopAction::ListPostMeetingSummaries {}).is_ok());
        assert!(send(DesktopAction::DismissPostMeetingSummary { id: "pms-1".into() }).is_ok());
        assert!(send(DesktopAction::MaterializePostMeetingSummary {
            id: "pms-1".into(),
            create_graph_node: Some(true),
        })
        .is_ok());
        assert!(send(DesktopAction::RefinePostMeetingSummary { id: "pms-1".into() }).is_ok());
        assert_eq!(
            send(DesktopAction::MaterializePostMeetingSummary {
                id: "   ".into(),
                create_graph_node: None,
            })
            .unwrap_err()
            .code,
            "invalid_request"
        );
        assert_eq!(
            send(DesktopAction::RefinePostMeetingSummary { id: "".into() })
                .unwrap_err()
                .code,
            "invalid_request"
        );
    }
}

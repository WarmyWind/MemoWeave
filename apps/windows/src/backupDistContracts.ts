export interface EncryptedBackupReceipt {
  path: string;
  backup_id: string;
  recovery_key: string;
  key_fingerprint: string;
  created_at_ms: number;
  file_count: number;
  archive_bytes: number;
  sha256: string;
}

export interface EncryptedBackupVerification {
  valid: boolean;
  backup_id?: string | null;
  created_at_ms?: number | null;
  app_version?: string | null;
  file_count: number;
  total_bytes: number;
  db_integrity_ok: boolean;
  error?: string | null;
}

export interface EncryptedBackupRestoreResult {
  restored_dir: string;
  backup_id: string;
  file_count: number;
  db_integrity_ok: boolean;
  requires_restart: boolean;
}

export interface RestoreNotice {
  backup_id: string;
  restored_at_ms: number;
  rolled_back: boolean;
  message: string;
}

export interface DbHealthStatus {
  db_bytes: number;
  wal_bytes: number;
  shm_bytes: number;
  page_count: number;
  freelist_pages: number;
  integrity_ok: boolean;
  integrity_message: string;
  last_check_ms?: number | null;
  last_checkpoint_ms?: number | null;
  last_backup_ms?: number | null;
  last_restore_notice?: RestoreNotice | null;
}

export interface DbMaintenanceResult {
  before_wal_bytes: number;
  after_wal_bytes: number;
  before_db_bytes: number;
  after_db_bytes: number;
  wal_bytes: number;
  db_bytes: number;
  integrity_ok: boolean;
  integrity_message: string;
  summary: string;
}

export type RemoteBackupProviderKind = 'webdav' | 's3_compatible';

export interface RemoteBackupConfig {
  enabled: boolean;
  provider_kind: RemoteBackupProviderKind | string;
  endpoint_url: string;
  username?: string | null;
  path_prefix?: string | null;
  region?: string | null;
  bucket?: string | null;
  auto_interval_hours: number;
  has_secret: boolean;
  has_backup_passphrase: boolean;
  last_upload_ms?: number | null;
  last_upload_backup_id?: string | null;
  last_error?: string | null;
}

export interface RemoteBackupItem {
  name: string;
  remote_path: string;
  size_bytes: number;
  modified_at?: string | null;
  etag?: string | null;
}

export interface RemoteBackupDownloadResult {
  local_path: string;
  remote_path: string;
  bytes: number;
  sha256: string;
}

export interface RemoteBackupTestResult {
  reachable: boolean;
  status_code?: number | null;
  endpoint_url: string;
  latency_ms: number;
  error?: string | null;
}

export interface RemoteBackupUploadResult {
  backup_id: string;
  recovery_key: string;
  key_fingerprint: string;
  remote_url: string;
  archive_bytes: number;
  uploaded_at_ms: number;
}

export type RuntimeComponentId = 'local-runtime' | 'pi-runtime';

export interface RuntimeComponentStatus {
  id: string;
  label: string;
  version: string;
  installed: boolean;
  verified: boolean;
  bytes: number;
  sha256?: string | null;
  url_template?: string | null;
  install_path?: string | null;
  detail: string;
}

export interface RuntimeDistributionStatus {
  app_version: string;
  distribution_mode: 'bundled' | 'slim' | string;
  needs_hydration?: boolean;
  updater_configured: boolean;
  update_channel: string;
  runtimes_dir: string;
  components: RuntimeComponentStatus[];
}

export type RuntimeHydrationState =
  | 'idle'
  | 'downloading'
  | 'verifying'
  | 'extracting'
  | 'done'
  | 'cancelled'
  | 'error';

export interface RuntimeHydrationProgress {
  component_id?: string | null;
  state: RuntimeHydrationState | string;
  downloaded_bytes: number;
  total_bytes: number;
  percent: number;
  detail?: string | null;
}

export interface AppUpdateCheckResult {
  current_version: string;
  latest_version?: string | null;
  update_available: boolean;
  signature_verified: boolean;
  updater_configured: boolean;
  pub_date?: string | null;
  release_notes?: string | null;
  download_url?: string | null;
  sha256?: string | null;
  mirror_node_label?: string | null;
  message: string;
}

export interface AppUpdateInstallResult {
  installer_path: string;
  sha256: string;
  launched: boolean;
  mirror_node_label?: string | null;
  message: string;
}

export interface DownloadMirrorNodeStatus {
  id: string;
  label: string;
  region: string;
  kind: string;
  prefix: string;
  latency_ms?: number | null;
  reachable?: boolean | null;
}

export interface DownloadMirrorStatus {
  mode: string;
  custom_prefix?: string | null;
  active_node_id: string;
  active_node_label: string;
  active_latency_ms?: number | null;
  china_hint: boolean;
  mirrors_source: string;
  nodes: DownloadMirrorNodeStatus[];
}

export type BackupDistAction =
  | { kind: 'create_encrypted_backup'; output_path: string; recovery_key?: string }
  | { kind: 'verify_encrypted_backup'; path: string; recovery_key: string }
  | { kind: 'restore_encrypted_backup'; path: string; recovery_key: string; target_profile_dir?: string }
  | { kind: 'get_db_health' }
  | { kind: 'dismiss_restore_notice' }
  | { kind: 'run_db_maintenance' }
  | { kind: 'get_remote_backup_config' }
  | {
      kind: 'save_remote_backup_config';
      enabled: boolean;
      provider_kind: RemoteBackupProviderKind;
      endpoint_url: string;
      username?: string;
      secret?: string;
      clear_secret?: boolean;
      path_prefix?: string;
      region?: string;
      bucket?: string;
      backup_passphrase?: string;
      clear_backup_passphrase?: boolean;
      auto_interval_hours: number;
    }
  | { kind: 'test_remote_backup_connection' }
  | { kind: 'upload_encrypted_backup_remote'; recovery_key?: string }
  | { kind: 'list_remote_backups' }
  | { kind: 'download_remote_backup'; remote_path: string; output_path: string }
  | { kind: 'get_runtime_distribution_status' }
  | {
      kind: 'hydrate_runtime_component';
      component_id: RuntimeComponentId;
      archive_path: string;
      expected_sha256: string;
    }
  | {
      kind: 'download_and_hydrate_runtime_component';
      component_id: RuntimeComponentId;
      download_url: string;
      expected_sha256: string;
    }
  | { kind: 'get_runtime_hydration_progress' }
  | { kind: 'cancel_runtime_hydration' }
  | { kind: 'check_app_update'; feed_url?: string }
  | {
      kind: 'download_and_install_update';
      download_url: string;
      expected_sha256: string;
      launch_installer?: boolean;
    }
  | { kind: 'get_download_mirror_status'; probe_now?: boolean }
  | {
      kind: 'save_download_mirror_config';
      mode: string;
      custom_prefix?: string;
      probe_now?: boolean;
    }
  | {
      kind: 'open_local_source_file';
      path: string;
      reveal_only?: boolean;
    };

export interface LocalSourceFileOpenResult {
  opened: boolean;
  resolved_path: string;
  from_archive: boolean;
  message: string;
}

export type BackupDistView =
  | { kind: 'encrypted_backup_created'; backup: EncryptedBackupReceipt }
  | { kind: 'encrypted_backup_verified'; verification: EncryptedBackupVerification }
  | { kind: 'encrypted_backup_restored'; restore: EncryptedBackupRestoreResult }
  | { kind: 'db_health'; health: DbHealthStatus }
  | { kind: 'restore_notice_dismissed'; dismissed: boolean }
  | { kind: 'db_maintenance_completed'; result: DbMaintenanceResult }
  | { kind: 'remote_backup_config'; config: RemoteBackupConfig }
  | { kind: 'remote_backup_connection_tested'; result: RemoteBackupTestResult }
  | { kind: 'remote_backup_uploaded'; upload: RemoteBackupUploadResult }
  | { kind: 'remote_backups_listed'; items: RemoteBackupItem[] }
  | {
      kind: 'remote_backup_downloaded';
      local_path: string;
      remote_path: string;
      bytes: number;
      sha256: string;
    }
  | { kind: 'runtime_distribution_status'; status: RuntimeDistributionStatus }
  | { kind: 'runtime_component_hydrated'; component: RuntimeComponentStatus }
  | { kind: 'runtime_hydration_progress'; progress: RuntimeHydrationProgress }
  | { kind: 'app_update_checked'; result: AppUpdateCheckResult }
  | { kind: 'app_update_installed'; result: AppUpdateInstallResult }
  | { kind: 'download_mirror_status'; status: DownloadMirrorStatus }
  | {
      kind: 'local_source_file_opened';
      opened: boolean;
      resolved_path: string;
      from_archive: boolean;
      message: string;
    };

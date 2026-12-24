import type {
  BackupDistView,
  RemoteBackupProviderKind,
  RuntimeComponentId,
} from '../backupDistContracts';
import { BridgeError, rawInvokeRequest } from './invoke';

export * from '../backupDistContracts';

export async function createEncryptedBackup(input: { output_path: string; recovery_key?: string }) {
  const v = await rawInvokeRequest<BackupDistView>({ kind: 'create_encrypted_backup', ...input });
  if (v.kind !== 'encrypted_backup_created') throw new BridgeError('unexpected_view', '生成加密备份失败。');
  return v.backup;
}
export async function verifyEncryptedBackup(input: { path: string; recovery_key: string }) {
  const v = await rawInvokeRequest<BackupDistView>({ kind: 'verify_encrypted_backup', ...input });
  if (v.kind !== 'encrypted_backup_verified') throw new BridgeError('unexpected_view', '校验加密备份失败。');
  return v.verification;
}
export async function restoreEncryptedBackup(input: {
  path: string;
  recovery_key: string;
  target_profile_dir?: string;
}) {
  const v = await rawInvokeRequest<BackupDistView>({ kind: 'restore_encrypted_backup', ...input });
  if (v.kind !== 'encrypted_backup_restored') throw new BridgeError('unexpected_view', '恢复加密备份失败。');
  return v.restore;
}
export async function getDbHealth() {
  const v = await rawInvokeRequest<BackupDistView>({ kind: 'get_db_health' });
  if (v.kind !== 'db_health') throw new BridgeError('unexpected_view', '无法读取数据库健康状态。');
  return v.health;
}
export async function dismissRestoreNotice() {
  const v = await rawInvokeRequest<BackupDistView>({ kind: 'dismiss_restore_notice' });
  if (v.kind !== 'restore_notice_dismissed') throw new BridgeError('unexpected_view', '确认恢复提示失败。');
  return v.dismissed;
}
export async function runDbMaintenance() {
  const v = await rawInvokeRequest<BackupDistView>({ kind: 'run_db_maintenance' });
  if (v.kind !== 'db_maintenance_completed') throw new BridgeError('unexpected_view', '执行数据库维护失败。');
  return v.result;
}
export async function getRemoteBackupConfig() {
  const v = await rawInvokeRequest<BackupDistView>({ kind: 'get_remote_backup_config' });
  if (v.kind !== 'remote_backup_config') throw new BridgeError('unexpected_view', '无法读取远程备份配置。');
  return v.config;
}
export async function saveRemoteBackupConfig(input: {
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
}) {
  const v = await rawInvokeRequest<BackupDistView>({ kind: 'save_remote_backup_config', ...input });
  if (v.kind !== 'remote_backup_config') throw new BridgeError('unexpected_view', '保存远程备份配置失败。');
  return v.config;
}

export async function testRemoteBackupConnection() {
  const v = await rawInvokeRequest<BackupDistView>({ kind: 'test_remote_backup_connection' });
  if (v.kind !== 'remote_backup_connection_tested') throw new BridgeError('unexpected_view', '远程备份连接测试失败。');
  return v.result;
}
export async function uploadEncryptedBackupRemote(recovery_key?: string) {
  const v = await rawInvokeRequest<BackupDistView>({ kind: 'upload_encrypted_backup_remote', recovery_key });
  if (v.kind !== 'remote_backup_uploaded') throw new BridgeError('unexpected_view', '上传远程加密备份失败。');
  return v.upload;
}
export async function listRemoteBackups() {
  const v = await rawInvokeRequest<BackupDistView>({ kind: 'list_remote_backups' });
  if (v.kind !== 'remote_backups_listed') throw new BridgeError('unexpected_view', '获取云端备份列表失败。');
  return v.items;
}
export async function downloadRemoteBackup(remotePath: string, outputPath: string) {
  const v = await rawInvokeRequest<BackupDistView>({
    kind: 'download_remote_backup',
    remote_path: remotePath,
    output_path: outputPath,
  });
  if (v.kind !== 'remote_backup_downloaded') throw new BridgeError('unexpected_view', '下载云端加密备份失败。');
  return {
    local_path: v.local_path,
    remote_path: v.remote_path,
    bytes: v.bytes,
    sha256: v.sha256,
  };
}
export async function getRuntimeDistributionStatus() {
  const v = await rawInvokeRequest<BackupDistView>({ kind: 'get_runtime_distribution_status' });
  if (v.kind !== 'runtime_distribution_status') throw new BridgeError('unexpected_view', '无法读取运行组件状态。');
  return v.status;
}
export async function hydrateRuntimeComponent(input: {
  component_id: RuntimeComponentId;
  archive_path: string;
  expected_sha256: string;
}) {
  const v = await rawInvokeRequest<BackupDistView>({ kind: 'hydrate_runtime_component', ...input });
  if (v.kind !== 'runtime_component_hydrated') throw new BridgeError('unexpected_view', '导入校验运行组件失败。');
  return v.component;
}
export async function downloadAndHydrateRuntimeComponent(
  componentId: RuntimeComponentId,
  downloadUrl: string,
  expectedSha256: string,
) {
  const v = await rawInvokeRequest<BackupDistView>({
    kind: 'download_and_hydrate_runtime_component',
    component_id: componentId,
    download_url: downloadUrl,
    expected_sha256: expectedSha256,
  });
  if (v.kind !== 'runtime_component_hydrated') throw new BridgeError('unexpected_view', '在线下载并校验组件失败。');
  return v.component;
}
export async function getRuntimeHydrationProgress() {
  const v = await rawInvokeRequest<BackupDistView>({ kind: 'get_runtime_hydration_progress' });
  if (v.kind !== 'runtime_hydration_progress') throw new BridgeError('unexpected_view', '无法读取组件下载进度。');
  return v.progress;
}
export async function cancelRuntimeHydration() {
  const v = await rawInvokeRequest<BackupDistView>({ kind: 'cancel_runtime_hydration' });
  if (v.kind !== 'runtime_hydration_progress') throw new BridgeError('unexpected_view', '取消组件下载失败。');
  return v.progress;
}
export async function checkAppUpdate(feedUrl?: string) {
  const v = await rawInvokeRequest<BackupDistView>({
    kind: 'check_app_update',
    ...(feedUrl && feedUrl.trim() ? { feed_url: feedUrl.trim() } : {}),
  });
  if (v.kind !== 'app_update_checked') throw new BridgeError('unexpected_view', '检查应用更新失败。');
  return v.result;
}
export async function downloadAndInstallUpdate(
  downloadUrl: string,
  expectedSha256: string,
  launchInstaller = true,
) {
  const v = await rawInvokeRequest<BackupDistView>({
    kind: 'download_and_install_update',
    download_url: downloadUrl,
    expected_sha256: expectedSha256,
    launch_installer: launchInstaller,
  });
  if (v.kind !== 'app_update_installed') throw new BridgeError('unexpected_view', '下载并启动更新失败。');
  return v.result;
}
export async function getDownloadMirrorStatus(probeNow = false) {
  const v = await rawInvokeRequest<BackupDistView>({
    kind: 'get_download_mirror_status',
    probe_now: probeNow,
  });
  if (v.kind !== 'download_mirror_status') throw new BridgeError('unexpected_view', '读取下载加速节点状态失败。');
  return v.status;
}
export async function saveDownloadMirrorConfig(input: {
  mode: string;
  custom_prefix?: string;
  probe_now?: boolean;
}) {
  const v = await rawInvokeRequest<BackupDistView>({
    kind: 'save_download_mirror_config',
    ...input,
  });
  if (v.kind !== 'download_mirror_status') throw new BridgeError('unexpected_view', '保存下载加速节点配置失败。');
  return v.status;
}
export async function openLocalSourceFile(path: string, revealOnly = false) {
  const v = await rawInvokeRequest<BackupDistView>({
    kind: 'open_local_source_file',
    path,
    reveal_only: revealOnly,
  });
  if (v.kind !== 'local_source_file_opened') {
    throw new BridgeError('unexpected_view', '无法打开对应的原始本地文件。');
  }
  return {
    opened: v.opened,
    resolved_path: v.resolved_path,
    from_archive: v.from_archive,
    message: v.message,
  };
}

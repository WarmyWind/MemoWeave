export function formatByteSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '0 B';
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function formatTimestampZh(ms?: number | null): string {
  if (ms === null || ms === undefined || !Number.isFinite(ms) || ms <= 0) return '尚未记录';
  const d = new Date(ms);
  if (Number.isNaN(d.valueOf())) return '尚未记录';
  return d.toLocaleString('zh-CN', { hour12: false });
}

export function defaultBackupFileName(date = new Date()): string {
  const pad = (n: number) => String(n).padStart(2, '0');
  const y = date.getFullYear();
  const mo = pad(date.getMonth() + 1);
  const da = pad(date.getDate());
  const h = pad(date.getHours());
  const mi = pad(date.getMinutes());
  return `memoweave-backup-${y}${mo}${da}-${h}${mi}.mwbackup`;
}

export function deriveDefaultBackupDir(runtimesDir?: string | null): string {
  const trimmed = (runtimesDir ?? '').trim().replace(/[\\/]+$/, '');
  if (!trimmed) return '';
  const sep = trimmed.includes('\\') ? '\\' : '/';
  const parts = trimmed.split(/[\\/]+/);
  if (parts.length > 1) parts.pop();
  return `${parts.join(sep)}${sep}backups`;
}

export function resolveBackupOutputPath(rawInput: string, date = new Date()): string {
  const trimmed = rawInput.trim();
  if (!trimmed) return '';
  if (trimmed.toLowerCase().endsWith('.mwbackup')) return trimmed;
  const sep = trimmed.includes('\\') ? '\\' : '/';
  const cleaned = trimmed.replace(/[\\/]+$/, '');
  return `${cleaned}${sep}${defaultBackupFileName(date)}`;
}

export function isLocalWindowsAbsPath(value: string): boolean {
  const t = value.trim();
  return /^[A-Za-z]:[\\/]/.test(t) && !t.includes('..');
}

export function isValidSha256Hex(value: string): boolean {
  return /^[0-9a-fA-F]{64}$/.test(value.trim());
}

export function shortHash(hash?: string | null, len = 12): string {
  const clean = (hash ?? '').trim();
  if (!clean) return '—';
  return clean.length <= len ? clean : `${clean.slice(0, len)}…`;
}

export interface RemoteCredentialLabels {
  usernameLabel: string;
  usernamePlaceholder: string;
  secretLabel: string;
  secretPlaceholder: string;
  endpointPlaceholder: string;
}

export function remoteCredentialLabels(providerKind: string): RemoteCredentialLabels {
  if (providerKind === 's3_compatible') {
    return {
      usernameLabel: 'Access Key ID',
      usernamePlaceholder: '输入 Access Key ID',
      secretLabel: 'Secret Access Key',
      secretPlaceholder: '输入 Secret Access Key',
      endpointPlaceholder: 'https://s3.us-east-1.amazonaws.com 或 https://<account>.r2.cloudflarestorage.com',
    };
  }
  return {
    usernameLabel: '用户名',
    usernamePlaceholder: '可选，输入 WebDAV 用户名',
    secretLabel: '密码 / 令牌',
    secretPlaceholder: '输入访问密码或应用令牌',
    endpointPlaceholder: 'https://dav.example.com/memoweave',
  };
}

export function buildRemoteDownloadPath(
  defaultDir: string,
  remoteItemName: string,
  date = new Date(),
): string {
  const dir = defaultDir.trim().replace(/[\\/]+$/, '');
  if (!dir) return '';
  const sep = dir.includes('\\') ? '\\' : '/';
  const leaf = (remoteItemName ?? '').trim().split(/[\\/]/).pop() ?? '';
  let clean = leaf
    .replace(/[\u0000-\u001F\u007F<>:"|?*]/g, '_')
    .replace(/^\.+/, '')
    .replace(/\.\.+/g, '_')
    .trim();
  if (!clean || clean === '.mwbackup' || /^[._]+$/.test(clean)) {
    clean = defaultBackupFileName(date);
  } else if (!clean.toLowerCase().endsWith('.mwbackup')) {
    clean = `${clean}.mwbackup`;
  }
  return `${dir}${sep}${clean}`;
}

export function validateAutoBackupPassphrase(passphrase: string): string | null {
  if (!passphrase) return null;
  if (/[\u0000-\u001F\u007F]/.test(passphrase)) {
    return '定时自动备份口令不能包含控制字符。';
  }
  if (passphrase.length < 12) {
    return '定时自动备份口令长度至少需要 12 位。';
  }
  return null;
}

export function formatRemoteModifiedAt(raw?: string | null): string {
  const text = (raw ?? '').trim();
  if (!text) return '未知时间';
  const parsed = Date.parse(text);
  if (Number.isNaN(parsed)) return text;
  return new Date(parsed).toLocaleString('zh-CN', { hour12: false });
}

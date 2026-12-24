import { CloudDownload, FileArchive } from 'lucide-react';
import type { RemoteBackupItem } from '../../bridge';
import { formatByteSize, formatRemoteModifiedAt } from './backupHelpers';

export function RemoteBackupsList({
  items,
  downloadingPath,
  disabled,
  onDownload,
}: {
  items: RemoteBackupItem[];
  downloadingPath: string;
  disabled: boolean;
  onDownload: (item: RemoteBackupItem) => void;
}) {
  return (
    <div className="bkp-remote-browser" role="region" aria-label="云端加密备份列表">
      <div className="bkp-remote-browser-head">
        <strong>云端加密备份（.mwbackup）</strong>
        <span>共 {items.length} 份归档</span>
      </div>
      {items.length === 0 ? (
        <p className="bkp-muted-line">云端目录暂无 .mwbackup 加密备份归档。</p>
      ) : (
        <ul className="bkp-remote-list">
          {items.map(item => {
            const busyThis = downloadingPath === item.remote_path;
            return (
              <li key={item.remote_path} className="bkp-remote-item">
                <div className="bkp-remote-item-main">
                  <strong className="bkp-remote-item-name" title={item.remote_path}>
                    <FileArchive size={13} aria-hidden="true" />
                    <span>{item.name}</span>
                  </strong>
                  <span className="bkp-remote-item-meta">
                    <span>{formatByteSize(item.size_bytes)}</span>
                    <span>{formatRemoteModifiedAt(item.modified_at)}</span>
                  </span>
                </div>
                <button
                  type="button"
                  className="btn-secondary bkp-action-btn"
                  disabled={disabled}
                  onClick={() => onDownload(item)}
                >
                  <CloudDownload size={13} aria-hidden="true" />
                  {busyThis ? '下载校验中…' : '下载并填入恢复向导'}
                </button>
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}

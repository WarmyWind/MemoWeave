import { useCallback, useEffect, useRef, useState } from 'react';
import { FolderPlus, FolderSync, RefreshCw, ShieldCheck, Trash2 } from 'lucide-react';
import { toast } from 'sonner';
import {
  addWatchedFolder,
  chooseFolderForImport,
  listWatchedFolders,
  removeWatchedFolder,
  scanWatchedFolder,
  type WatchedFolderItem,
} from '../../bridge';
import { InlineAlert } from '../../components/ui/InlineAlert';
import { subscribeStateChange } from '../../lib/useEventSync';
import './watched-folders.css';

export function formatWatchedFolderSummary(folder: WatchedFolderItem): string {
  return `+${folder.last_added} 新增 · ~${folder.last_modified} 更新 · -${folder.last_removed} 移除 · 共 ${folder.total_tracked_files} 份追踪`;
}

export function formatScanTimestamp(ms: number): string {
  if (!ms || ms <= 0) return '尚未扫描';
  try {
    return new Date(ms).toLocaleString('zh-CN', {
      month: 'short',
      day: 'numeric',
      hour: '2-digit',
      minute: '2-digit',
    });
  } catch {
    return '最近已扫描';
  }
}

export interface WatchedFoldersCardProps {
  connected: boolean;
  refreshRevision: number;
  initialFolders?: WatchedFolderItem[] | null;
}

export function WatchedFoldersCard({
  connected,
  refreshRevision,
  initialFolders = null,
}: WatchedFoldersCardProps) {
  const [folders, setFolders] = useState<WatchedFolderItem[]>(initialFolders ?? []);
  const [loading, setLoading] = useState(!initialFolders && connected);
  const [adding, setAdding] = useState(false);
  const [scanningId, setScanningId] = useState<string | null>(null);
  const [removingId, setRemovingId] = useState<string | null>(null);
  const [showManualInput, setShowManualInput] = useState(false);
  const [manualPath, setManualPath] = useState('');
  const [error, setError] = useState('');
  const alive = useRef(true);

  const load = useCallback(async () => {
    if (!connected) return;
    setLoading(true);
    setError('');
    try {
      const next = await listWatchedFolders();
      if (alive.current) setFolders(next);
    } catch (e) {
      if (alive.current) setError((e as Error).message || '无法读取监控目录列表。');
    } finally {
      if (alive.current) setLoading(false);
    }
  }, [connected]);

  useEffect(() => {
    alive.current = true;
    if (initialFolders) {
      setFolders(initialFolders);
      setLoading(false);
      return () => {
        alive.current = false;
      };
    }
    if (!connected) {
      setFolders([]);
      return () => {
        alive.current = false;
      };
    }
    void load();
    const unsub = subscribeStateChange(['data', 'notifications'], () => void load());
    return () => {
      alive.current = false;
      unsub();
    };
  }, [connected, refreshRevision, load, initialFolders]);

  async function registerPath(rawPath: string) {
    const trimmed = rawPath.trim();
    if (!trimmed) return;
    setAdding(true);
    setError('');
    try {
      const next = await addWatchedFolder({ path: trimmed });
      if (!alive.current) return;
      setFolders(next);
      setManualPath('');
      setShowManualInput(false);
      toast.success(`已添加监控目录：${trimmed}`);
    } catch (e) {
      const msg = (e as Error).message || '添加监控目录失败。';
      if (alive.current) setError(msg);
      toast.error(msg);
    } finally {
      if (alive.current) setAdding(false);
    }
  }

  async function handlePickFolder() {
    if (!connected || adding) return;
    setAdding(true);
    setError('');
    try {
      const plan = await chooseFolderForImport();
      if (!alive.current) return;
      if (!plan?.root_path) {
        setAdding(false);
        return;
      }
      await registerPath(plan.root_path);
    } catch (e) {
      const msg = (e as Error).message || '选择监控目录失败，可使用手动路径添加。';
      if (alive.current) {
        setError(msg);
        setAdding(false);
      }
      toast.error(msg);
    }
  }

  async function handleScan(folderId?: string) {
    if (!connected || scanningId) return;
    const key = folderId ?? '__all__';
    setScanningId(key);
    setError('');
    try {
      const results = await scanWatchedFolder(folderId);
      if (!alive.current) return;
      const summary = results.map(r => r.summary).filter(Boolean).join('；');
      toast.success(summary || `增量扫描完成（共处理 ${results.length} 个目录）`);
      await load();
    } catch (e) {
      const msg = (e as Error).message || '执行目录增量扫描失败。';
      if (alive.current) setError(msg);
      toast.error(msg);
    } finally {
      if (alive.current) setScanningId(null);
    }
  }

  async function handleRemove(folder: WatchedFolderItem) {
    if (!connected || removingId) return;
    setRemovingId(folder.id);
    setError('');
    try {
      const next = await removeWatchedFolder(folder.id);
      if (!alive.current) return;
      setFolders(next);
      toast.success(`已移除「${folder.name}」的增量监控（本机磁盘文件完好未动）`);
    } catch (e) {
      const msg = (e as Error).message || '移除监控目录失败。';
      if (alive.current) setError(msg);
      toast.error(msg);
    } finally {
      if (alive.current) setRemovingId(null);
    }
  }

  return (
    <section
      className="memory-settings watched-folders-card"
      aria-labelledby="watched-folders-title"
      data-testid="watched-folders-card"
    >
      <div className="settings-card-head">
        <div>
          <h3 id="watched-folders-title" className="watched-folders-heading">
            <FolderSync size={15} strokeWidth={1.85} aria-hidden="true" />
            <span>监控工作目录（可选增量同步）</span>
          </h3>
          <p>默认关闭、零后台开销。按需注册常用工作目录，只读增量感知新增与变更文档并更新分层知识图谱。</p>
        </div>
        <span className="settings-pill" data-tone={folders.length > 0 ? 'positive' : undefined}>
          {folders.length > 0 ? `${folders.length} 个目录` : '未启用'}
        </span>
      </div>

      {error && (
        <div style={{ marginTop: 10 }}>
          <InlineAlert message={error} onDismiss={() => setError('')} />
        </div>
      )}

      <div className="settings-group-card">
        <div className="watched-folders-toolbar">
          <span className="watched-folders-safety">
            <ShieldCheck size={13.5} strokeWidth={1.9} aria-hidden="true" />
            <span>严格只读扫描，绝不修改或删除磁盘上的原文件</span>
          </span>
          <div className="watched-folders-toolbar-actions">
            {folders.length > 1 && (
              <button
                type="button"
                className="btn-secondary"
                disabled={!connected || Boolean(scanningId)}
                onClick={() => void handleScan()}
              >
                <RefreshCw size={13} strokeWidth={1.9} aria-hidden="true" />
                <span>{scanningId === '__all__' ? '扫描中…' : '全部增量扫描'}</span>
              </button>
            )}
            <button
              type="button"
              className="btn-secondary"
              disabled={!connected || adding}
              onClick={() => setShowManualInput(v => !v)}
            >
              <span>{showManualInput ? '收起路径输入' : '输入路径'}</span>
            </button>
            <button
              type="button"
              className="btn-primary"
              data-testid="add-watched-folder-btn"
              disabled={!connected || adding}
              onClick={() => void handlePickFolder()}
            >
              <FolderPlus size={13.5} strokeWidth={1.9} aria-hidden="true" />
              <span>{adding ? '添加中…' : '添加监控目录'}</span>
            </button>
          </div>
        </div>

        {showManualInput && (
          <form
            className="watched-folders-manual-form"
            data-testid="watched-folders-manual-form"
            onSubmit={e => {
              e.preventDefault();
              void registerPath(manualPath);
            }}
          >
            <input
              type="text"
              value={manualPath}
              onChange={e => setManualPath(e.target.value)}
              onKeyDown={e => {
                if (e.key === 'Escape' && !e.nativeEvent.isComposing) {
                  e.preventDefault();
                  e.stopPropagation();
                  if (manualPath) setManualPath('');
                  else setShowManualInput(false);
                }
              }}
              placeholder="输入本机文件夹绝对路径，例如 D:\Work\Projects"
              aria-label="监控目录绝对路径"
              disabled={adding}
            />
            <button
              type="submit"
              className="btn-primary"
              disabled={!manualPath.trim() || adding}
            >
              添加
            </button>
          </form>
        )}

        {loading && folders.length === 0 ? (
          <p className="muted watched-folders-empty" role="status">正在读取已注册监控目录…</p>
        ) : folders.length === 0 ? (
          <div className="watched-folders-empty" data-testid="watched-folders-empty">
            <strong>尚未注册任何监控目录</strong>
            <p className="muted">
              完全按需开启，未添加时零后台磁盘扫描。添加后可一键执行增量同步，自动过滤系统噪音与超过 100 MB 的大文件并增量更新项目图谱。
            </p>
          </div>
        ) : (
          <ul className="watched-folders-list" data-testid="watched-folders-list">
            {folders.map(folder => {
              const isScanning = scanningId === folder.id || scanningId === '__all__';
              const isRemoving = removingId === folder.id;
              return (
                <li key={folder.id} className="watched-folder-row" data-testid={`watched-folder-${folder.id}`}>
                  <div className="watched-folder-info">
                    <div className="watched-folder-name-row">
                      <strong>{folder.name}</strong>
                      <span className="watched-folder-time">上次扫描：{formatScanTimestamp(folder.last_scan_ms)}</span>
                    </div>
                    <code className="watched-folder-path" title={folder.path}>{folder.path}</code>
                    <div className="watched-folder-summary">{formatWatchedFolderSummary(folder)}</div>
                  </div>
                  <div className="watched-folder-actions">
                    <button
                      type="button"
                      className="btn-secondary"
                      data-testid="scan-watched-folder-btn"
                      disabled={!connected || Boolean(scanningId) || isRemoving}
                      onClick={() => void handleScan(folder.id)}
                    >
                      <RefreshCw size={12.5} strokeWidth={1.9} className={isScanning ? 'spin' : undefined} aria-hidden="true" />
                      <span>{isScanning ? '扫描中…' : '立即增量扫描'}</span>
                    </button>
                    <button
                      type="button"
                      className="btn-secondary watched-folder-remove-btn"
                      data-testid="remove-watched-folder-btn"
                      disabled={!connected || isScanning || Boolean(removingId)}
                      onClick={() => void handleRemove(folder)}
                    >
                      <Trash2 size={12.5} strokeWidth={1.85} aria-hidden="true" />
                      <span>{isRemoving ? '移除中…' : '移除监控'}</span>
                    </button>
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </section>
  );
}

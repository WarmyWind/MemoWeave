import { FolderInput, FolderOutput, FolderSync, Loader2, Upload } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import {
  exportKbMarkdownVault,
  getRuntimeDistributionStatus,
  importKbMarkdownVault,
  type KbVaultExportResult,
  type KbVaultImportResult,
} from '../../bridge';
import { UiSwitch } from '../../components/ui/Switch';
import {
  deriveDefaultVaultDir,
  formatVaultExportStats,
  formatVaultImportStats,
  validateVaultDirPath,
} from './kbVaultUndoHelpers';

const STORAGE_KEY = 'memoweave:kb-vault-dir';

function readSavedVaultDir(): string {
  try {
    return window.localStorage.getItem(STORAGE_KEY) || '';
  } catch {
    return '';
  }
}

function saveVaultDir(dir: string) {
  try {
    window.localStorage.setItem(STORAGE_KEY, dir);
  } catch {
    // ignore storage errors
  }
}

export function KbVaultPanel({ onImported }: { onImported?: () => void }) {
  const [defaultDir, setDefaultDir] = useState('C:\\MemoWeaveVault');
  const [exportDir, setExportDir] = useState(() => readSavedVaultDir());
  const [importDir, setImportDir] = useState(() => readSavedVaultDir());
  const [includeArchived, setIncludeArchived] = useState(false);
  const [busyMode, setBusyMode] = useState<'export' | 'import' | null>(null);
  const [exportReceipt, setExportReceipt] = useState<KbVaultExportResult | null>(null);
  const [importReceipt, setImportReceipt] = useState<KbVaultImportResult | null>(null);
  const [error, setError] = useState('');
  const pickLockRef = useRef(false);
  const opLockRef = useRef(false);

  useEffect(() => {
    let alive = true;
    void getRuntimeDistributionStatus()
      .then(dist => {
        if (!alive) return;
        const derived = deriveDefaultVaultDir(dist?.runtimes_dir);
        setDefaultDir(derived);
        setExportDir(prev => prev || derived);
        setImportDir(prev => prev || derived);
      })
      .catch(() => {});
    return () => { alive = false; };
  }, []);

  function pickDefaultDir(target: 'export' | 'import') {
    if (pickLockRef.current || busyMode) return;
    pickLockRef.current = true;
    try {
      if (target === 'export') {
        setExportDir(defaultDir);
      } else {
        setImportDir(exportDir.trim() || defaultDir);
      }
      setError('');
    } finally {
      pickLockRef.current = false;
    }
  }

  async function handleExportVault() {
    if (opLockRef.current || busyMode) return;
    const err = validateVaultDirPath(exportDir);
    if (err) { setError(err); return; }
    opLockRef.current = true;
    setBusyMode('export');
    setError('');
    try {
      const target = exportDir.trim();
      const res = await exportKbMarkdownVault(target, includeArchived);
      setExportReceipt(res);
      setExportDir(res.output_dir);
      if (!importDir.trim()) setImportDir(res.output_dir);
      saveVaultDir(res.output_dir);
      toast.success(res.summary || `已导出 ${res.exported_nodes} 个节点至 Obsidian Vault`);
    } catch (e) {
      const msg = (e as Error).message || '导出 Obsidian Vault 失败。';
      setError(msg);
      toast.error(msg);
    } finally {
      opLockRef.current = false;
      setBusyMode(null);
    }
  }

  async function handleImportVault() {
    if (opLockRef.current || busyMode) return;
    const err = validateVaultDirPath(importDir);
    if (err) { setError(err); return; }
    opLockRef.current = true;
    setBusyMode('import');
    setError('');
    try {
      const target = importDir.trim();
      const res = await importKbMarkdownVault(target);
      setImportReceipt(res);
      saveVaultDir(res.input_dir);
      onImported?.();
      toast.success(res.summary || `已增量导入 ${res.created_nodes} 个新节点、更新 ${res.updated_nodes} 个节点`);
    } catch (e) {
      const msg = (e as Error).message || '从 Markdown 文件夹增量导入失败。';
      setError(msg);
      toast.error(msg);
    } finally {
      opLockRef.current = false;
      setBusyMode(null);
    }
  }

  const locked = busyMode !== null;
  return (
    <div className="kb-vault-stack">
      <section className="kb-vault-box" aria-label="多文件 Obsidian Vault 导出">
        <div className="kb-vault-head">
          <strong><FolderOutput size={14} aria-hidden="true" />多文件 Vault 导出（YAML Frontmatter + [[双链]]）</strong>
          <small>将知识节点写入 <code>nodes/*.md</code> 与 <code>README.md</code>，未变更文件自动跳过，可直接用 Obsidian 打开。</small>
        </div>
        <div className="kb-field">
          <label htmlFor="kb-vault-export-dir">导出文件夹路径</label>
          <div className="kb-vault-path-row">
            <input
              id="kb-vault-export-dir"
              type="text"
              placeholder="例如 D:\Obsidian\MemoWeaveVault"
              disabled={locked}
              value={exportDir}
              onChange={e => { setExportDir(e.target.value); setError(''); }}
            />
            <button type="button" className="btn-secondary kb-vault-btn" disabled={locked} onClick={() => pickDefaultDir('export')}>
              默认目录
            </button>
          </div>
        </div>
        <div className="kb-vault-action-row">
          <label className="kb-vault-toggle">
            <UiSwitch checked={includeArchived} disabled={locked} ariaLabel="包含已归档节点" onCheckedChange={setIncludeArchived} />
            <span>包含已归档节点</span>
          </label>
          <button type="button" className="btn-primary kb-vault-btn" disabled={locked || !exportDir.trim()} onClick={() => void handleExportVault()}>
            {busyMode === 'export' ? <Loader2 size={13} className="spin" aria-hidden="true" /> : <FolderSync size={13} aria-hidden="true" />}
            <span>{busyMode === 'export' ? '导出中…' : '导出 Obsidian Vault'}</span>
          </button>
        </div>
        {exportReceipt && (
          <div className="kb-vault-receipt" role="status">
            <p>{exportReceipt.summary}</p>
            <div className="kb-vault-stat-grid">
              {formatVaultExportStats(exportReceipt).map(st => (
                <div key={st.label} className="kb-stat-card"><strong>{st.value}</strong><span>{st.label}</span></div>
              ))}
            </div>
            <small className="kb-vault-echo" title={exportReceipt.output_dir}>目录：{exportReceipt.output_dir}</small>
          </div>
        )}
      </section>

      <div className="kb-section-divider" />

      <section className="kb-vault-box" aria-label="增量 Markdown 文件夹导入">
        <div className="kb-vault-head">
          <strong><FolderInput size={14} aria-hidden="true" />从 Markdown / Obsidian 文件夹增量导入</strong>
          <small>解析 YAML 元数据、正文与 <code>[[双链]]</code> 关系，已有同名或同 ID 节点按增量更新并立即刷新图谱。</small>
        </div>
        <div className="kb-field">
          <label htmlFor="kb-vault-import-dir">导入文件夹路径</label>
          <div className="kb-vault-path-row">
            <input
              id="kb-vault-import-dir"
              type="text"
              placeholder="输入包含 .md 笔记的本地目录路径"
              disabled={locked}
              value={importDir}
              onChange={e => { setImportDir(e.target.value); setError(''); }}
            />
            <button type="button" className="btn-secondary kb-vault-btn" disabled={locked} onClick={() => pickDefaultDir('import')}>
              使用导出目录
            </button>
          </div>
        </div>
        <div className="kb-vault-action-row is-end">
          <button type="button" className="btn-primary kb-vault-btn" disabled={locked || !importDir.trim()} onClick={() => void handleImportVault()}>
            {busyMode === 'import' ? <Loader2 size={13} className="spin" aria-hidden="true" /> : <Upload size={13} aria-hidden="true" />}
            <span>{busyMode === 'import' ? '增量导入中…' : '从 Markdown 文件夹增量导入'}</span>
          </button>
        </div>
        {importReceipt && (
          <div className="kb-vault-receipt" role="status">
            <p>{importReceipt.summary}</p>
            <div className="kb-vault-stat-grid">
              {formatVaultImportStats(importReceipt).map(st => (
                <div key={st.label} className="kb-stat-card"><strong>{st.value}</strong><span>{st.label}</span></div>
              ))}
            </div>
            <small className="kb-vault-echo" title={importReceipt.input_dir}>扫描 {importReceipt.scanned_files} 个文件 · 目录：{importReceipt.input_dir}</small>
          </div>
        )}
      </section>

      {error && <p className="detail-error" role="alert">{error}</p>}
    </div>
  );
}

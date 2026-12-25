import { useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { Copy, Download, ImageDown } from 'lucide-react';
import { toast } from 'sonner';
import { kbExportKnowledge, type KbArchiveMode, type KbExportResult, type KbGraphNode } from '../../bridge';
import {
  buildGraphExportSvg,
  downloadGraphSvg,
  exportGraphPng,
  type GraphVisualExportInput,
} from './graphVisualExport';
import { KbVaultPanel } from './KbVaultPanel';
import './kb-modals.css';

interface Props {
  open: boolean;
  projects: KbGraphNode[];
  visualExportData?: GraphVisualExportInput | null;
  onClose: () => void;
  onImported?: () => void;
}

export function KbExportModal({ open, projects, visualExportData = null, onClose, onImported }: Props) {
  const [tab, setTab] = useState<'single' | 'vault' | 'visual'>('single');
  const [visualDark, setVisualDark] = useState<boolean>(
    () => typeof document !== 'undefined' && document.documentElement.dataset.appearanceMode === 'dark',
  );
  const [visualTitle, setVisualTitle] = useState('织记 MemoWeave · 知识图谱');
  const [visualBusy, setVisualBusy] = useState(false);
  const [scope, setScope] = useState<'all' | 'graph' | 'timeline' | 'project'>('all');
  const [format, setFormat] = useState<'markdown' | 'json'>('markdown');
  const [archiveMode, setArchiveMode] = useState<KbArchiveMode>('active');
  const [projectId, setProjectId] = useState('');
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<KbExportResult | null>(null);
  const [error, setError] = useState('');

  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  const effectiveProjectId = scope === 'project' ? (projectId || projects[0]?.id || null) : null;

  useEffect(() => {
    if (!open) return;
    if (typeof document !== 'undefined') {
      setVisualDark(document.documentElement.dataset.appearanceMode === 'dark');
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        onCloseRef.current();
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [open]);

  useEffect(() => {
    if (!open || tab !== 'single') return;
    let alive = true;
    setBusy(true);
    setError('');
    kbExportKnowledge({
      scope,
      format,
      archive_mode: archiveMode,
      project_id: effectiveProjectId,
    })
      .then(res => {
        if (alive) setResult(res);
      })
      .catch(err => {
        if (alive) setError(err instanceof Error ? err.message : '生成导出内容失败。');
      })
      .finally(() => {
        if (alive) setBusy(false);
      });
    return () => { alive = false; };
  }, [open, tab, scope, format, archiveMode, effectiveProjectId]);

  const builtVisual = useMemo(() => {
    if (!open || tab !== 'visual' || !visualExportData || visualExportData.nodes.length === 0) return null;
    return buildGraphExportSvg({
      ...visualExportData,
      title: visualTitle.trim() || '织记 MemoWeave · 知识图谱',
      dark: visualDark,
    });
  }, [open, tab, visualExportData, visualTitle, visualDark]);

  const visualPreviewUrl = useMemo(() => {
    if (!builtVisual) return '';
    return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(builtVisual.svg)}`;
  }, [builtVisual]);

  if (!open) return null;

  function handleDownloadSvg() {
    if (!builtVisual) return;
    downloadGraphSvg(builtVisual.svg);
    toast.success('已导出高清矢量图谱 (.svg)');
  }

  async function handleDownloadPng() {
    if (!builtVisual || visualBusy) return;
    setVisualBusy(true);
    try {
      await exportGraphPng(builtVisual.svg, builtVisual.width, builtVisual.height, 2);
      toast.success('已导出 2× 高清图谱图片 (.png)');
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '导出 PNG 图片失败');
    } finally {
      setVisualBusy(false);
    }
  }

  async function copyContent() {
    if (!result) return;
    try {
      await navigator.clipboard.writeText(result.content);
      toast.success('已复制结构化知识库内容到剪贴板');
    } catch {
      toast.error('无法访问剪贴板，请使用下载文件');
    }
  }

  function downloadFile() {
    if (!result) return;
    const mime = result.format === 'json' ? 'application/json;charset=utf-8' : 'text/markdown;charset=utf-8';
    const blob = new Blob([result.content], { type: mime });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = result.filename || `memoweave-kb.${result.format === 'json' ? 'json' : 'md'}`;
    document.body.appendChild(a);
    a.click();
    a.remove();
    URL.revokeObjectURL(url);
    toast.success(`已导出知识库文件：${a.download}`);
  }

  return createPortal(
    <div className="kb-modal-backdrop" onMouseDown={e => { if (e.target === e.currentTarget) onClose(); }}>
      <div className="kb-modal is-wide" role="dialog" aria-modal="true" aria-label="导出结构化知识库">
        <div className="kb-modal-head">
          <h2><Download size={16} strokeWidth={1.9} aria-hidden="true" />导出与双向同步知识库</h2>
          <button type="button" className="kb-modal-close" aria-label="关闭弹窗" onClick={onClose}>×</button>
        </div>
        <div className="kb-modal-body">
          <div className="graph-seg-pill kb-export-tabs" role="tablist" aria-label="知识库导出与互通方式">
            <button type="button" role="tab" aria-selected={tab === 'single'} aria-pressed={tab === 'single'} onClick={() => setTab('single')}>
              单文件导出 (.md / .json)
            </button>
            <button type="button" role="tab" aria-selected={tab === 'visual'} aria-pressed={tab === 'visual'} onClick={() => setTab('visual')}>
              高清图谱图片 (.svg / .png)
            </button>
            <button type="button" role="tab" aria-selected={tab === 'vault'} aria-pressed={tab === 'vault'} onClick={() => setTab('vault')}>
              Obsidian / Markdown 双向库
            </button>
          </div>
          {tab === 'vault' ? (
            <KbVaultPanel onImported={onImported} />
          ) : tab === 'visual' ? (
            <div className="kb-visual-export-pane" data-testid="kb-visual-export-pane">
              <div className="kb-field-row">
                <div className="kb-field">
                  <label htmlFor="kb-visual-title">导出标题与水印</label>
                  <input
                    id="kb-visual-title"
                    value={visualTitle}
                    onChange={e => setVisualTitle(e.target.value)}
                    placeholder="织记 MemoWeave · 知识图谱"
                  />
                </div>
                <div className="kb-field">
                  <label htmlFor="kb-visual-theme">图片底色主题</label>
                  <select
                    id="kb-visual-theme"
                    value={visualDark ? 'dark' : 'light'}
                    onChange={e => setVisualDark(e.target.value === 'dark')}
                  >
                    <option value="light">浅色汇报版（适合文档与 PPT）</option>
                    <option value="dark">深色科技版（适合大屏展示）</option>
                  </select>
                </div>
              </div>
              {builtVisual ? (
                <>
                  <div className="kb-pill-row">
                    <span className="kb-chip is-accent">
                      {visualExportData?.nodes.length ?? 0} 个可见节点 · {visualExportData?.edges.length ?? 0} 条关系
                    </span>
                    <span className="kb-chip">
                      画布尺寸 {builtVisual.width} × {builtVisual.height} px（PNG 导出为 2× 超清）
                    </span>
                  </div>
                  <div className="kb-visual-preview-box">
                    <img
                      src={visualPreviewUrl}
                      alt="知识图谱高清导出预览"
                      className="kb-visual-preview-img"
                    />
                  </div>
                </>
              ) : (
                <p className="muted">当前画布暂无可导出的可见节点，请先在「图谱画布」中展示节点。</p>
              )}
            </div>
          ) : (
            <>
              <div className="kb-field-row">
            <div className="kb-field">
              <label htmlFor="kb-export-scope">导出范围</label>
              <select id="kb-export-scope" value={scope} onChange={e => setScope(e.target.value as typeof scope)}>
                <option value="all">全部知识库（图谱 + 时间线）</option>
                <option value="graph">仅知识图谱（节点与关系）</option>
                <option value="timeline">仅时间线记录</option>
                {projects.length > 0 && <option value="project">按单个项目导出</option>}
              </select>
            </div>
            <div className="kb-field">
              <label htmlFor="kb-export-format">导出格式</label>
              <select id="kb-export-format" value={format} onChange={e => setFormat(e.target.value as typeof format)}>
                <option value="markdown">结构化 Markdown (.md)</option>
                <option value="json">标准 JSON (.json)</option>
              </select>
            </div>
          </div>
          <div className="kb-field-row">
            <div className="kb-field">
              <label htmlFor="kb-export-archive">归档范围</label>
              <select id="kb-export-archive" value={archiveMode} onChange={e => setArchiveMode(e.target.value as KbArchiveMode)}>
                <option value="active">仅活跃知识</option>
                <option value="all">全部（含已归档）</option>
                <option value="archived">仅已归档</option>
              </select>
            </div>
            {scope === 'project' && projects.length > 0 && (
              <div className="kb-field">
                <label htmlFor="kb-export-project">选择项目</label>
                <select id="kb-export-project" value={projectId || projects[0]?.id || ''} onChange={e => setProjectId(e.target.value)}>
                  {projects.map(p => <option key={p.id} value={p.id}>{p.label}</option>)}
                </select>
              </div>
            )}
          </div>
          {error && <p className="detail-error" role="alert">{error}</p>}
          {busy && <p className="muted" role="status">正在生成结构化导出预览…</p>}
          {result && !busy && (
            <>
              <div className="kb-pill-row">
                <span className="kb-chip is-accent">{result.filename}</span>
                <span className="kb-chip">{result.node_count} 个节点</span>
                <span className="kb-chip">{result.timeline_count} 条时间线记录</span>
              </div>
              <pre className="kb-export-preview">{result.content.slice(0, 3000)}{result.content.length > 3000 ? '\n…（导出文件包含完整内容）' : ''}</pre>
            </>
          )}
            </>
          )}
        </div>
        <div className="kb-modal-footer">
          <button type="button" className="btn-secondary" onClick={onClose}>关闭</button>
          {tab === 'visual' && (
            <>
              <button type="button" className="btn-secondary" disabled={!builtVisual || visualBusy} onClick={handleDownloadSvg}>
                <Download size={14} strokeWidth={1.8} aria-hidden="true" />
                <span>下载矢量 SVG</span>
              </button>
              <button type="button" className="btn-primary" disabled={!builtVisual || visualBusy} onClick={() => void handleDownloadPng()}>
                <ImageDown size={14} strokeWidth={1.8} aria-hidden="true" />
                <span>{visualBusy ? '渲染 PNG 中…' : '下载 2× 高清 PNG'}</span>
              </button>
            </>
          )}
          {tab === 'single' && (
            <>
              <button type="button" className="btn-secondary" disabled={!result || busy} onClick={() => void copyContent()}>
                <Copy size={14} strokeWidth={1.8} aria-hidden="true" />
                <span>复制内容</span>
              </button>
              <button type="button" className="btn-primary" disabled={!result || busy} onClick={downloadFile}>
                <Download size={14} strokeWidth={1.8} aria-hidden="true" />
                <span>下载文件</span>
              </button>
            </>
          )}
        </div>
      </div>
    </div>,
    document.body,
  );
}

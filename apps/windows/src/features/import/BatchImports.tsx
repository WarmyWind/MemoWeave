import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { AlertTriangle, Info, RotateCw } from 'lucide-react';
import { toast } from 'sonner';
import {
  request,
  retryImportItem,
  type BatchItem,
  type BatchOverview,
  type BatchSelection,
  type ImportAnalysis,
  type ImportBatch,
  type ImportMemoryJob,
  type ImportUse,
} from '../../bridge';
import { UiSelect } from '../../components/ui/Select';
import { getStagedImportCache, setStagedImportCache, setStagedImportPurpose } from '../../lib/settingsCache';
import { DocumentVersions } from './DocumentVersions';
import {
  BATCH_ANALYSIS_STATE_LABEL,
  BATCH_ISSUE_LABEL,
  BATCH_ITEM_STATE_LABEL,
  formatGapReasonDisplay,
  itemStateTone,
  PARTIAL_IMPORT_TOOLTIP,
  resolveItemGapReasons,
  sortBatchItems,
  summarizeBatchCounts,
} from './importGapHelpers';
import { memoryStateLabel, useImportMemory } from './useImportMemory';

export { sortBatchItems };

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${Math.max(0, bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1048576).toFixed(2)} MB`;
}

export function BatchOverviewList({
  overviews,
  activeId,
  onSelect,
}: {
  overviews: BatchOverview[];
  activeId: string | null;
  onSelect: (id: string) => void;
}) {
  if (!overviews.length) return null;
  return (
    <div className="batch-list">
      <h4>后台资料批次</h4>
      {overviews.map(b => {
        const counts = summarizeBatchCounts(b.counts);
        return (
          <div className="batch-overview" key={b.id} data-batch-overview={b.id}>
            <button
              type="button"
              className="btn-secondary"
              aria-pressed={activeId === b.id}
              onClick={() => onSelect(b.id)}
            >
              {b.receipt_recovered ? '恢复的接收回执 · ' : ''}
              {new Date(b.created_ms).toLocaleString()} · {b.expected} 份
            </button>
            {b.cancelled ? (
              <span className="muted">已取消</span>
            ) : (
              <div className="batch-overview-stats" role="status">
                <span>已读取 {counts.parsed}</span>
                <span aria-hidden="true">·</span>
                <span
                  className={counts.partial > 0 ? 'batch-stat-partial' : undefined}
                  title={PARTIAL_IMPORT_TOOLTIP}
                >
                  部分提取 {counts.partial}
                </span>
                <span aria-hidden="true">·</span>
                <span className={counts.failed > 0 ? 'batch-stat-failed' : undefined}>
                  失败 {counts.failed}
                </span>
                <span aria-hidden="true">·</span>
                <span>待处理 {counts.pending}</span>
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
}

export function BatchItemRow({
  item,
  analysis,
  memory,
  retrying = false,
  batchCancelled = false,
  onRetryItem,
  onViewVersions,
}: {
  item: BatchItem;
  analysis?: ImportAnalysis;
  memory?: ImportMemoryJob;
  retrying?: boolean;
  batchCancelled?: boolean;
  onRetryItem?: (item: BatchItem) => void;
  onViewVersions?: (source: BatchItem['source']) => void;
}) {
  const { warnings, infos } = resolveItemGapReasons(item);
  const stateText =
    analysis && item.state === 'parsed'
      ? '文字已读取'
      : (BATCH_ITEM_STATE_LABEL[item.state] || '状态待核对');
  const tone = itemStateTone(item.state);
  const canRetryItem = Boolean(
    onRetryItem &&
      !batchCancelled &&
      (item.state === 'failed' || item.state === 'partial'),
  );
  const canViewVersions = Boolean(
    onViewVersions &&
      item.metadata &&
      item.result &&
      ['txt', 'markdown', 'docx', 'pdf'].includes(item.metadata.format),
  );

  return (
    <li className="batch-item-row" data-state={item.state} data-analysis={analysis?.state || ''}>
      <div className="batch-item-top">
        <span className="batch-item-name">{item.metadata?.name || '不可用的资料'}</span>
        <div className="batch-item-status-group">
          <span
            className="batch-item-state-pill"
            data-tone={tone}
            title={item.state === 'partial' ? PARTIAL_IMPORT_TOOLTIP : undefined}
          >
            {stateText}
          </span>
          {item.result && (
            <span className="batch-item-units">已提取 {item.result.units} 个片段</span>
          )}
          {canRetryItem && (
            <button
              type="button"
              className={`batch-item-retry-btn${item.state === 'failed' ? ' is-failed' : ''}`}
              data-testid="batch-item-retry-btn"
              disabled={retrying}
              title={item.state === 'failed' ? '仅重新解析此失败文件' : '重新尝试完整解析此文件'}
              onClick={() => onRetryItem!(item)}
            >
              <RotateCw size={12} strokeWidth={2} className={retrying ? 'is-spinning' : undefined} aria-hidden="true" />
              <span>{retrying ? '重试中…' : '重试'}</span>
            </button>
          )}
          {canViewVersions && (
            <button
              type="button"
              className="btn-ghost batch-item-version-btn"
              onClick={() => onViewVersions!(item.source)}
            >
              查看版本线索
            </button>
          )}
        </div>
      </div>

      {warnings.length > 0 && (
        <ul className="batch-gap-list" aria-label="部分提取原因">
          {warnings.map((reason, idx) => {
            const display = formatGapReasonDisplay(reason);
            return (
              <li
                key={`${reason.code}-${idx}`}
                className="batch-gap-pill"
                data-severity="warning"
                data-gap-code={reason.code}
                title={PARTIAL_IMPORT_TOOLTIP}
              >
                <AlertTriangle size={12} strokeWidth={1.85} aria-hidden="true" />
                <span>{display.text}</span>
              </li>
            );
          })}
        </ul>
      )}

      {infos.length > 0 && (
        <details className="batch-gap-notes" data-severity="info">
          <summary
            className="batch-gap-notes-summary"
            title="正文已提取，点击查看跳过的非正文或格式转换说明"
          >
            <Info size={12} strokeWidth={1.85} aria-hidden="true" />
            <span>提取说明（{infos.length}）</span>
          </summary>
          <ul className="batch-gap-list batch-gap-list-info" aria-label="提取说明">
            {infos.map((reason, idx) => {
              const display = formatGapReasonDisplay(reason);
              return (
                <li
                  key={`${reason.code}-${idx}`}
                  className="batch-gap-pill"
                  data-severity="info"
                  data-gap-code={reason.code}
                  title={display.title}
                >
                  <span>{display.text}</span>
                </li>
              );
            })}
          </ul>
        </details>
      )}

      {analysis && (
        <div className="batch-item-meta">
          {BATCH_ANALYSIS_STATE_LABEL[analysis.state]}
          {analysis.result &&
            ` · ${analysis.result.processed_units} 段已分析 / ${analysis.result.skipped_units} 段未覆盖 / ${analysis.result.candidates} 项候选`}
        </div>
      )}
      {memory && (
        <div className="batch-item-meta" data-memory-state={memory.state}>
          {memoryStateLabel[memory.state]}
          {memory.result &&
            ` · ${memory.result.processed_chunks}/${memory.result.input_chunks} 片段 · ${memory.result.facts + memory.result.entity_mentions + memory.result.already_present} 项候选 · ${memory.result.model}`}
        </div>
      )}
    </li>
  );
}

export function BatchImports({
  connected,
  ready,
  onChanged,
  onStartFolderImport,
  headerTitle = '导入本地资料',
  headerDescription = '选择工作文件夹进入对话式分层整理（自动识别项目、知识与过滤杂项），或选择单个/多个本地文件直接导入。',
  headerAlerts,
}: {
  connected: boolean;
  ready: boolean;
  onChanged: () => Promise<void>;
  onStartFolderImport?: () => void;
  headerTitle?: string;
  headerDescription?: string;
  headerAlerts?: ReactNode;
}) {
  const initialStaged = getStagedImportCache();
  const [selection, setSelection] = useState<BatchSelection | null>(initialStaged?.selection ?? null);
  const [purpose, setPurpose] = useState<ImportUse>(initialStaged?.purpose ?? 'background');
  const [choosing, setChoosing] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const [overviews, setOverviews] = useState<BatchOverview[]>([]);
  const [detail, setDetail] = useState<ImportBatch | null>(null);
  const [active, setActive] = useState<string | null>(null);
  const [page, setPage] = useState(0);
  const alive = useRef(true);
  const pickingRef = useRef(false);
  const [analyses, setAnalyses] = useState<ImportAnalysis[]>([]);
  const organization = useImportMemory(active, connected);
  const [versionSource, setVersionSource] = useState<ImportBatch['items'][number]['source'] | null>(null);
  const [retryingItems, setRetryingItems] = useState<Record<string, boolean>>({});

  const sortedDetailItems = useMemo(
    () => (detail ? sortBatchItems(detail.items) : []),
    [detail],
  );

  useEffect(() => setVersionSource(null), [active]);

  useEffect(() => {
    setAnalyses([]);
    if (!active || !connected) return;
    let live = true;
    let inFlight = false;
    async function update() {
      if (inFlight) return;
      inFlight = true;
      try {
        const v = await request({ kind: 'get_import_analysis', batch: active! });
        if (live && v.kind === 'import_analysis' && v.batch === active) setAnalyses(v.items);
      } catch {
        if (live) setAnalyses([]);
      } finally {
        inFlight = false;
      }
    }
    void update();
    const timer = setInterval(() => void update(), 1000);
    return () => {
      live = false;
      clearInterval(timer);
    };
  }, [active, connected]);

  async function retryAnalysis(batch: string) {
    setError('');
    try {
      const v = await request({ kind: 'retry_import_analysis', batch });
      if (alive.current && v.kind === 'import_analysis' && v.batch === active) setAnalyses(v.items);
    } catch (e) {
      if (alive.current) setError((e as Error).message);
    }
  }

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (!connected) return;
    let live = true;
    let inFlight = false;
    const update = async () => {
      if (inFlight) return;
      inFlight = true;
      try {
        const v = await request({ kind: 'get_import_batches' });
        if (live && v.kind === 'import_batches') {
          setOverviews(v.batches);
          if (!v.batches.length) setDetail(null);
        }
      } catch (e) {
        if (live) setError((e as Error).message);
      } finally {
        inFlight = false;
      }
    };
    void update();
    const timer = setInterval(() => void update(), 2000);
    return () => {
      live = false;
      clearInterval(timer);
    };
  }, [connected]);

  useEffect(() => {
    if (!active || !connected) {
      if (!active) setDetail(null);
      return;
    }
    let live = true;
    let inFlight = false;
    const update = async () => {
      if (inFlight) return;
      inFlight = true;
      try {
        const v = await request({ kind: 'get_import_batch_progress', batch: active });
        if (live && v.kind === 'import_batch_progress') setDetail(v.batch);
      } catch (e) {
        if (live) {
          setDetail(null);
          setError((e as Error).message);
        }
      } finally {
        inFlight = false;
      }
    };
    void update();
    const timer = setInterval(() => void update(), 1000);
    return () => {
      live = false;
      clearInterval(timer);
    };
  }, [active, connected]);

  async function choose(folder: boolean) {
    if (pickingRef.current || choosing || saving || !connected || selection) return;
    pickingRef.current = true;
    setChoosing(true);
    setError('');
    try {
      const v = await request({ kind: 'choose_import_batch', folder });
      if (v.kind !== 'import_batch_selected') throw Error('资料选择回执无法核对。');
      if (v.selection) {
        setStagedImportCache(v.selection, purpose);
        if (alive.current) setSelection(v.selection);
      }
    } catch (e) {
      if (alive.current) setError((e as Error).message);
    } finally {
      pickingRef.current = false;
      if (alive.current) setChoosing(false);
    }
  }

  async function discard() {
    if (!selection) return;
    try {
      await request({ kind: 'discard_import_batch', batch: selection.id });
      setStagedImportCache(null);
      setSelection(null);
      setError('');
    } catch (e) {
      setStagedImportCache(null);
      setSelection(null);
      setError((e as Error).message);
    }
  }

  async function adopt() {
    if (!selection || saving) return;
    setSaving(true);
    setError('');
    try {
      const settings = await request({ kind: 'get_memory_settings' });
      if (settings.kind !== 'memory_settings') throw Error('请先核对记忆设置。');
      const v = await request({
        kind: 'adopt_import_batch',
        batch: selection.id,
        purpose,
        expected_policy: settings.settings.policy_revision,
      });
      if (v.kind !== 'import_batch_progress') throw Error('批次保存回执无法核对。');
      setStagedImportCache(null);
      if (alive.current) {
        setSelection(null);
        setActive(v.batch.id);
        setDetail(v.batch);
        setPage(0);
      }
    } catch (e) {
      if (alive.current) setError((e as Error).message);
    } finally {
      if (alive.current) {
        setSaving(false);
        await onChanged().catch(() => {});
      }
    }
  }

  async function control(batch: string, retry: boolean) {
    setError('');
    try {
      const v = await request({
        kind: retry ? 'retry_import_batch' : 'cancel_import_batch',
        batch,
      });
      if (v.kind === 'import_batch_progress') {
        setActive(batch);
        setDetail(v.batch);
      }
    } catch (e) {
      setError((e as Error).message);
    }
  }

  async function handleRetrySingleItem(batchId: string, item: BatchItem) {
    if (retryingItems[item.id]) return;
    setError('');
    setRetryingItems(prev => ({ ...prev, [item.id]: true }));
    try {
      const updated = await retryImportItem(batchId, item.source);
      if (alive.current) {
        setDetail(updated);
        toast.success(`已重新加入解析队列：${item.metadata?.name || '该资料'}`);
      }
    } catch (e) {
      const msg = (e as Error).message || '单项重试失败';
      if (alive.current) {
        setError(msg);
        toast.error(msg);
      }
    } finally {
      if (alive.current) {
        setRetryingItems(prev => {
          const next = { ...prev };
          delete next[item.id];
          return next;
        });
      }
    }
  }

  function handleSelectBatch(batchId: string) {
    setActive(prev => (prev === batchId ? null : batchId));
    setPage(0);
  }

  return (
    <div className="batch-imports">
      <div className="settings-card-head import-unified-head">
        <div>
          <h2 id="import-tray-title">{headerTitle}</h2>
          <p>{headerDescription}</p>
        </div>
        <div className="setting-row-right import-unified-actions">
          <button
            type="button"
            className="btn-primary"
            data-testid="import-folder-primary-btn"
            disabled={!connected || choosing || saving || !!selection}
            onClick={() => {
              if (onStartFolderImport) onStartFolderImport();
              else void choose(true);
            }}
          >
            {onStartFolderImport ? '智能整理文件夹' : '选择文件夹'}
          </button>
          <button
            type="button"
            className="btn-secondary"
            data-testid="import-files-secondary-btn"
            disabled={!connected || choosing || saving || !!selection}
            onClick={() => void choose(false)}
          >
            选择文件
          </button>
        </div>
      </div>

      {headerAlerts}

      {choosing && (
        <p className="muted" role="status">
          正在选择和核对本地资料…
        </p>
      )}

      {selection && (
        <div className="batch-preview">
          <p>
            {selection.files.length} 份待导入 · {selection.duplicate_files} 份重复
            {selection.issues.length > 0 ? ` · ${selection.issues.length} 项选择问题` : ''} ·{' '}
            {formatBytes(selection.total_bytes)}
          </p>
          {selection.truncated && (
            <p role="alert">已达到选择上限，清单不完整。请分批选择。</p>
          )}
          <details className="settings-disclosure">
            <summary>核对清单与选择问题</summary>
            <ul className="settings-disclosure-list">
              {selection.files.slice(0, 100).map(f => (
                <li key={f.id}>
                  <span>
                    {f.name} · {f.format} · {f.bytes} 字节 · 修改时间{' '}
                    {f.modified_at ? new Date(f.modified_at.utc).toLocaleString() : '未知'}
                    {f.aliases.length > 0 && ` · ${f.aliases.length} 个相同字节别名`}
                  </span>
                </li>
              ))}
              {selection.issues.slice(0, 100).map((i, n) => (
                <li key={`issue-${n}`}>
                  <span>
                    {i.name}：{BATCH_ISSUE_LABEL[i.code] || `无法选择（${i.code}）`}
                  </span>
                </li>
              ))}
            </ul>
            {selection.files.length > 100 && (
              <p className="muted">预览前 100 份；全部清单将在保存后按页显示。</p>
            )}
          </details>
          <div className="import-actions">
            <label style={{ display: 'inline-flex', alignItems: 'center', gap: 8, fontSize: 13 }}>
              批量资料用途
              <UiSelect
                ariaLabel="批量资料用途"
                value={purpose}
                disabled={saving}
                onValueChange={v => {
                  const next = v as ImportUse;
                  setPurpose(next);
                  setStagedImportPurpose(next);
                }}
                options={[
                  { value: 'background', label: '加入长期工作背景' },
                  { value: 'template', label: '作为工作模板保存' },
                ]}
              />
            </label>
          </div>
          <p className="muted">
            需开启工作记忆。文件修改时间保留为资料元数据，原始业务发生时间保持未知。选择清单十分钟后释放。
          </p>
          <div className="import-actions">
            <button
              type="button"
              className="btn-primary"
              disabled={!ready || saving || !selection.files.length}
              onClick={() => void adopt()}
            >
              {saving ? '正在保存原件…' : '确认用途并在后台读取'}
            </button>
            <button
              type="button"
              className="btn-secondary"
              disabled={saving}
              onClick={() => void discard()}
            >
              移除这批待选资料
            </button>
          </div>
        </div>
      )}

      <BatchOverviewList overviews={overviews} activeId={active} onSelect={handleSelectBatch} />

      {detail && (
        <div className="batch-detail" data-batch={detail.id}>
          {detail.receipt_recovered && (
            <p className="muted">
              此为从已有资料恢复的接收回执；未重新导入。原导入操作 ID、文件修改时间和解析耗时未知，业务发生时间仍按来源核对。
            </p>
          )}
          <p className="muted" role="status">
            {detail.cancelled ? '此批次已取消。' : '后台进度会自动更新。'}
            读取、记忆整理和交办分析分别显示进度；候选保留来源，业务含义仍需核对。
          </p>
          {organization.error && (
            <p role="alert" className="settings-error">
              {organization.error}
            </p>
          )}
          <div className="import-actions">
            <button
              type="button"
              className="btn-secondary"
              disabled={
                detail.cancelled ||
                !organization.items.some(i => ['failed', 'partial'].includes(i.state))
              }
              onClick={() => void organization.retry()}
            >
              重试记忆整理
            </button>
            <button
              type="button"
              className="btn-secondary"
              disabled={
                detail.cancelled ||
                !detail.items.some(i => ['failed', 'partial'].includes(i.state))
              }
              onClick={() => void control(detail.id, true)}
            >
              重试读取
            </button>
            <button
              type="button"
              className="btn-secondary"
              disabled={
                detail.cancelled ||
                !analyses.some(i => ['failed', 'partial'].includes(i.state))
              }
              onClick={() => void retryAnalysis(detail.id)}
            >
              重试交办分析
            </button>
            <button
              type="button"
              className="btn-ghost"
              disabled={detail.cancelled}
              onClick={() => void control(detail.id, false)}
            >
              取消剩余处理
            </button>
          </div>
          <ol className="batch-detail-list" start={page * 50 + 1}>
            {sortedDetailItems.slice(page * 50, page * 50 + 50).map(item => {
              const analysis = item.metadata
                ? analyses.find(
                    a =>
                      a.item === item.id &&
                      a.source_revision.revision_id === item.result?.revision.revision_id,
                  )
                : undefined;
              const memory = item.metadata
                ? organization.items.find(
                    m =>
                      m.item === item.id &&
                      m.source_revision.revision_id === item.result?.revision.revision_id,
                  )
                : undefined;
              return (
                <BatchItemRow
                  key={item.id}
                  item={item}
                  analysis={analysis}
                  memory={memory}
                  retrying={Boolean(retryingItems[item.id])}
                  batchCancelled={detail.cancelled}
                  onRetryItem={target => void handleRetrySingleItem(detail.id, target)}
                  onViewVersions={setVersionSource}
                />
              );
            })}
          </ol>
          {versionSource &&
            detail.items.some(
              i =>
                i.metadata &&
                i.result &&
                i.source.stream_id === versionSource.stream_id &&
                i.source.device_id === versionSource.device_id &&
                i.source.sequence === versionSource.sequence,
            ) && (
              <DocumentVersions source={versionSource} onClose={() => setVersionSource(null)} />
            )}
          {analyses.some(a => a.result?.processing_warnings?.includes('background_cpu_execution')) && (
            <p className="muted">交办分析使用本机 CPU，可继续对话。</p>
          )}
          {detail.items.length > 50 && (
            <div className="import-actions">
              <button
                type="button"
                disabled={page === 0}
                onClick={() => setPage(p => p - 1)}
              >
                上一页
              </button>
              <span>
                {page + 1}/{Math.ceil(detail.items.length / 50)}
              </span>
              <button
                type="button"
                disabled={(page + 1) * 50 >= detail.items.length}
                onClick={() => setPage(p => p + 1)}
              >
                下一页
              </button>
            </div>
          )}
        </div>
      )}

      {error && (
        <p role="alert" className="settings-error">
          {error}
        </p>
      )}
    </div>
  );
}

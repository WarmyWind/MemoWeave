import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  CheckCircle2,
  ChevronDown,
  FolderKanban,
  FolderOpen,
  FolderSearch,
  GitMerge,
  Loader2,
  Network,
  Sparkles,
  X,
} from 'lucide-react';
import { toast } from 'sonner';
import {
  analyzeFolderForImport,
  executeFolderImportPlan,
  pickLocalFolder,
  request,
  type FolderGroupOverride,
  type FolderImportExecutionResult,
  type FolderImportPlan,
  type ImportBatch,
} from '../../bridge';
import { InlineAlert } from '../../components/ui/InlineAlert';
import { WeaveLogo } from '../chat/WeaveLogo';
import {
  buildInitialFolderAnswers,
  computeFolderPlanMetrics,
  formatExecutionSummaryLine,
  formatFolderBytes,
  IMPORTANCE_LABEL,
  isFolderClusterAutoIsolated,
  partitionClusterSections,
  resolveInitialFolderImportStage,
  summarizeLiveBatchProgress,
  type FolderImportStage,
  type FolderImportTriggerSpec,
} from './folderImportHelpers';
import './folder-import.css';

export type FolderImportTriggerRequest = FolderImportTriggerSpec;

export interface ConversationalFolderImportCardProps {
  stage: FolderImportStage;
  scanningPath?: string;
  pathDraft?: string;
  plan?: FolderImportPlan | null;
  answers?: Record<string, string>;
  excludedGroupIds?: Record<string, boolean>;
  result?: FolderImportExecutionResult | null;
  liveBatch?: ImportBatch | null;
  error?: string;
  busy?: boolean;
  defaultClustersOpen?: boolean;
  onPathDraftChange?: (next: string) => void;
  onAnalyzePath?: (path: string) => void;
  onPickNativeFolder?: () => void;
  onSelectAnswer?: (questionId: string, optionId: string) => void;
  onToggleGroupInclude?: (groupId: string, include: boolean) => void;
  onConfirmExecute?: () => void;
  onOpenGraphHierarchy?: (rootNodeId: string) => void;
  onClose?: () => void;
}

export function ConversationalFolderImportCard({
  stage,
  scanningPath = '',
  pathDraft = '',
  plan = null,
  answers = {},
  excludedGroupIds = {},
  result = null,
  liveBatch = null,
  error = '',
  busy = false,
  defaultClustersOpen = false,
  onPathDraftChange,
  onAnalyzePath,
  onPickNativeFolder,
  onSelectAnswer,
  onToggleGroupInclude,
  onConfirmExecute,
  onOpenGraphHierarchy,
  onClose,
}: ConversationalFolderImportCardProps) {
  const metrics = useMemo(() => (plan ? computeFolderPlanMetrics(plan) : null), [plan]);
  const sections = useMemo(() => (plan ? partitionClusterSections(plan.groups) : []), [plan]);
  const liveProgress = useMemo(() => summarizeLiveBatchProgress(liveBatch), [liveBatch]);

  const stageLabel =
    stage === 'scanning'
      ? '正在扫描目录结构…'
      : stage === 'preview' && plan
        ? `目录体检完成（耗时 ${plan.scan_elapsed_ms} ms）`
        : stage === 'executing'
          ? '正在构建分层知识图谱…'
          : stage === 'completed'
            ? '分层整理与图谱入库完成'
            : stage === 'error'
              ? '目录整理遇到问题'
              : '智能整理本地文件夹';

  const stageTone =
    stage === 'completed' ? 'positive' : stage === 'error' ? 'warning' : undefined;

  return (
    <article
      className="chat-message"
      data-testid="conversational-folder-import-card"
      data-stage={stage}
    >
      <div className="chat-ai-row">
        <span className="chat-ai-avatar" aria-hidden="true">
          <WeaveLogo size={14} />
        </span>
        <div className="chat-ai-body">
          <section className="fi-card" aria-label="对话式文件夹智能整理">
            <header className="fi-card-head">
              <div className="fi-card-head-main">
                <div className="fi-card-title-row">
                  <span className="fi-stage-badge" data-tone={stageTone}>
                    {stage === 'scanning' || stage === 'executing' ? (
                      <Loader2 size={12} className="fi-spin" aria-hidden="true" />
                    ) : stage === 'completed' ? (
                      <CheckCircle2 size={12} strokeWidth={2} aria-hidden="true" />
                    ) : (
                      <FolderSearch size={12} strokeWidth={1.9} aria-hidden="true" />
                    )}
                    <span>{stageLabel}</span>
                  </span>
                  {plan && <span className="fi-root-name">{plan.root_name}</span>}
                </div>
                {plan && (
                  <span className="fi-root-path" title={plan.root_path}>
                    {plan.root_path} · 共 {formatFolderBytes(plan.total_bytes)}
                  </span>
                )}
              </div>

              <div className="fi-head-actions">
                {onPickNativeFolder && stage !== 'scanning' && stage !== 'executing' && (
                  <button
                    type="button"
                    className="btn-secondary"
                    disabled={busy}
                    onClick={onPickNativeFolder}
                  >
                    <FolderOpen size={13} strokeWidth={1.8} aria-hidden="true" />
                    <span>{plan ? '重新选择文件夹' : '浏览选择文件夹'}</span>
                  </button>
                )}
                {onClose && (
                  <button
                    type="button"
                    className="btn-ghost"
                    aria-label="收起文件夹整理卡片"
                    onClick={onClose}
                  >
                    <X size={14} strokeWidth={1.8} aria-hidden="true" />
                  </button>
                )}
              </div>
            </header>

            {stage === 'scanning' && (
              <div className="fi-scanning-row" role="status">
                <Loader2 size={16} className="fi-spin" aria-hidden="true" />
                <div>
                  <strong>正在扫描目录结构…</strong>
                  {scanningPath && (
                    <div className="fi-root-path" style={{ marginTop: 2 }}>
                      {scanningPath}
                    </div>
                  )}
                </div>
              </div>
            )}

            {(stage === 'input' || stage === 'error') && (
              <>
                <p className="fi-summary">
                  选择本地工作文件夹，织记将以只读方式秒级完成目录体检，自动识别推进项目、知识资料、跨目录同名归并、超 100MB 大文件与缓存杂项，并通过预设选项与你快速确认。
                </p>
                <form
                  className="fi-path-form"
                  onSubmit={e => {
                    e.preventDefault();
                    if (pathDraft.trim() && onAnalyzePath) onAnalyzePath(pathDraft.trim());
                  }}
                >
                  <input
                    type="text"
                    className="fi-path-input"
                    aria-label="本地文件夹路径"
                    placeholder="也可直接输入或粘贴本地目录路径，如 C:\Work\项目资料"
                    value={pathDraft}
                    disabled={busy}
                    onChange={e => onPathDraftChange?.(e.target.value)}
                  />
                  <button
                    type="submit"
                    className="btn-primary"
                    disabled={busy || !pathDraft.trim()}
                  >
                    <Sparkles size={13} strokeWidth={1.9} aria-hidden="true" />
                    <span>{stage === 'error' ? '重试体检' : '开始体检'}</span>
                  </button>
                </form>
              </>
            )}

            {error && (
              <InlineAlert tone="warning" message={error} />
            )}

            {/* Stage 1 + Stage 2: Triage Preview + Multi-Option Clarification Questions */}
            {plan && metrics && (stage === 'preview' || stage === 'executing') && (
              <>
                {plan.summary && <p className="fi-summary">{plan.summary}</p>}

                <div className="fi-metrics-grid" role="list" aria-label="目录体检指标">
                  <div className="fi-metric-pill" role="listitem">
                    <span>目录数</span>
                    <strong>{metrics.dirs.toLocaleString()}</strong>
                  </div>
                  <div className="fi-metric-pill" role="listitem">
                    <span>文件数</span>
                    <strong>{metrics.files.toLocaleString()}</strong>
                  </div>
                  <div className="fi-metric-pill" data-tone="accent" role="listitem">
                    <span>推进项目</span>
                    <strong>{metrics.projects}</strong>
                  </div>
                  <div className="fi-metric-pill" data-tone="accent" role="listitem">
                    <span>知识资料</span>
                    <strong>{metrics.knowledge}</strong>
                  </div>
                  <div className="fi-metric-pill" data-tone={metrics.merged > 0 ? 'accent' : undefined} role="listitem">
                    <span>跨目录归并</span>
                    <strong>{metrics.merged}</strong>
                  </div>
                  <div className="fi-metric-pill" data-tone={metrics.largeFiles > 0 ? 'warning' : undefined} role="listitem">
                    <span>超 {metrics.largeThresholdMb}MB 大文件</span>
                    <strong>{metrics.largeFiles}</strong>
                  </div>
                  <div className="fi-metric-pill" role="listitem">
                    <span>已隔离缓存/杂项</span>
                    <strong>{metrics.noiseFiles.toLocaleString()}</strong>
                  </div>
                </div>

                {sections.length > 0 && (
                  <details
                    className="fi-clusters-disclosure"
                    open={defaultClustersOpen || undefined}
                    data-testid="fi-clusters-preview"
                  >
                    <summary>
                      <span>
                        查看分层聚类预览（共 {plan.groups.length} 个主题组 · 可解析 {plan.parseable_files.toLocaleString()} 份文档）
                      </span>
                      <ChevronDown size={15} strokeWidth={1.8} aria-hidden="true" />
                    </summary>
                    <div className="fi-clusters-body">
                      {sections.map(section => (
                        <div key={section.key} className="fi-cluster-section" data-category={section.key}>
                          <div className="fi-cluster-section-head">
                            <span>{section.label}</span>
                            <span>{section.groups.length} 组</span>
                          </div>
                          <ul className="fi-cluster-list">
                            {section.groups.map(group => {
                              const autoIsolated = isFolderClusterAutoIsolated(group, answers);
                              const excluded = !autoIsolated && Boolean(excludedGroupIds[group.id]);
                              const impLabel = IMPORTANCE_LABEL[group.importance] ?? '中';
                              return (
                                <li
                                  key={group.id}
                                  className={`fi-cluster-row${excluded ? ' is-excluded' : ''}${autoIsolated ? ' is-auto-isolated' : ''}`}
                                  data-group-id={group.id}
                                  data-auto-isolated={autoIsolated ? 'true' : undefined}
                                >
                                  <div className="fi-cluster-row-top">
                                    <div className="fi-cluster-name-group">
                                      <span className="fi-cluster-name">{group.canonical_name}</span>
                                      <span
                                        className="fi-importance-badge"
                                        data-importance={group.importance}
                                        title={`重要度：${impLabel}`}
                                      >
                                        重要度：{impLabel}
                                      </span>
                                      {group.dominant_period && (
                                        <span
                                          className={`fi-period-badge ${group.is_historical ? 'is-historical' : 'is-recent'}`}
                                          data-testid={`fi-period-badge-${group.id}`}
                                          title={`文件工作时段：${group.dominant_period}${group.is_historical ? '（历史阶段）' : '（近期）'}`}
                                        >
                                          {group.dominant_period} · {group.is_historical ? '历史阶段' : '近期'}
                                        </span>
                                      )}
                                      {group.large_file_count > 0 && (
                                        <span className="settings-pill" data-tone="warning">
                                          含 {group.large_file_count} 个大文件
                                        </span>
                                      )}
                                    </div>
                                    <div className="fi-cluster-counts">
                                      <span>
                                        {group.file_count} 份（可解析 {group.parseable_count}） · {formatFolderBytes(group.total_bytes)}
                                      </span>
                                      {autoIsolated ? (
                                        <span className="fi-group-auto-isolated">已自动隔离</span>
                                      ) : (
                                        onToggleGroupInclude && (
                                          <button
                                            type="button"
                                            className="fi-cluster-toggle-btn"
                                            disabled={busy || stage === 'executing'}
                                            onClick={() => onToggleGroupInclude(group.id, excluded)}
                                          >
                                            {excluded ? '恢复纳入' : '本次跳过'}
                                          </button>
                                        )
                                      )}
                                    </div>
                                  </div>
                                  {group.merged_from.length > 1 && (
                                    <div className="fi-merged-tags">
                                      <GitMerge size={12} strokeWidth={1.9} aria-hidden="true" />
                                      <span>跨目录归并：</span>
                                      {group.merged_from.map(src => (
                                        <span key={src} className="fi-merged-tag">{src}</span>
                                      ))}
                                    </div>
                                  )}
                                  {group.rationale && (
                                    <div className="fi-cluster-rationale">{group.rationale}</div>
                                  )}
                                </li>
                              );
                            })}
                          </ul>
                        </div>
                      ))}
                    </div>
                  </details>
                )}

                {plan.questions.length > 0 && (
                  <div className="fi-questions-section" data-testid="fi-questions-section">
                    <div className="fi-questions-heading">
                      <span>整理策略确认（共 {plan.questions.length} 项）</span>
                      <small>已默认选中推荐策略，点击任意预设卡片即可一键切换</small>
                    </div>

                    {plan.questions.map((question, qIdx) => {
                      const selectedOptionId =
                        answers[question.id] ??
                        question.options.find(o => o.recommended)?.id ??
                        question.options[0]?.id ??
                        '';
                      return (
                        <div
                          key={question.id}
                          className="fi-question-card"
                          data-question-id={question.id}
                        >
                          <div className="fi-question-head">
                            <strong>
                              {qIdx + 1}. {question.title}
                            </strong>
                            {question.detail && <p>{question.detail}</p>}
                          </div>

                          {question.examples.length > 0 && (
                            <div className="fi-question-examples" aria-label="涉及示例">
                              {question.examples.slice(0, 6).map((ex, i) => (
                                <span key={`${question.id}-ex-${i}`} className="fi-example-chip" title={ex}>
                                  {ex}
                                </span>
                              ))}
                            </div>
                          )}

                          <div
                            className="fi-question-options"
                            role="radiogroup"
                            aria-label={question.title}
                          >
                            {question.options.map(option => {
                              const isSelected = selectedOptionId === option.id;
                              return (
                                <button
                                  key={option.id}
                                  type="button"
                                  className="fi-option-btn"
                                  aria-pressed={isSelected}
                                  data-option-id={option.id}
                                  disabled={busy || stage === 'executing'}
                                  onClick={() => onSelectAnswer?.(question.id, option.id)}
                                >
                                  <span className="fi-option-label-row">
                                    <span className="fi-option-label">{option.label}</span>
                                    {option.recommended && (
                                      <span className="fi-rec-badge">推荐</span>
                                    )}
                                  </span>
                                  {option.description && (
                                    <span className="fi-option-desc">{option.description}</span>
                                  )}
                                </button>
                              );
                            })}
                          </div>
                        </div>
                      );
                    })}
                  </div>
                )}

                <div className="fi-actions-footer">
                  <span className="fi-actions-footer-note">
                    全程只读源目录，不会移动、改名或修改你的原始磁盘文件。
                  </span>
                  <div className="fi-actions-footer-btns">
                    {onClose && (
                      <button
                        type="button"
                        className="btn-ghost"
                        disabled={busy || stage === 'executing'}
                        onClick={onClose}
                      >
                        取消
                      </button>
                    )}
                    <button
                      type="button"
                      className="btn-primary"
                      data-testid="fi-confirm-execute-btn"
                      disabled={busy || stage === 'executing'}
                      onClick={onConfirmExecute}
                    >
                      {stage === 'executing' ? (
                        <>
                          <Loader2 size={14} className="fi-spin" aria-hidden="true" />
                          <span>正在构建分层知识图谱…</span>
                        </>
                      ) : (
                        <>
                          <Sparkles size={14} strokeWidth={1.9} aria-hidden="true" />
                          <span>确认方案并开始分层整理</span>
                        </>
                      )}
                    </button>
                  </div>
                </div>
              </>
            )}

            {/* Stage 3: Hierarchical Knowledge Graph Completion & Live Batch Progress */}
            {stage === 'completed' && result && (
              <>
                <div className="fi-complete-summary" role="status" data-testid="fi-complete-summary">
                  {formatExecutionSummaryLine(result)}
                </div>

                {result.summary && <p className="fi-summary">{result.summary}</p>}

                {result.hierarchy_preview.length > 0 && (
                  <ul className="fi-hierarchy-list" aria-label="已建立的知识图谱层级">
                    {result.hierarchy_preview.slice(0, 8).map(node => (
                      <li key={node.id} className="fi-hierarchy-item">
                        <div className="fi-hierarchy-item-top">
                          <div className="fi-cluster-name-group">
                            <FolderKanban size={13} strokeWidth={1.85} aria-hidden="true" />
                            <span className="fi-cluster-name">{node.title}</span>
                            <span
                              className="fi-importance-badge"
                              data-importance={node.importance}
                            >
                              {IMPORTANCE_LABEL[node.importance] ?? node.importance}
                            </span>
                          </div>
                          <span className="fi-cluster-counts">{node.file_count} 份关联资料</span>
                        </div>
                        {node.merged_from.length > 1 && (
                          <div className="fi-merged-tags">
                            <GitMerge size={11} strokeWidth={1.9} aria-hidden="true" />
                            {node.merged_from.map(m => (
                              <span key={m} className="fi-merged-tag">{m}</span>
                            ))}
                          </div>
                        )}
                        {node.children.length > 0 && (
                          <div className="fi-hierarchy-children">
                            {node.children.slice(0, 6).map(child => (
                              <span key={child} className="fi-example-chip">{child}</span>
                            ))}
                          </div>
                        )}
                      </li>
                    ))}
                  </ul>
                )}

                {result.batch_id && (
                  <div className="fi-batch-progress" data-testid="fi-batch-progress">
                    <div className="fi-batch-progress-head">
                      <strong>
                        {liveProgress?.finished ? '后台文档深度解析已完成' : '后台文档深度解析进行中'}
                      </strong>
                      <span>
                        {liveProgress
                          ? `已读取 ${liveProgress.parsed} · 部分提取 ${liveProgress.partial} · 失败 ${liveProgress.failed} · 共 ${liveProgress.total} 份 (${liveProgress.percent}%)`
                          : `已按优先级入队 ${result.queued_for_parse} 份文档，正在启动解析…`}
                      </span>
                    </div>
                    <div className="fi-progress-track" role="progressbar" aria-valuenow={liveProgress?.percent ?? 12} aria-valuemin={0} aria-valuemax={100}>
                      <div
                        className={`fi-progress-fill${liveProgress?.finished ? ' is-done' : ''}`}
                        style={{ width: `${liveProgress?.percent ?? 12}%` }}
                      />
                    </div>
                  </div>
                )}

                <div className="fi-actions-footer">
                  <span className="fi-actions-footer-note">
                    {result.queue_capped
                      ? '已优先入队高重要度文档进行深度解析，完整目录索引均已写入图谱。'
                      : '图谱分层节点与关系已立即可用，可直接在对话中提问或前往图谱浏览。'}
                  </span>
                  <div className="fi-actions-footer-btns">
                    {onOpenGraphHierarchy && (
                      <button
                        type="button"
                        className="btn-primary"
                        data-testid="fi-open-graph-btn"
                        onClick={() => onOpenGraphHierarchy(result.root_node_id)}
                      >
                        <Network size={14} strokeWidth={1.9} aria-hidden="true" />
                        <span>前往图谱查看项目分层</span>
                      </button>
                    )}
                    {onPickNativeFolder && (
                      <button type="button" className="btn-secondary" onClick={onPickNativeFolder}>
                        整理其他文件夹
                      </button>
                    )}
                  </div>
                </div>
              </>
            )}
          </section>
        </div>
      </div>
    </article>
  );
}

/**
 * Stateful Chat-embedded controller for Conversational Folder Import (Track 2a / BUG-1 hardened).
 * Never emits an auto-false visibility effect on mount; dismissed exclusively by explicit user action.
 */
export function ChatFolderImportSession({
  trigger,
  sessionId,
  onOpenGraphNode,
  onCompleted,
  onDismiss,
}: {
  trigger: FolderImportTriggerRequest | null;
  sessionId?: string | null;
  onOpenGraphNode: (nodeId: string) => void;
  onCompleted?: () => void;
  onDismiss?: () => void;
}) {
  const [visible, setVisible] = useState(() => Boolean(trigger));
  const [stage, setStage] = useState<FolderImportStage>(() => resolveInitialFolderImportStage(trigger));
  const [scanningPath, setScanningPath] = useState(() => (trigger?.mode === 'path' ? trigger.path ?? '' : ''));
  const [pathDraft, setPathDraft] = useState(() =>
    trigger?.mode === 'path' ? (trigger.path ?? '') : (trigger?.plan?.root_path ?? ''),
  );
  const [plan, setPlan] = useState<FolderImportPlan | null>(() =>
    trigger?.mode === 'plan' ? (trigger.plan ?? null) : null,
  );
  const [answers, setAnswers] = useState<Record<string, string>>(() =>
    trigger?.mode === 'plan' && trigger.plan ? buildInitialFolderAnswers(trigger.plan) : {},
  );
  const [excludedGroupIds, setExcludedGroupIds] = useState<Record<string, boolean>>({});
  const [result, setResult] = useState<FolderImportExecutionResult | null>(null);
  const [liveBatch, setLiveBatch] = useState<ImportBatch | null>(null);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);

  const mountedRef = useRef(true);
  const pickingRef = useRef(false);
  const lastTriggerNonceRef = useRef<number>(0);

  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);

  const applyPlan = useCallback((nextPlan: FolderImportPlan) => {
    setPlan(nextPlan);
    setPathDraft(nextPlan.root_path);
    setAnswers(buildInitialFolderAnswers(nextPlan));
    setExcludedGroupIds({});
    setResult(null);
    setLiveBatch(null);
    setError('');
    setStage('preview');
  }, []);

  const runAnalyzePath = useCallback(async (targetPath: string) => {
    const clean = targetPath.trim();
    if (!clean) return;
    setVisible(true);
    setStage('scanning');
    setScanningPath(clean);
    setPathDraft(clean);
    setError('');
    setBusy(true);
    try {
      const analyzed = await analyzeFolderForImport(clean);
      if (!mountedRef.current) return;
      applyPlan(analyzed);
    } catch (e) {
      if (!mountedRef.current) return;
      const msg = (e as Error).message || '目录体检失败，请核对路径是否存在';
      setError(msg);
      setStage('error');
      toast.error(msg);
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }, [applyPlan]);

  const runPickNativeFolder = useCallback(async () => {
    if (pickingRef.current) return;
    pickingRef.current = true;
    try {
      const pickedPath = await pickLocalFolder('选择要智能整理的资料文件夹');
      if (!mountedRef.current) return;
      if (!pickedPath) {
        // User cancelled: keep current state undisturbed; if we were only waiting on initial pick, show manual path input
        if (!plan && stage === 'scanning' && !scanningPath) {
          setStage('input');
        }
        return;
      }
      await runAnalyzePath(pickedPath);
    } catch (e) {
      if (!mountedRef.current) return;
      const msg = (e as Error).message || '打开文件夹选择器失败';
      setVisible(true);
      setError(msg);
      setStage('error');
      toast.error(msg);
    } finally {
      pickingRef.current = false;
    }
  }, [plan, stage, scanningPath, runAnalyzePath]);

  useEffect(() => {
    if (!trigger || trigger.nonce === lastTriggerNonceRef.current) return;
    lastTriggerNonceRef.current = trigger.nonce;
    if (trigger.mode === 'plan' && trigger.plan) {
      setVisible(true);
      applyPlan(trigger.plan);
    } else if (trigger.mode === 'path' && trigger.path) {
      setVisible(true);
      void runAnalyzePath(trigger.path);
    } else if (trigger.mode === 'input') {
      setVisible(true);
      setStage('input');
      setError('');
    } else {
      setVisible(true);
      void runPickNativeFolder();
    }
  }, [trigger, applyPlan, runAnalyzePath, runPickNativeFolder]);

  // Poll live batch parsing progress when executeFolderImportPlan returned a batch_id
  useEffect(() => {
    const batchId = result?.batch_id;
    if (stage !== 'completed' || !batchId) return;
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const poll = async () => {
      try {
        const v = await request({ kind: 'get_import_batch_progress', batch: batchId });
        if (!live) return;
        if (v.kind === 'import_batch_progress') {
          setLiveBatch(v.batch);
          const prog = summarizeLiveBatchProgress(v.batch);
          if (prog && prog.finished) return;
        }
      } catch {
        // non-fatal
      }
      if (live) timer = setTimeout(() => void poll(), 1200);
    };
    void poll();
    return () => {
      live = false;
      if (timer) clearTimeout(timer);
    };
  }, [stage, result?.batch_id]);

  async function handleConfirmExecute() {
    if (!plan || busy) return;
    setBusy(true);
    setStage('executing');
    setError('');
    try {
      const overrides: FolderGroupOverride[] = Object.entries(excludedGroupIds)
        .filter(([, excluded]) => excluded)
        .map(([group_id]) => ({ group_id, include: false }));
      const execResult = await executeFolderImportPlan({
        plan_id: plan.plan_id,
        answers,
        group_overrides: overrides.length > 0 ? overrides : undefined,
        session_id: sessionId ?? null,
      });
      if (!mountedRef.current) return;
      setResult(execResult);
      setStage('completed');
      toast.success(
        `已完成「${plan.root_name}」分层整理：新建项目 ${execResult.projects_created} 个，关联文档 ${execResult.documents_linked} 份`,
      );
      onCompleted?.();
    } catch (e) {
      if (!mountedRef.current) return;
      const msg = (e as Error).message || '执行分层整理方案失败';
      setError(msg);
      setStage('preview');
      toast.error(msg);
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  function handleDismiss() {
    setVisible(false);
    onDismiss?.();
  }

  if (!visible) return null;

  return (
    <ConversationalFolderImportCard
      stage={stage}
      scanningPath={scanningPath}
      pathDraft={pathDraft}
      plan={plan}
      answers={answers}
      excludedGroupIds={excludedGroupIds}
      result={result}
      liveBatch={liveBatch}
      error={error}
      busy={busy}
      onPathDraftChange={setPathDraft}
      onAnalyzePath={p => void runAnalyzePath(p)}
      onPickNativeFolder={() => void runPickNativeFolder()}
      onSelectAnswer={(qid, oid) => setAnswers(prev => ({ ...prev, [qid]: oid }))}
      onToggleGroupInclude={(gid, include) =>
        setExcludedGroupIds(prev => {
          const next = { ...prev };
          if (include) delete next[gid];
          else next[gid] = true;
          return next;
        })
      }
      onConfirmExecute={() => void handleConfirmExecute()}
      onOpenGraphHierarchy={rootNodeId => onOpenGraphNode(rootNodeId)}
      onClose={handleDismiss}
    />
  );
}

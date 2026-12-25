import { useEffect, useRef, useState } from 'react';
import {
  CheckCircle2,
  CheckSquare,
  ChevronDown,
  ChevronRight,
  Compass,
  Download,
  FileText,
  Loader2,
  Radio,
  Search,
  Settings,
  Smartphone,
  Terminal,
  Wrench,
} from 'lucide-react';
import type { CodexToolStep } from '../../bridge';
import { formatToolStepSummary } from './toolStepFormat';

function StepIcon({ kind, summary }: { kind: string; summary?: string }) {
  const k = `${kind || ''} ${summary || ''}`.toLowerCase();
  if (k.includes('memoweave_export_knowledge') || k.includes('导出知识')) {
    return <Download size={13} strokeWidth={1.8} aria-hidden="true" />;
  }
  if (k.includes('memoweave_capture_and_perception') || k.includes('感知与采集')) {
    return <Radio size={13} strokeWidth={1.8} aria-hidden="true" />;
  }
  if (k.includes('memoweave_phone_sync') || k.includes('手机端同步')) {
    return <Smartphone size={13} strokeWidth={1.8} aria-hidden="true" />;
  }
  if (k.includes('memoweave_tasks_and_notices') || k.includes('待办与通知')) {
    return <CheckSquare size={13} strokeWidth={1.8} aria-hidden="true" />;
  }
  if (k.includes('memoweave_workspace_navigate') || k.includes('切换工作区')) {
    return <Compass size={13} strokeWidth={1.8} aria-hidden="true" />;
  }
  if (k.includes('memoweave_app_settings') || k.includes('memoweave_ui_preferences') || k.includes('memoweave_agent_and_models')) {
    return <Settings size={13} strokeWidth={1.8} aria-hidden="true" />;
  }
  if (k.includes('memoweave_get_source_slice') || k.includes('get-source-slice') || k.includes('读取来源')) {
    return <FileText size={13} strokeWidth={1.8} aria-hidden="true" />;
  }
  if (
    k.includes('memoweave_search_memory') ||
    k.includes('memoweave_query_kg') ||
    k.includes('memoweave_kb_query') ||
    k.includes('memoweave_kb_manage') ||
    k.includes('memoweave_filter_timeline') ||
    k.includes('search-memory') ||
    k.includes('query-kg') ||
    k.includes('filter-timeline') ||
    k.includes('检索') ||
    k.includes('查询知识图谱')
  ) {
    return <Search size={13} strokeWidth={1.8} aria-hidden="true" />;
  }
  const pureKind = (kind || '').toLowerCase();
  if (pureKind.includes('command') || pureKind.includes('shell') || pureKind.includes('exec') || pureKind.includes('bash') || pureKind === 'terminal') {
    return <Terminal size={13} strokeWidth={1.8} aria-hidden="true" />;
  }
  if (pureKind.includes('search') || pureKind.includes('find') || pureKind.includes('query') || pureKind.includes('grep')) {
    return <Search size={13} strokeWidth={1.8} aria-hidden="true" />;
  }
  if (pureKind.includes('file') || pureKind.includes('read') || pureKind.includes('write') || pureKind.includes('edit') || pureKind === 'ls' || pureKind === 'list_dir' || pureKind === 'dir') {
    return <FileText size={13} strokeWidth={1.8} aria-hidden="true" />;
  }
  return <Wrench size={13} strokeWidth={1.8} aria-hidden="true" />;
}

export type ToolStepTone = 'done' | 'running' | 'neutral';

export function toolStepStatusMeta(status: string): { label: string; tone: ToolStepTone } {
  const s = (status || '').toLowerCase();
  if (s === 'completed' || s === 'done' || s === 'ok') return { label: '已完成', tone: 'done' };
  if (s === 'failed' || s === 'error') return { label: '已换用其他方式', tone: 'neutral' };
  if (s === 'declined' || s === 'cancelled' || s === 'rejected') return { label: '未执行', tone: 'neutral' };
  return { label: '执行中', tone: 'running' };
}

export function summarizeToolStepsHeader(
  steps: readonly Pick<CodexToolStep, 'status'>[],
): { label: string; tone: 'running' | 'done' } {
  const runningCount = steps.filter(s => toolStepStatusMeta(s.status).tone === 'running').length;
  if (runningCount > 0) return { label: '执行中', tone: 'running' };
  return { label: '已完成', tone: 'done' };
}

export function ToolStepsAccordion({
  steps,
  defaultOpen = false,
}: {
  steps: CodexToolStep[];
  defaultOpen?: boolean;
}) {
  const [open, setOpen] = useState(defaultOpen);
  const [expandedRow, setExpandedRow] = useState<string | null>(null);
  const userToggledRef = useRef(false);
  const prevRunningRef = useRef(false);

  const headerMeta = summarizeToolStepsHeader(steps);
  const isRunning = headerMeta.tone === 'running';

  // Auto-collapse once execution completes unless the user explicitly opened it.
  useEffect(() => {
    if (prevRunningRef.current && !isRunning && !userToggledRef.current) {
      setOpen(false);
    }
    prevRunningRef.current = isRunning;
  }, [isRunning]);

  if (!steps.length) return null;

  const activeStep = isRunning
    ? (steps.find(s => toolStepStatusMeta(s.status).tone === 'running') ?? steps[steps.length - 1])
    : steps[steps.length - 1];
  const activeFormatted = formatToolStepSummary(activeStep);
  const compactHeadline = isRunning
    ? `正在${activeFormatted.actionLabel}${activeFormatted.inputDetail ? ` · ${activeFormatted.inputDetail}` : ''}…`
    : `已完成 ${steps.length} 轮记忆检索与执行`;

  return (
    <div className="tool-steps-accordion" data-open={open} data-tone={headerMeta.tone}>
      <button
        type="button"
        className="tool-steps-toggle"
        aria-expanded={open}
        onClick={() => {
          userToggledRef.current = true;
          setOpen(v => !v);
        }}
      >
        <span className="tool-steps-toggle-left">
          {open ? <ChevronDown size={13} strokeWidth={1.85} aria-hidden="true" /> : <ChevronRight size={13} strokeWidth={1.85} aria-hidden="true" />}
          <span className="tool-steps-title">{compactHeadline}</span>
          {isRunning && <span className="tool-steps-count">第 {steps.length} 轮</span>}
        </span>
        <span className="tool-steps-summary-pill" data-tone={headerMeta.tone}>
          {headerMeta.tone === 'running'
            ? <><Loader2 size={11} className="spin" aria-hidden="true" />{headerMeta.label}</>
            : <><CheckCircle2 size={11} aria-hidden="true" />{open ? '收起明细' : '查看明细'}</>}
        </span>
      </button>
      {open && (
        <ol className="tool-steps-items">
          {steps.map((step, idx) => {
            const { headline, actionLabel, inputDetail, outputDetail, raw } = formatToolStepSummary(step);
            const meta = toolStepStatusMeta(step.status);
            const rowExpanded = expandedRow === step.id;
            return (
              <li key={step.id || `step-${idx}`} className="tool-step-row" data-tone={meta.tone}>
                <div className="tool-step-main">
                  <span className="tool-step-round">#{idx + 1}</span>
                  <span className="tool-step-kind-icon"><StepIcon kind={step.kind} summary={step.summary} /></span>
                  <div className="tool-step-copy">
                    <span className="tool-step-headline" title={raw ?? headline}>
                      <strong>{actionLabel}</strong>
                      {inputDetail && <span className="tool-step-input"> · {inputDetail}</span>}
                    </span>
                    {outputDetail && <span className="tool-step-output">{outputDetail}</span>}
                  </div>
                  <div className="tool-step-right">
                    {raw && (
                      <button
                        type="button"
                        className="tool-step-detail-btn"
                        onClick={() => setExpandedRow(cur => (cur === step.id ? null : step.id))}
                      >
                        {rowExpanded ? '收起' : '原始'}
                      </button>
                    )}
                    <span className="tool-step-badge" data-tone={meta.tone}>
                      {meta.tone === 'running' && <Loader2 size={10} className="spin" aria-hidden="true" />}
                      {meta.label}
                    </span>
                  </div>
                </div>
                {rowExpanded && raw && (
                  <pre className="tool-step-raw"><code>{raw}</code></pre>
                )}
              </li>
            );
          })}
        </ol>
      )}
    </div>
  );
}

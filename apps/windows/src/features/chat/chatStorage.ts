import type { CodexToolStep, SavedChatSession, SavedChatTurn } from '../../bridge';
import { isPersistedAppControl, type AppControlCardData, type PersistedAppControlPayload } from './appControlTypes';
import { cardSummaryText } from './appControlExec';
import type { WorkspaceResult } from './workspaceContracts';

export type LocalCardTurn =
  | { id: string; kind: 'workspace'; question: string; view: WorkspaceResult; createdAtMs: number }
  | { id: string; kind: 'app_control'; question: string; card: AppControlCardData; createdAtMs: number };

export function workspaceTurnSummary(view: WorkspaceResult): string {
  switch (view.kind) {
    case 'work_report':
      return `已生成汇报草稿：**${view.report.title}**`;
    case 'capture_control':
      return view.control.paused ? '已发出暂停采集请求。' : '已核对当前采集来源状态。';
    case 'work_queue': {
      const active = view.tasks.filter(t => t.state !== 'completed' && t.state !== 'cancelled');
      const cands = view.candidates ?? [];
      const lines: string[] = [];
      if (active.length) lines.push(...active.slice(0, 8).map(t => `- ${t.title}${t.due_display ? `（${t.due_display}）` : ''}`));
      if (cands.length) lines.push(...cands.slice(0, 8).map(c => `- [待核对] ${c.title}${c.due_original ? `（${c.due_original}）` : ''}`));
      return lines.length ? lines.join('\n') : '当前没有未完成待办。';
    }
    case 'workspace_route':
      return '已打开工作区操作卡片。';
  }
}

export function isWorkspaceResultView(value: unknown): value is WorkspaceResult {
  if (!value || typeof value !== 'object') return false;
  const kind = (value as Record<string, unknown>).kind;
  return kind === 'work_report' || kind === 'capture_control' || kind === 'work_queue' || kind === 'workspace_route';
}

export function serializeLocalTurn(turn: LocalCardTurn): SavedChatTurn {
  if (turn.kind === 'app_control') {
    const payload: PersistedAppControlPayload = { __appControl: true, card: turn.card };
    return {
      id: turn.id,
      question: turn.question.slice(0, 2000),
      answer: cardSummaryText(turn.card).slice(0, 4000),
      citations: [],
      state: 'answered',
      tool_steps: [],
      workspace_view: payload,
      model: '织记控制',
      created_at_ms: turn.createdAtMs,
    };
  }
  return {
    id: turn.id,
    question: turn.question.slice(0, 2000),
    answer: workspaceTurnSummary(turn.view).slice(0, 4000),
    citations: [],
    state: 'answered',
    tool_steps: [],
    workspace_view: turn.view,
    model: '织记工作台',
    created_at_ms: turn.createdAtMs,
  };
}

export function hydrateSavedTurnToLocal(turn: SavedChatTurn): LocalCardTurn | null {
  if (isPersistedAppControl(turn.workspace_view)) {
    return {
      id: turn.id,
      kind: 'app_control',
      question: turn.question,
      card: turn.workspace_view.card,
      createdAtMs: turn.created_at_ms || Date.now(),
    };
  }
  if (isWorkspaceResultView(turn.workspace_view)) {
    return {
      id: turn.id,
      kind: 'workspace',
      question: turn.question,
      view: turn.workspace_view,
      createdAtMs: turn.created_at_ms || Date.now(),
    };
  }
  return null;
}

export function formatTurnTime(ms?: number): string {
  if (!ms) return '';
  try {
    return new Date(ms).toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit' });
  } catch {
    return '';
  }
}

export function mergeChronologicalTurns(
  llmTurns: SavedChatTurn[],
  localTurns: LocalCardTurn[],
): SavedChatTurn[] {
  const combined: SavedChatTurn[] = [...llmTurns, ...localTurns.map(serializeLocalTurn)];
  combined.sort((a, b) => (a.created_at_ms || 0) - (b.created_at_ms || 0));
  return combined;
}

export function normalizeToolSteps(steps?: CodexToolStep[]): CodexToolStep[] {
  if (!Array.isArray(steps)) return [];
  return steps.slice(0, 64);
}

export function preserveSessionMeta(
  existing: SavedChatSession | undefined,
  sessionId: string,
  defaultTitle: string,
  backend: string,
  model: string | null,
  turns: SavedChatTurn[],
): SavedChatSession {
  const customTitle = Boolean(existing?.custom_title);
  return {
    id: sessionId,
    title: customTitle && existing?.title ? existing.title : defaultTitle,
    backend: existing?.source === 'mobile' ? existing.backend : backend,
    model,
    updated_at_ms: Date.now(),
    pinned: Boolean(existing?.pinned),
    custom_title: customTitle,
    source: existing?.source ?? null,
    turns,
  };
}

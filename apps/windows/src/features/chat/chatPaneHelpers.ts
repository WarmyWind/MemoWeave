import type { ChatCitation, ChatMessage, SavedChatSession, SavedChatTurn } from '../../bridge';
import { astToText, readAnswerAst } from './ChatAnswerView';
import { hydrateSavedTurnToLocal, normalizeToolSteps, serializeLocalTurn, type LocalCardTurn } from './chatStorage';
import { filterVisibleCitations } from './SourcesDrawer';

export type ChatEntry = {
  id: string;
  question: string;
  message: ChatMessage;
  pending: boolean;
  stopping?: boolean;
  closed?: boolean;
  restored?: boolean;
  createdAtMs: number;
  modelLabel?: string | null;
  originEngineLabel?: string | null;
};

export function resolveOriginEngineLabel(
  backend?: string | null,
  model?: string | null,
): string {
  const b = (backend || '').trim().toLowerCase();
  if (b === 'builtin_pi') return '内置助手';
  if (b === 'codex') return 'Codex';
  if (b === 'agy') return 'Antigravity CLI';
  if (b === 'pi') return 'Pi CLI';
  if (b === 'hermes') return 'Hermes Agent';
  if (b === 'mobile') return '手机端';
  const m = (model || '').trim();
  return m || '助手';
}

export type ChatTimelineItem =
  | { kind: 'llm'; id: string; createdAtMs: number; entry: ChatEntry }
  | { kind: 'local'; id: string; createdAtMs: number; turn: LocalCardTurn };

export type ChatDrawerState = { messageId: string; citations: ChatCitation[]; activeId: string | null } | null;

export const CHAT_PENDING_STATES = ['retrieving', 'answering', 'awaiting_approval'];
export const CHAT_PERSISTABLE_STATES = new Set(['answered', 'failed', 'unavailable', 'stopped', 'cancelled']);

export function phaseLabels(harnessName: string): Record<string, string> {
  return {
    retrieving: '正在检索本机记忆…',
    answering: '正在思考…',
    awaiting_approval: `${harnessName} 等待操作确认`,
    answered: `${harnessName} 已返回回答`,
    clarification: `${harnessName} 需要补充信息`,
    stopped: '本次回答已停止',
    cancelled: '本次回答已停止',
    failed: `${harnessName} 回答未完成`,
    unavailable: '回答暂不可读',
  };
}

export function entryAnswerText(entry: ChatEntry): string {
  if (entry.message.markdown) return entry.message.markdown;
  try {
    const ast = readAnswerAst(entry.message.answer, entry.message.citations);
    if (ast) return astToText(ast);
  } catch {
    // ignore
  }
  return entry.message.detail || '';
}

export function hydrateSessionItems(session: SavedChatSession): ChatTimelineItem[] {
  return session.turns.map((turn, idx) => {
    const ts = turn.created_at_ms || (session.updated_at_ms ? session.updated_at_ms - (session.turns.length - idx) * 1000 : Date.now());
    const local = hydrateSavedTurnToLocal(turn);
    if (local) return { kind: 'local', id: turn.id, createdAtMs: ts, turn: { ...local, createdAtMs: ts } };
    const savedState = turn.state || 'answered';
    const isNonAnswered =
      savedState === 'failed' ||
      savedState === 'unavailable' ||
      savedState === 'stopped' ||
      savedState === 'cancelled';
    const entry: ChatEntry = {
      id: turn.id, question: turn.question, pending: false, restored: true, closed: true,
      createdAtMs: ts, modelLabel: turn.model ?? session.model ?? null,
      originEngineLabel: resolveOriginEngineLabel(session.backend, turn.model ?? session.model),
      message: {
        id: turn.id,
        state: savedState,
        detail: isNonAnswered ? (turn.answer || '') : '',
        answer: null,
        markdown: isNonAnswered ? null : turn.answer,
        tool_steps: normalizeToolSteps(turn.tool_steps),
        pending_approval: null,
        thinking_summary: turn.thinking_summary || undefined,
        citations: turn.citations || [],
        cross_modal_evidence: turn.cross_modal_evidence,
        cross_modal_links: turn.cross_modal_links,
        decision_evolutions: turn.decision_evolutions,
        open_commitments: turn.open_commitments,
        followups: turn.followups,
        query_revision: 1,
        can_adjust: false,
        scope_label: '',
      },
    };
    return { kind: 'llm', id: turn.id, createdAtMs: ts, entry };
  });
}

export function serializeTimelineItems(items: ChatTimelineItem[], fallbackModel: string): SavedChatTurn[] {
  const out: SavedChatTurn[] = [];
  for (const item of items) {
    if (item.kind === 'local') { out.push(serializeLocalTurn(item.turn)); continue; }
    const e = item.entry;
    if (e.pending || e.stopping) continue;
    const state = e.message.state;
    if (!CHAT_PERSISTABLE_STATES.has(state)) continue;
    let ans = entryAnswerText(e).trim();
    if (!ans) {
      if (state === 'answered') continue;
      const labels = phaseLabels(e.modelLabel || fallbackModel || '助手');
      ans = (e.message.detail || '').trim() || labels[state] || '本轮对话未能完成';
    }
    out.push({
      id: e.id, question: e.question.slice(0, 2000), answer: ans.slice(0, 12000),
      citations: filterVisibleCitations(e.message.citations).slice(0, 8),
      cross_modal_evidence: e.message.cross_modal_evidence?.length ? e.message.cross_modal_evidence.slice(0, 8) : undefined,
      cross_modal_links: e.message.cross_modal_links?.length ? e.message.cross_modal_links.slice(0, 8) : undefined,
      decision_evolutions: e.message.decision_evolutions?.length ? e.message.decision_evolutions.slice(0, 6) : undefined,
      open_commitments: e.message.open_commitments?.length ? e.message.open_commitments.slice(0, 8) : undefined,
      followups: e.message.followups?.length ? e.message.followups.slice(0, 3) : undefined,
      state, tool_steps: normalizeToolSteps(e.message.tool_steps),
      workspace_view: null, model: e.modelLabel ?? fallbackModel,
      thinking_summary: e.message.thinking_summary?.trim() ? e.message.thinking_summary.slice(0, 8000) : undefined,
      created_at_ms: e.createdAtMs,
    });
  }
  return out;
}

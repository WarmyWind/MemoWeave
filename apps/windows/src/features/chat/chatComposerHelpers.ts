import type { View } from '../../bridge';
import type { AppControlCardData } from './appControlTypes';

export interface ComposerKeyLike {
  key: string;
  shiftKey?: boolean;
  ctrlKey?: boolean;
  metaKey?: boolean;
  isComposing?: boolean;
  keyCode?: number;
}

export function shouldSubmitComposerKey(e: ComposerKeyLike, composing: boolean): boolean {
  return (
    e.key === 'Enter' &&
    !e.shiftKey &&
    !composing &&
    !e.isComposing &&
    e.keyCode !== 229
  );
}

export function shouldRecallLastQuestionKey(e: ComposerKeyLike, currentValue: string): boolean {
  return (
    e.key === 'ArrowUp' &&
    !currentValue.trim() &&
    !e.shiftKey &&
    !e.ctrlKey &&
    !e.metaKey
  );
}

export function isMemoryDisabledError(err: unknown): boolean {
  const code = (err as { code?: string } | null)?.code ?? '';
  const msg = (err as Error | null)?.message ?? '';
  return code === 'memory_disabled' || msg.includes('开启本机工作记忆');
}

export function buildMemoryDisabledCard(question: string, wsMsg = ''): AppControlCardData {
  const isReport = /(汇报|周报|月报|复盘)/.test(question);
  return {
    card: 'confirm_toggle',
    actionKind: 'memory_enable',
    title: isReport ? '生成工作汇报需先开启本机工作记忆' : '使用此功能需先开启本机工作记忆',
    description: isReport
      ? '开启本机工作记忆后，织记才能汇总已导入资料、语音转写与工作事件并生成可追溯来源的工作汇报草稿。所有数据仅保存在本机加密库中。'
      : (wsMsg || '开启本机工作记忆后即可继续此操作。所有数据仅保存在本机加密库中。'),
    currentState: '本机工作记忆：未开启',
    confirmLabel: '立即开启本机工作记忆',
  };
}

export function isWorkspaceHandledView(view: View): boolean {
  return (
    view.kind === 'capture_control' ||
    view.kind === 'work_report' ||
    view.kind === 'work_queue' ||
    (view.kind === 'workspace_route' && view.route.kind !== 'unhandled')
  );
}

export function summarizeAttachmentStrip(
  count: number,
  busy: boolean,
  pendingUnitsCount: number,
): { ready: boolean; label: string } {
  if (busy) return { ready: false, label: '正在解析附加资料…' };
  if (pendingUnitsCount > 0) return { ready: false, label: `正在等待 ${pendingUnitsCount} 份资料解析完成…` };
  if (count === 0) return { ready: true, label: '' };
  return { ready: true, label: `已附加 ${count} 份资料` };
}

export function describeApprovalPrompt(
  kind: 'codex' | 'window_control' | 'new_file',
  tool?: string,
): { ariaLabel: string; heading: string; approveLabel: string; rejectLabel: string; hint?: string } {
  if (kind === 'window_control') {
    return {
      ariaLabel: '待批准的窗口操作',
      heading: '确认窗口操作',
      approveLabel: '批准本次窗口操作',
      rejectLabel: '拒绝这次操作',
      hint: '核对窗口、控件和动作后，仅批准这一次操作。',
    };
  }
  if (kind === 'new_file') {
    const fmt = tool === 'write_docx' ? 'DOCX副本，首行为标题，其余各行为正文段落' : 'Markdown副本';
    return {
      ariaLabel: '待批准的新文件',
      heading: '确认新建文件',
      approveLabel: '批准新建此文件',
      rejectLabel: '拒绝这次操作',
      hint: `确认后在织记导出目录新建${fmt}。已有同名文件时保存失败；内容由模型生成，请核对后批准。`,
    };
  }
  return {
    ariaLabel: '等待确认的操作',
    heading: '等待确认的操作',
    approveLabel: '允许执行',
    rejectLabel: '拒绝',
  };
}

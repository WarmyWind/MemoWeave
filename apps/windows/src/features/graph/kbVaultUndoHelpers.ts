import type { KbUndoState, KbVaultExportResult, KbVaultImportResult } from '../../bridge';

export function deriveDefaultVaultDir(runtimesDir?: string | null): string {
  const trimmed = (runtimesDir ?? '').trim().replace(/[\\/]+$/, '');
  if (!trimmed) return 'C:\\MemoWeaveVault';
  const sep = trimmed.includes('\\') ? '\\' : '/';
  const parts = trimmed.split(/[\\/]+/);
  if (parts.length > 1) parts.pop();
  return `${parts.join(sep)}${sep}obsidian-vault`;
}

export function validateVaultDirPath(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return '请先填写本地文件夹路径。';
  if (trimmed.length > 1024) return '文件夹路径过长（不超过 1024 字符）。';
  if (/[\u0000-\u001F\u007F]/.test(trimmed) || trimmed.includes('..')) {
    return '文件夹路径不能包含控制字符或相对路径（..）。';
  }
  return null;
}

export function formatVaultExportStats(
  res: KbVaultExportResult,
): Array<{ label: string; value: number }> {
  return [
    { label: '导出节点', value: res.exported_nodes },
    { label: '导出关系', value: res.exported_edges },
    { label: '写入文件', value: res.written_files },
    { label: '跳过未变更', value: res.skipped_unchanged },
  ];
}

export function formatVaultImportStats(
  res: KbVaultImportResult,
): Array<{ label: string; value: number }> {
  return [
    { label: '新增节点', value: res.created_nodes },
    { label: '更新节点', value: res.updated_nodes },
    { label: '新增双链', value: res.created_edges },
    { label: '跳过未变更', value: res.skipped_unchanged },
  ];
}

export function formatUndoTooltip(state: KbUndoState | null): string {
  if (!state?.can_undo) return '暂无可撤销的图谱编辑 (Ctrl+Z)';
  const label = state.undo_label?.trim() || '上一步操作';
  return `撤销：${label} (Ctrl+Z)`;
}

export function formatRedoTooltip(state: KbUndoState | null): string {
  if (!state?.can_redo) return '暂无可重做的图谱编辑 (Ctrl+Y)';
  const label = state.redo_label?.trim() || '下一步操作';
  return `重做：${label} (Ctrl+Y)`;
}

const RAW_NODE_ID_RE = /\b(?:kb-node|kb-folder-proj|kb-edge|kb|entity|person-mention|source|event|topic):[A-Za-z0-9_.:-]{4,}\b/g;

export function humanizeUndoRedoLabel(
  rawLabel: string | null | undefined,
  knownNodeLabels: ReadonlyMap<string, string>,
): string {
  const trimmed = (rawLabel ?? '').trim();
  if (!trimmed) return '图谱编辑';
  return trimmed.replace(RAW_NODE_ID_RE, match => {
    const known = knownNodeLabels.get(match);
    if (known && known.trim()) return known.trim();
    return '所选节点';
  });
}

export function isEditableShortcutTarget(target: EventTarget | null): boolean {
  if (!target || typeof target !== 'object') return false;
  const el = target as {
    tagName?: string;
    isContentEditable?: boolean;
    getAttribute?: (name: string) => string | null;
    closest?: (selector: string) => unknown;
  };
  const tag = (el.tagName ?? '').toUpperCase();
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return true;
  if (el.isContentEditable) return true;
  if (el.getAttribute?.('contenteditable') !== null && el.getAttribute?.('contenteditable') !== undefined && el.getAttribute('contenteditable') !== 'false') {
    return true;
  }
  if (typeof el.closest === 'function' && el.closest('[contenteditable="true"], [contenteditable=""]')) {
    return true;
  }
  return false;
}

export function resolveUndoRedoShortcut(ev: {
  key: string;
  ctrlKey?: boolean;
  metaKey?: boolean;
  shiftKey?: boolean;
  altKey?: boolean;
}): 'undo' | 'redo' | null {
  if (ev.altKey) return null;
  const mod = Boolean(ev.ctrlKey || ev.metaKey);
  if (!mod) return null;
  const low = (ev.key || '').toLowerCase();
  if (low === 'z' && !ev.shiftKey) return 'undo';
  if ((low === 'y' && !ev.shiftKey) || (low === 'z' && ev.shiftKey)) return 'redo';
  return null;
}

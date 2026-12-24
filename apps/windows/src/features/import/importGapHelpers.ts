import type { BatchItem, ImportAnalysis, ImportGapReason } from '../../bridge';

export const PARTIAL_IMPORT_TOOLTIP =
  '原件已保存，正文已提取，仅局部非正文或图片页未完整识别';

export const BATCH_ITEM_STATE_LABEL: Record<string, string> = {
  awaiting_bytes: '等待保存原件',
  queued: '等待读取',
  running: '正在本机读取',
  parsed: '已读取，待工作整理',
  partial: '部分提取',
  failed: '读取失败，可重试',
  cancelled: '已取消，原件保存状态见来源',
  missing_input: '原件未保存，请重新选择',
  removed: '来源已移除',
};

export const BATCH_ISSUE_LABEL: Record<string, string> = {
  link_not_followed: '已跳过符号链接或快捷跳转',
  directory_unreadable: '子目录暂不可读，已跳过',
  import_selection_invalid: '不支持的格式或空文件',
  import_selection_unavailable: '文件被占用或无法读取',
  batch_bytes_limit: '超出单批 128 MiB 上限',
  depth_limit: '超出 16 层目录深度限制',
  entry_unreadable: '目录条目无法读取',
};

export const BATCH_ANALYSIS_STATE_LABEL: Record<ImportAnalysis['state'], string> = {
  queued: '交办分析排队中',
  waiting_model: '等待本地理解模型就绪',
  waiting_owner: '请先在设置中填写你的称呼',
  running: '正在分析交办',
  completed: '交办分析完成',
  partial: '交办分析部分完成',
  failed: '交办分析失败，可重试',
  cancelled: '交办分析已停止',
};

export interface ResolvedItemGapReasons {
  warnings: ImportGapReason[];
  infos: ImportGapReason[];
  hasFallback: boolean;
}

export function resolveItemGapReasons(item: BatchItem): ResolvedItemGapReasons {
  const raw = item.gap_reasons?.length
    ? item.gap_reasons
    : (item.result?.gap_reasons ?? []);

  if (raw.length > 0) {
    const warnings: ImportGapReason[] = [];
    const infos: ImportGapReason[] = [];
    for (const reason of raw) {
      if (reason.severity === 'info') infos.push(reason);
      else warnings.push(reason);
    }
    return { warnings, infos, hasFallback: false };
  }

  const gapCount = item.result?.gaps ?? 0;
  if (item.state === 'partial' || gapCount > 0) {
    return {
      warnings: [
        {
          code: 'legacy_parse_gap',
          label: '含未完全解析的局部内容，其余正文已提取',
          detail: gapCount > 0 ? `共 ${gapCount} 处局部内容未完整识别` : undefined,
          count: Math.max(1, gapCount),
          severity: 'warning',
        },
      ],
      infos: [],
      hasFallback: true,
    };
  }

  return { warnings: [], infos: [], hasFallback: false };
}

export function formatGapReasonDisplay(reason: ImportGapReason): {
  text: string;
  title: string;
} {
  const label = reason.label?.trim() || '含未完全解析的局部内容，其余正文已提取';
  const detail = reason.detail?.trim() || '';

  if (reason.code === 'scanned_or_blank_pdf_page') {
    if (detail) {
      return { text: detail, title: `${label}：${detail}` };
    }
    const text = reason.count > 1 ? `${label}（${reason.count} 页）` : label;
    return { text, title: text };
  }

  if (reason.code === 'docx_external_link') {
    const text = reason.count > 1 ? `${label} · ${reason.count} 处` : label;
    const title = detail ? `${label}：${detail}` : text;
    return { text, title };
  }

  if (detail) {
    const text = label.includes('（') ? `${label} · ${detail}` : `${label}（${detail}）`;
    return { text, title: text };
  }

  const text = reason.count > 1 ? `${label}（${reason.count} 处）` : label;
  return { text, title: text };
}

export function summarizeBatchCounts(counts: Record<string, number>) {
  return {
    parsed: counts.parsed || 0,
    partial: counts.partial || 0,
    failed: (counts.failed || 0) + (counts.missing_input || 0),
    pending: (counts.queued || 0) + (counts.running || 0) + (counts.awaiting_bytes || 0),
  };
}

export function itemStateTone(
  state: string,
): 'positive' | 'warning' | undefined {
  if (state === 'parsed') return 'positive';
  if (state === 'partial' || state === 'failed' || state === 'missing_input') return 'warning';
  return undefined;
}

export function batchItemSortRank(state: string): number {
  if (state === 'failed' || state === 'missing_input') return 0;
  if (state === 'partial') return 1;
  if (state === 'running') return 2;
  if (state === 'pending' || state === 'queued' || state === 'awaiting_bytes') return 3;
  if (state === 'parsed') return 4;
  return 5;
}

export function sortBatchItems<T extends Pick<BatchItem, 'state'>>(items: readonly T[]): T[] {
  return items
    .map((item, index) => ({ item, index, rank: batchItemSortRank(item.state) }))
    .sort((a, b) => a.rank - b.rank || a.index - b.index)
    .map(entry => entry.item);
}

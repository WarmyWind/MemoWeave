import { invoke, isTauri } from '@tauri-apps/api/core';
import { humanizeUiError } from '../lib/humanizeUiError';

export class BridgeError extends Error {
  public rawMessage: string;
  constructor(
    public code: string,
    message: string,
  ) {
    super(humanizeUiError({ code, message }, '操作暂未完成（本机数据安全），请稍后重试。'));
    this.rawMessage = message;
  }
}

const demo =
  typeof location !== 'undefined' &&
  !isTauri() &&
  new URLSearchParams(location.search).get('demo') === '1';

export async function rawInvokeRequest<TView = unknown>(
  action: { kind: string; [key: string]: unknown },
  requestId = crypto.randomUUID(),
): Promise<TView> {
  if (isTauri()) {
    try {
      return await invoke<TView>('core_request', {
        request: { schema_version: 1, request_id: requestId, action },
      });
    } catch (e) {
      const err = e as { code?: string; message?: string };
      throw new BridgeError(err.code || 'core_unavailable', err.message || '无法连接工作服务。');
    }
  }
  if (!demo) {
    throw new BridgeError('desktop_required', '请在织记桌面应用中打开。浏览器未连接本机服务。');
  }
  const date = new Date().toLocaleDateString('sv-SE');
  if (action.kind === 'get_status') {
    return {
      kind: 'status',
      status: {
        mode: 'demo',
        today: date,
        timezone: 'Asia/Shanghai',
        core_ready: true,
        chat_ready: false,
        detail: '演示适配器 · 示例不是真实采集，未连接Agent',
        initial_event: null,
        sources: ['麦克风', '窗口', '手机'].map((label, i) => ({
          id: ['microphone', 'screen', 'phone'][i],
          label,
          state: 'not_ready',
          detail: '演示未连接设备',
        })),
      },
    } as TView;
  }
  if (action.kind === 'timeline_page') {
    return {
      kind: 'timeline',
      date: action.date,
      items: [
        {
          id: '11111111-1111-4111-8111-111111111111',
          occurred_at: { utc: new Date().toISOString() },
          title: '演示记录：核对待办与依据',
          detail: '这条记录仅供界面交接测试，不会写入工作记忆。',
          source_label: '编写的界面示例',
        },
      ],
      next_cursor: null,
      coverage: '演示覆盖，不代表已采集工作',
    } as TView;
  }
  if (action.kind === 'calendar_overview') {
    return {
      kind: 'calendar',
      year: action.year,
      month: action.month,
      days: [{ date, records: 1, coverage_known: false }],
      watermark: 1,
    } as TView;
  }
  if (action.kind === 'event_detail' && action.event_id === '11111111-1111-4111-8111-111111111111') {
    return {
      kind: 'event_detail',
      detail: {
        id: action.event_id,
        version: 'explicit-browser-demo-v1',
        stage: 'mentioned',
        level: 'reported',
        extent: '这条记录仅供界面交接测试，不会写入工作记忆。',
        project: null,
        actor: null,
        contribution: 'unknown',
        summary: null,
        sources: [],
        tasks: [],
        tasks_available: false,
        missing_sources: 0,
        review_available: false,
      },
    } as TView;
  }
  if (action.kind === 'locate_event' && action.event_id === '11111111-1111-4111-8111-111111111111') {
    return { kind: 'located', event_id: action.event_id, date } as TView;
  }
  if (action.kind === 'quick_search') {
    return {
      kind: 'quick_search_results',
      results: { query: action.query, semantic_used: false, elapsed_ms: 1, evidence: [], tasks: [], facts: [], events: [] },
    } as TView;
  }
  throw new BridgeError('not_available', '当前适配器无法完成此操作。');
}

export function initialTarget(): string | null {
  if (typeof location === 'undefined') return null;
  const value = new URLSearchParams(location.search).get('event');
  return value && /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i.test(value)
    ? value
    : null;
}

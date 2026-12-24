import { OFFICIAL_GITHUB_REPO } from '../updates/useAppAutoUpdate';

export type FeedbackCategory = 'bug' | 'ux' | 'feature' | 'sync';

export interface FeedbackCategoryOption {
  id: FeedbackCategory;
  label: string;
  issueTag: string;
  githubLabel: string;
  placeholder: string;
}

export const FEEDBACK_CATEGORIES: readonly FeedbackCategoryOption[] = [
  {
    id: 'ux',
    label: '体验优化',
    issueTag: '[体验优化]',
    githubLabel: 'ux',
    placeholder: '请说明涉及页面（对话 / 时间线 / 图谱 / 设置）与你期待的交互或视觉效果…',
  },
  {
    id: 'bug',
    label: '问题反馈',
    issueTag: '[问题反馈]',
    githubLabel: 'bug',
    placeholder: '请描述遇到的问题、触发步骤以及预期行为…',
  },
  {
    id: 'feature',
    label: '功能建议',
    issueTag: '[功能建议]',
    githubLabel: 'enhancement',
    placeholder: '请描述你的工作场景以及希望织记新增或改进的功能…',
  },
  {
    id: 'sync',
    label: '感知与同步',
    issueTag: '[感知与同步]',
    githubLabel: 'perception-sync',
    placeholder: '请描述麦克风收音、主动感知、窗口记录或手机局域网同步相关体验…',
  },
] as const;

export const DEFAULT_FEEDBACK_ENDPOINT = '';
const ENDPOINT_STORAGE_KEY = 'memoweave.desktop.feedback_endpoint.v1';

export function isValidFeedbackEndpoint(raw: string): boolean {
  const t = raw.trim();
  if (!t) return false;
  try {
    const parsed = new URL(t);
    if (parsed.protocol === 'https:') return Boolean(parsed.hostname);
    if (parsed.protocol === 'http:') {
      const h = parsed.hostname.toLowerCase();
      return h === '127.0.0.1' || h === 'localhost';
    }
    return false;
  } catch {
    return false;
  }
}

export function readFeedbackEndpoint(): string {
  try {
    const stored = (localStorage.getItem(ENDPOINT_STORAGE_KEY) || '').trim();
    if (stored && isValidFeedbackEndpoint(stored)) return stored;
  } catch {
    // Ignore restricted storage.
  }
  return DEFAULT_FEEDBACK_ENDPOINT;
}

export function saveFeedbackEndpoint(raw: string): string {
  const trimmed = raw.trim();
  try {
    if (!trimmed) {
      localStorage.removeItem(ENDPOINT_STORAGE_KEY);
    } else if (isValidFeedbackEndpoint(trimmed)) {
      localStorage.setItem(ENDPOINT_STORAGE_KEY, trimmed);
    }
  } catch {
    // Ignore restricted storage.
  }
  return trimmed;
}

export interface DesktopDiagnosticsInput {
  appVersion?: string | null;
  distributionMode?: string | null;
  appearanceMode?: string | null;
  fontSizePx?: number | null;
  memoryReady?: boolean;
  proactiveAudioEnabled?: boolean;
  viewportWidth?: number;
  viewportHeight?: number;
}

/**
 * Strips any local filesystem paths, usernames, IPs, or personal identifiers.
 * Contains ONLY anonymous technical environment metadata.
 */
export function buildSanitizedDesktopDiagnostics(input: DesktopDiagnosticsInput): string {
  const ver = (input.appVersion || '').trim() || 'unknown';
  const dist = input.distributionMode === 'slim' ? 'slim' : 'full';
  const theme = input.appearanceMode === 'dark' ? 'dark' : 'light';
  const fontPx = typeof input.fontSizePx === 'number' && Number.isFinite(input.fontSizePx) ? input.fontSizePx : 14;
  const vp =
    input.viewportWidth && input.viewportHeight
      ? `${Math.round(input.viewportWidth)}x${Math.round(input.viewportHeight)}`
      : 'unknown';
  return [
    `Platform: Windows Desktop (x64)`,
    `App Version: v${ver} (${dist})`,
    `Theme: ${theme} · Font: ${fontPx}px · Viewport: ${vp}`,
    `Memory Ready: ${input.memoryReady ? 'yes' : 'no'} · Proactive Voice: ${input.proactiveAudioEnabled ? 'on' : 'off'}`,
  ].join('\n');
}

export interface FeedbackDraft {
  category: FeedbackCategory;
  title: string;
  description: string;
  contact?: string;
  includeDiagnostics: boolean;
  diagnosticsText: string;
}

export function buildFeedbackMarkdown(draft: FeedbackDraft): string {
  const parts: string[] = [
    '## 反馈内容',
    draft.description.trim(),
    '',
  ];
  const contact = (draft.contact || '').trim();
  if (contact) {
    parts.push(`**联系称呼（可选）**：${contact}`, '');
  }
  if (draft.includeDiagnostics && draft.diagnosticsText.trim()) {
    parts.push('## 脱敏运行环境', '```text', draft.diagnosticsText.trim(), '```', '');
  }
  parts.push('_通过织记桌面端「用户体验反馈」生成（不含任何个人记忆或本地路径）_');
  return parts.join('\n');
}

export function buildGitHubIssueUrl(draft: FeedbackDraft, repo = OFFICIAL_GITHUB_REPO): string {
  const cat = FEEDBACK_CATEGORIES.find(c => c.id === draft.category) ?? FEEDBACK_CATEGORIES[0];
  const cleanTitle = `${cat.issueTag} ${draft.title.trim()}`.slice(0, 140);
  const body = buildFeedbackMarkdown(draft).slice(0, 3200);
  const params = new URLSearchParams({
    title: cleanTitle,
    labels: `user-feedback,${cat.githubLabel}`,
    body,
  });
  return `https://github.com/${repo}/issues/new?${params.toString()}`;
}

export interface DirectFeedbackResult {
  ok: boolean;
  issueNumber?: number;
  issueUrl?: string;
  error?: string;
}

export async function submitFeedbackToEndpoint(
  endpointUrl: string,
  draft: FeedbackDraft,
  appVersion: string,
): Promise<DirectFeedbackResult> {
  if (!isValidFeedbackEndpoint(endpointUrl)) {
    return { ok: false, error: '反馈中转接口地址必须是有效的 HTTPS 链接。' };
  }
  const resp = await fetch(endpointUrl.trim(), {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({
      category: draft.category,
      title: draft.title.trim(),
      description: draft.description.trim(),
      contact: (draft.contact || '').trim(),
      diagnostics: draft.includeDiagnostics ? draft.diagnosticsText.trim() : '',
      app_version: appVersion,
      platform: 'windows-x64',
    }),
  });
  let parsed: Record<string, unknown> = {};
  try {
    parsed = (await resp.json()) as Record<string, unknown>;
  } catch {
    // Non-JSON response fallback
  }
  if (!resp.ok || parsed.ok === false) {
    return {
      ok: false,
      error: typeof parsed.error === 'string' && parsed.error ? parsed.error : `提交失败（HTTP ${resp.status}）`,
    };
  }
  return {
    ok: true,
    issueNumber: typeof parsed.issue_number === 'number' ? parsed.issue_number : undefined,
    issueUrl: typeof parsed.issue_url === 'string' ? parsed.issue_url : undefined,
  };
}

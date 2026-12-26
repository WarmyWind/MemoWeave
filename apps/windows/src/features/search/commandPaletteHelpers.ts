import type { SavedChatSession } from '../../bridge';
import { shiftDay } from '../calendar/dates';

export type CommandActionId =
  | 'new_chat'
  | 'toggle_theme'
  | 'theme_light'
  | 'theme_dark'
  | 'theme_system'
  | 'toggle_capture'
  | 'open_timeline'
  | 'open_timeline_today'
  | 'open_commitments'
  | 'open_weekly_briefing'
  | 'open_deep_weave'
  | 'open_local_mcp'
  | 'open_graph'
  | 'open_people'
  | 'open_tasks'
  | 'import_folder'
  | 'open_watched_folders'
  | 'open_shortcuts'
  | 'open_settings';

export interface CommandActionItem {
  id: CommandActionId;
  label: string;
  description: string;
  badge: string;
  shortcut?: string;
  keywords: string[];
  pinnedOnEmpty?: boolean;
}

export interface CommandActionContext {
  effectiveTheme: 'light' | 'dark';
  appearanceMode: 'light' | 'dark' | 'system';
  capturePaused?: boolean;
  captureBlocked?: boolean;
  proactiveEnabled?: boolean;
  today?: string;
}

export interface RecentPaletteJump {
  id: string;
  kind: 'chat' | 'graph_node' | 'event' | 'task' | 'settings' | 'date';
  label: string;
  subtitle?: string;
  targetId: string;
  savedAtMs: number;
}

export interface PaletteChatMatch {
  session: SavedChatSession;
  snippet: string;
  matchedIn: 'title' | 'turn' | 'recent';
  score: number;
}

export interface PaletteDateJump {
  date: string;
  label: string;
  hint: string;
}

const RECENT_STORAGE_KEY = 'memoweave.command_palette.recent.v1';
const MAX_RECENT_JUMPS = 5;

export function buildInstantActions(ctx: CommandActionContext): CommandActionItem[] {
  const nextThemeLabel = ctx.effectiveTheme === 'dark' ? '切换为浅色珍珠主题' : '切换为深色曜石主题';
  const captureActionLabel = ctx.captureBlocked
    ? '查看急停与采集恢复设置'
    : ctx.capturePaused
      ? '恢复本机感知采集'
      : ctx.proactiveEnabled
        ? '暂停本机感知采集'
        : '开启/切换本机感知采集';
  const captureActionDesc = ctx.captureBlocked
    ? '当前处于急停状态，前往采集设置核对并恢复后台工作'
    : ctx.capturePaused
      ? '一键恢复本机麦克风、窗口与自动记忆整理'
      : '快速暂停或切换本机主动语音与工作窗口采集';

  return [
    {
      id: 'new_chat',
      label: '新建对话',
      description: '开启一轮干净的新会话，随时结合本地记忆提问或整理思路',
      badge: '快捷操作',
      shortcut: 'Ctrl+N',
      keywords: ['新会话', '新建对话', '对话', '问答', 'chat', 'new', 'ask'],
      pinnedOnEmpty: true,
    },
    {
      id: 'toggle_capture',
      label: captureActionLabel,
      description: captureActionDesc,
      badge: '采集控制',
      keywords: ['采集', '录音', '语音', '感知', '暂停', '恢复', '开始', '停止', 'capture', 'mic', 'audio', 'record'],
      pinnedOnEmpty: true,
    },
    {
      id: 'toggle_theme',
      label: nextThemeLabel,
      description: `当前：${ctx.appearanceMode === 'system' ? '跟随系统' : ctx.effectiveTheme === 'dark' ? '深色曜石' : '浅色珍珠'}，一键切换工作区明暗主题`,
      badge: '外观主题',
      keywords: ['主题', '深色', '浅色', '暗黑', '夜间', '护眼', '珍珠', '曜石', 'theme', 'dark', 'light', 'mode'],
      pinnedOnEmpty: true,
    },
    {
      id: 'import_folder',
      label: '智能整理本地资料文件夹',
      description: '只读扫描选定目录并自动沉淀至知识图谱与时间线（不改动磁盘原文件）',
      badge: '资料导入',
      keywords: ['导入', '文件夹', '资料', '文档', '整理', 'folder', 'import', 'files'],
      pinnedOnEmpty: true,
    },
    {
      id: 'open_graph',
      label: '打开记忆知识图谱',
      description: '浏览核心枢纽视图，双击任意节点以该节点为核心展开关联网络',
      badge: '视图切换',
      keywords: ['图谱', '知识图谱', '关系', '网络', '枢纽', 'graph', 'nodes', 'kb'],
      pinnedOnEmpty: true,
    },
    {
      id: 'open_timeline_today',
      label: ctx.today ? `跳转到今日时间线 (${ctx.today})` : '跳转到今日时间线',
      description: '回到今天的工作记录流、会议纪要与工作简报',
      badge: '视图切换',
      keywords: ['时间线', '今日', '今天', '记录', '日报', 'timeline', 'today'],
      pinnedOnEmpty: true,
    },
    {
      id: 'open_commitments',
      label: '打开待跟进承诺',
      description: '跨日期聚焦所有尚未收口的待办与承诺，一键追踪进展与原定节点',
      badge: '第二大脑',
      keywords: ['待跟进', '承诺', '跨日待办', '待办', '未完成', '逾期', '跟进', 'commitments', 'open', 'overdue', 'todo', 'follow'],
    },
    {
      id: 'open_weekly_briefing',
      label: '查看近7天工作周报',
      description: '展开近7天工作脉络、重点项目进展与语音重点，支持一键复制 Markdown 周报',
      badge: '第二大脑',
      keywords: ['周报', '近7天', '七天', '工作周报', '简报', '复盘', '总结', 'weekly', 'briefing', 'digest', 'report', '7d'],
    },
    {
      id: 'open_deep_weave',
      label: '启动 AI 深度梳理与脉络洞察',
      description: '由大模型跨文档精读并重构工作脉络、隐性依赖与优先行动建议（含 Token 预估与断点续跑）',
      badge: '第二大脑',
      keywords: ['深度梳理', '智能梳理', '织网', '脉络', '洞察', '重构', '行动建议', 'weave', 'deep', 'insights', 'workstream'],
    },
    {
      id: 'open_local_mcp',
      label: '查看外部代理 MCP 接入',
      description: '前往「设置 → 进阶与开发者选项」管理本机 MCP 桥接及 Claude / Cursor / Codex 配置',
      badge: '开发者接入',
      keywords: ['mcp', '外部代理', '桥接', '接入', '开发者', 'claude', 'cursor', 'codex', 'windsurf', 'hermes', 'bridge', 'agent'],
    },
    {
      id: 'open_tasks',
      label: '打开待办与交办核对',
      description: '侧边抽屉快速核对待办事项、交办进度与到期时间',
      badge: '视图切换',
      keywords: ['待办', '任务', '交办', '清单', 'todo', 'tasks'],
    },
    {
      id: 'open_people',
      label: '打开人物档案目录',
      description: '查看共事联系人、关联项目与发言记录',
      badge: '视图切换',
      keywords: ['人物', '联系人', '同事', '团队', '档案', 'people', 'person'],
    },
    {
      id: 'open_watched_folders',
      label: '管理监控工作目录',
      description: '前往「设置 → 记忆与资料」配置只读增量同步目录',
      badge: '资料来源',
      keywords: ['监控目录', '来源', '工作目录', '增量同步', 'sources', 'watched', 'folders'],
    },
    {
      id: 'open_shortcuts',
      label: '查看快捷键与高效操作指南',
      description: '浏览全局、对话（/ 与 @）、知识图谱与时间线的全部键盘快捷键',
      badge: '效率指南',
      shortcut: 'Ctrl+/',
      keywords: ['快捷键', '键盘', '指南', '帮助', '热键', 'shortcuts', 'keys', 'hotkey', 'help', '?'],
    },
    {
      id: 'open_settings',
      label: '打开应用设置',
      description: '配置采集设备、工作记忆、模型连接与个人偏好',
      badge: '系统设置',
      keywords: ['设置', '偏好', '配置', '模型', 'settings', 'preferences', 'config'],
    },
    {
      id: 'theme_light',
      label: '外观切换：浅色珍珠 (Light Pearl)',
      description: '切换为通透明亮的浅色珍珠主题',
      badge: '外观主题',
      keywords: ['浅色', '白天', '明亮', '珍珠', 'light', 'pearl', 'theme'],
    },
    {
      id: 'theme_dark',
      label: '外观切换：深色曜石 (Dark Obsidian)',
      description: '切换为沉静护眼的深色曜石主题',
      badge: '外观主题',
      keywords: ['深色', '暗黑', '夜间', '曜石', 'dark', 'obsidian', 'theme'],
    },
    {
      id: 'theme_system',
      label: '外观切换：跟随系统主题',
      description: '自动同步 Windows 系统浅色 / 深色模式',
      badge: '外观主题',
      keywords: ['跟随系统', '自动主题', '系统主题', 'system', 'auto', 'theme'],
    },
  ];
}

export function filterInstantActions(
  actions: readonly CommandActionItem[],
  query: string,
): CommandActionItem[] {
  const trimmed = query.trim().toLowerCase();
  if (!trimmed) {
    return actions.filter(a => a.pinnedOnEmpty);
  }
  const tokens = trimmed.split(/\s+/).filter(Boolean);
  const scored: Array<{ item: CommandActionItem; score: number; index: number }> = [];
  actions.forEach((item, index) => {
    const label = item.label.toLowerCase();
    const desc = item.description.toLowerCase();
    const badge = item.badge.toLowerCase();
    const shortcut = (item.shortcut || '').toLowerCase();
    const kws = item.keywords.map(k => k.toLowerCase());
    const haystack = `${label} ${desc} ${badge} ${shortcut} ${kws.join(' ')}`;
    if (!tokens.every(tok => haystack.includes(tok))) return;

    let score = 0;
    for (const tok of tokens) {
      if (label === tok) score += 100;
      else if (label.startsWith(tok)) score += 65;
      else if (label.includes(tok)) score += 45;
      if (kws.some(k => k === tok)) score += 35;
      else if (kws.some(k => k.includes(tok))) score += 20;
      if (desc.includes(tok)) score += 10;
      if (shortcut && shortcut.includes(tok)) score += 15;
    }
    scored.push({ item, score, index });
  });
  return scored
    .sort((a, b) => b.score - a.score || a.index - b.index)
    .map(entry => entry.item);
}

function cleanChatSnippet(raw: string): string {
  return raw
    .replace(/```[\s\S]*?```/g, '[代码片段]')
    .replace(/^#{1,6}\s+/gm, '')
    .replace(/\*\*([^*\n]+)\*\*/g, '$1')
    .replace(/`([^`\n]+)`/g, '$1')
    .replace(/\s+/g, ' ')
    .trim();
}

function extractContextSnippet(raw: string, needle: string, maxLen = 110): string {
  const cleaned = cleanChatSnippet(raw);
  if (!cleaned) return '';
  if (!needle) return cleaned.slice(0, maxLen);
  const idx = cleaned.toLowerCase().indexOf(needle.toLowerCase());
  if (idx < 0 || cleaned.length <= maxLen) return cleaned.slice(0, maxLen);
  const start = Math.max(0, idx - 28);
  const slice = cleaned.slice(start, start + maxLen);
  return `${start > 0 ? '…' : ''}${slice}${start + maxLen < cleaned.length ? '…' : ''}`;
}

export function searchSavedChatSessions(
  sessions: readonly SavedChatSession[],
  query: string,
  limit = 6,
): PaletteChatMatch[] {
  if (!sessions.length) return [];
  const sorted = [...sessions].sort((a, b) => {
    if (Boolean(a.pinned) !== Boolean(b.pinned)) return a.pinned ? -1 : 1;
    return (b.updated_at_ms || 0) - (a.updated_at_ms || 0);
  });

  const trimmed = query.trim().toLowerCase();
  if (!trimmed) {
    return sorted.slice(0, Math.min(limit, 3)).map(session => {
      const lastTurn = session.turns[session.turns.length - 1];
      const preview = lastTurn ? cleanChatSnippet(lastTurn.question || lastTurn.answer) : '';
      return {
        session,
        snippet: preview.slice(0, 100),
        matchedIn: 'recent' as const,
        score: session.pinned ? 10 : 5,
      };
    });
  }

  const tokens = trimmed.split(/\s+/).filter(Boolean);
  const matches: PaletteChatMatch[] = [];

  for (const session of sorted) {
    const title = (session.title || '未命名对话').trim();
    const titleLower = title.toLowerCase();
    const titleMatchesAll = tokens.every(tok => titleLower.includes(tok));
    if (titleMatchesAll) {
      let score = titleLower === trimmed ? 120 : titleLower.startsWith(trimmed) ? 90 : 70;
      if (session.pinned) score += 10;
      const lastTurn = session.turns[session.turns.length - 1];
      const preview = lastTurn ? cleanChatSnippet(lastTurn.answer || lastTurn.question) : '';
      matches.push({
        session,
        snippet: preview.slice(0, 110),
        matchedIn: 'title',
        score,
      });
      continue;
    }

    let bestTurnSnippet = '';
    let bestTurnScore = 0;
    for (let i = session.turns.length - 1; i >= 0; i -= 1) {
      const turn = session.turns[i];
      const q = turn.question || '';
      const a = turn.answer || '';
      const combined = `${title} ${q} ${a}`.toLowerCase();
      if (!tokens.every(tok => combined.includes(tok))) continue;
      const qLower = q.toLowerCase();
      const hitInQ = tokens.some(tok => qLower.includes(tok));
      const score = (hitInQ ? 48 : 34) + (session.pinned ? 6 : 0);
      if (score > bestTurnScore) {
        bestTurnScore = score;
        bestTurnSnippet = extractContextSnippet(hitInQ ? q : a, tokens[0]);
      }
    }
    if (bestTurnScore > 0) {
      matches.push({
        session,
        snippet: bestTurnSnippet,
        matchedIn: 'turn',
        score: bestTurnScore,
      });
    }
  }

  return matches
    .sort((a, b) => b.score - a.score || (b.session.updated_at_ms || 0) - (a.session.updated_at_ms || 0))
    .slice(0, limit);
}

function isValidCalendarDate(year: number, month: number, day: number): boolean {
  if (year < 2000 || year > 2100 || month < 1 || month > 12 || day < 1 || day > 31) return false;
  const d = new Date(year, month - 1, day);
  return d.getFullYear() === year && d.getMonth() === month - 1 && d.getDate() === day;
}

function formatIsoDate(year: number, month: number, day: number): string {
  return `${year}-${String(month).padStart(2, '0')}-${String(day).padStart(2, '0')}`;
}

export function formatLocalIsoDate(d = new Date()): string {
  return formatIsoDate(d.getFullYear(), d.getMonth() + 1, d.getDate());
}

export function parseTimelineDateJump(query: string, today?: string): PaletteDateJump | null {
  const trimmed = query.trim();
  if (!trimmed) return null;
  const lower = trimmed.toLowerCase();
  const baseToday = today && /^\d{4}-\d{2}-\d{2}$/.test(today)
    ? today
    : formatLocalIsoDate();
  const baseYear = Number(baseToday.slice(0, 4));

  if (lower === '今天' || lower === '今日' || lower === 'today') {
    return { date: baseToday, label: `前往今日时间线 (${baseToday})`, hint: '今天的工作记录与简报' };
  }
  if (lower === '昨天' || lower === '昨日' || lower === 'yesterday') {
    const d = shiftDay(baseToday, -1);
    return { date: d, label: `前往昨日时间线 (${d})`, hint: '查看昨天沉淀的工作记录' };
  }
  if (lower === '前天') {
    const d = shiftDay(baseToday, -2);
    return { date: d, label: `前往前天时间线 (${d})`, hint: '查看前天的工作记录' };
  }

  const fullMatch = /^(\d{4})[-/.年](\d{1,2})[-/.月](\d{1,2})日?$/.exec(trimmed);
  if (fullMatch) {
    const y = Number(fullMatch[1]);
    const m = Number(fullMatch[2]);
    const day = Number(fullMatch[3]);
    if (!isValidCalendarDate(y, m, day)) return null;
    const iso = formatIsoDate(y, m, day);
    return { date: iso, label: `跳转到 ${iso} 时间线`, hint: '查看指定日期的工作记录' };
  }

  const mdMatch = /^(\d{1,2})[-/.月](\d{1,2})日?$/.exec(trimmed);
  if (mdMatch) {
    const m = Number(mdMatch[1]);
    const day = Number(mdMatch[2]);
    if (!isValidCalendarDate(baseYear, m, day)) return null;
    const iso = formatIsoDate(baseYear, m, day);
    return { date: iso, label: `跳转到 ${iso} 时间线`, hint: '按当前年份定位到该日时间线' };
  }

  return null;
}

export function formatRelativeSessionTime(ms: number, nowMs = Date.now()): string {
  if (!ms || ms <= 0) return '';
  const diff = Math.max(0, nowMs - ms);
  if (diff < 60_000) return '刚刚';
  if (diff < 3_600_000) return `${Math.floor(diff / 60_000)} 分钟前`;
  const d = new Date(ms);
  const now = new Date(nowMs);
  const sameDay =
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate();
  if (sameDay) {
    return `今天 ${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
  }
  const yesterday = new Date(nowMs - 86_400_000);
  const isYesterday =
    d.getFullYear() === yesterday.getFullYear() &&
    d.getMonth() === yesterday.getMonth() &&
    d.getDate() === yesterday.getDate();
  if (isYesterday) return '昨天';
  return `${d.getMonth() + 1}月${d.getDate()}日`;
}

type StorageLike = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>;

function resolveStorage(custom?: StorageLike | null): StorageLike | null {
  if (custom !== undefined) return custom;
  try {
    return typeof localStorage !== 'undefined' ? localStorage : null;
  } catch {
    return null;
  }
}

export function readRecentPaletteJumps(storage?: StorageLike | null): RecentPaletteJump[] {
  const store = resolveStorage(storage);
  if (!store) return [];
  try {
    const raw = store.getItem(RECENT_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter(
        (item): item is RecentPaletteJump =>
          Boolean(item) &&
          typeof item.id === 'string' &&
          typeof item.kind === 'string' &&
          typeof item.label === 'string' &&
          typeof item.targetId === 'string',
      )
      .slice(0, MAX_RECENT_JUMPS);
  } catch {
    return [];
  }
}

export function recordRecentPaletteJump(
  jump: Omit<RecentPaletteJump, 'savedAtMs'>,
  storage?: StorageLike | null,
): RecentPaletteJump[] {
  const current = readRecentPaletteJumps(storage);
  const nextItem: RecentPaletteJump = { ...jump, savedAtMs: Date.now() };
  const deduped = current.filter(item => !(item.kind === jump.kind && item.targetId === jump.targetId));
  const next = [nextItem, ...deduped].slice(0, MAX_RECENT_JUMPS);
  const store = resolveStorage(storage);
  if (store) {
    try {
      store.setItem(RECENT_STORAGE_KEY, JSON.stringify(next));
    } catch {
      // Ignore storage quota errors
    }
  }
  return next;
}

export function clearRecentPaletteJumps(storage?: StorageLike | null): void {
  const store = resolveStorage(storage);
  if (!store) return;
  try {
    store.removeItem(RECENT_STORAGE_KEY);
  } catch {
    // Ignore
  }
}

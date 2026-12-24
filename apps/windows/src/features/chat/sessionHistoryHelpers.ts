import type { SavedChatSession } from '../../bridge';

export interface SessionHistoryGroup {
  key: 'pinned' | 'today' | 'yesterday' | 'earlier';
  label: string;
  items: SavedChatSession[];
}

export function dayBucket(ms: number, nowMs = Date.now()): 'today' | 'yesterday' | 'earlier' {
  const now = new Date(nowMs);
  const startToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const startYesterday = startToday - 86_400_000;
  if (ms >= startToday) return 'today';
  if (ms >= startYesterday) return 'yesterday';
  return 'earlier';
}

export function formatShortSessionTime(ms: number, nowMs = Date.now()): string {
  if (!ms) return '';
  const diff = Math.max(0, nowMs - ms);
  if (diff < 60_000) return '刚刚';
  if (diff < 3_600_000) return `${Math.floor(diff / 60_000)} 分钟前`;
  if (diff < 86_400_000) return `${Math.floor(diff / 3_600_000)} 小时前`;
  return new Date(ms).toLocaleDateString('zh-CN', { month: 'short', day: 'numeric' });
}

export function sessionBackendLabel(session: SavedChatSession): string {
  if (session.source === 'mobile' || session.backend === 'mobile') return '手机同步';
  if (session.backend === 'codex') return 'Codex';
  if (session.backend === 'agy') return 'Antigravity CLI';
  if (session.backend === 'pi') return 'Pi CLI';
  if (session.backend === 'hermes') return 'Hermes Agent';
  return '内置助手';
}

export function groupChatSessions(
  sessions: readonly SavedChatSession[],
  query = '',
  nowMs = Date.now(),
): SessionHistoryGroup[] {
  const q = query.trim().toLowerCase();
  const filtered = (q
    ? sessions.filter(
        s =>
          (s.title || '').toLowerCase().includes(q) ||
          s.turns.some(
            t =>
              t.question.toLowerCase().includes(q) ||
              t.answer.toLowerCase().includes(q),
          ),
      )
    : [...sessions]
  ).sort((a, b) => (b.updated_at_ms || 0) - (a.updated_at_ms || 0));

  const pinned = filtered.filter(s => Boolean(s.pinned));
  const rest = filtered.filter(s => !s.pinned);
  const today = rest.filter(s => dayBucket(s.updated_at_ms, nowMs) === 'today');
  const yesterday = rest.filter(s => dayBucket(s.updated_at_ms, nowMs) === 'yesterday');
  const earlier = rest.filter(s => dayBucket(s.updated_at_ms, nowMs) === 'earlier');

  const result: SessionHistoryGroup[] = [];
  if (pinned.length) result.push({ key: 'pinned', label: '置顶', items: pinned });
  if (today.length) result.push({ key: 'today', label: '今天', items: today });
  if (yesterday.length) result.push({ key: 'yesterday', label: '昨天', items: yesterday });
  if (earlier.length) result.push({ key: 'earlier', label: '更早', items: earlier });
  return result;
}

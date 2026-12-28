import { kbGetDailyDigest, kbListGraph, kbListOpenCommitments } from '../../bridge';
import type { KbDailyDigestView, KbOpenCommitmentsView } from '../../kbContracts';

export interface DynamicChatStarter {
  id: string;
  kind: 'todos' | 'project' | 'digest';
  title: string;
  desc: string;
  prompt: string;
}

export interface DynamicChatStartersInput {
  digest: KbDailyDigestView | null;
  openCommitments: KbOpenCommitmentsView | null;
  topProjectLabel?: string | null;
}

const SENTINEL_PROJECT_LABELS = new Set([
  '未归属项目',
  '未分类',
  '未分类项目',
  '默认项目',
  '其他',
  'unassigned',
  'uncategorized',
  'default',
]);

export function isMeaningfulProjectLabel(raw?: string | null): boolean {
  const s = (raw ?? '').trim();
  if (!s) return false;
  const lower = s.toLowerCase();
  if (lower.startsWith('entity:') || lower.startsWith('person-mention:')) return false;
  return !SENTINEL_PROJECT_LABELS.has(s) && !SENTINEL_PROJECT_LABELS.has(lower);
}

function pickTopProjectLabel(
  explicitLabel: string | null | undefined,
  digest: KbDailyDigestView | null,
): string {
  if (isMeaningfulProjectLabel(explicitLabel)) {
    return explicitLabel!.trim();
  }
  const rollups = digest?.project_rollups ?? [];
  const withId = rollups.find(
    r => Boolean(r.project_id?.trim()) && isMeaningfulProjectLabel(r.project_title),
  );
  if (withId) return withId.project_title.trim();
  const anyMeaningful = rollups.find(r => isMeaningfulProjectLabel(r.project_title));
  return anyMeaningful ? anyMeaningful.project_title.trim() : '';
}

export function buildDynamicChatStarters(
  input: DynamicChatStartersInput,
): DynamicChatStarter[] {
  const starters: DynamicChatStarter[] = [];
  const { digest, openCommitments } = input;

  const compatTotal =
    (openCommitments as (KbOpenCommitmentsView & { total?: number }) | null)?.total;
  const openCount = Math.max(
    typeof compatTotal === 'number' ? compatTotal : 0,
    openCommitments?.total_matched ?? 0,
    openCommitments?.commitments?.length ?? 0,
    digest?.stats?.open_commitment_count ?? 0,
  );
  const overdueCount = openCommitments?.overdue_count ?? 0;

  if (openCount > 0) {
    starters.push({
      id: 'dynamic-todos',
      kind: 'todos',
      title: `梳理待办与承诺（${openCount} 项待跟进）`,
      desc:
        overdueCount > 0
          ? `含 ${overdueCount} 项已过原定节点，按优先级排出行动顺序`
          : '结合工作记录核对未完成承诺与交办线索',
      prompt: '请列出我当前尚未完成的待办与跨日承诺，并按轻重缓急排序',
    });
  }

  const projectLabel = pickTopProjectLabel(input.topProjectLabel, digest);

  if (projectLabel) {
    starters.push({
      id: 'dynamic-project',
      kind: 'project',
      title: `回顾「${projectLabel}」脉络`,
      desc: '梳理该项目最新进展、关键决策与待跟进事项',
      prompt: `请梳理项目「${projectLabel}」的最新进展、关键决策与待跟进事项`,
    });
  }

  const recentEntries = digest?.stats?.timeline_count ?? digest?.timeline_entries?.length ?? 0;
  if (recentEntries > 0 && starters.length < 3) {
    starters.push({
      id: 'dynamic-digest',
      kind: 'digest',
      title: `总结近期工作脉络（${recentEntries} 条记录）`,
      desc: '汇总近几天时间线沉淀、决策变化与关键产出',
      prompt: '请结合近期工作记录与图谱实体，为我生成一份简洁的工作进展与待办总结',
    });
  }

  return starters.slice(0, 3);
}

export async function loadDynamicChatStarters(): Promise<DynamicChatStarter[]> {
  try {
    const [digestRes, commitRes, graphRes] = await Promise.allSettled([
      kbGetDailyDigest({ days: 7, limit: 12 }),
      kbListOpenCommitments({ status: 'open', limit: 12 }),
      kbListGraph({ kinds: ['project'], archive_mode: 'active' }),
    ]);
    const digest = digestRes.status === 'fulfilled' ? digestRes.value : null;
    const openCommitments = commitRes.status === 'fulfilled' ? commitRes.value : null;
    const projects =
      graphRes.status === 'fulfilled'
        ? (graphRes.value.nodes ?? []).filter(n => !n.archived && isMeaningfulProjectLabel(n.label))
        : [];
    projects.sort((a, b) => (b.evidence_count || 0) - (a.evidence_count || 0));
    const topProjectLabel = pickTopProjectLabel(projects[0]?.label, digest) || null;
    return buildDynamicChatStarters({ digest, openCommitments, topProjectLabel });
  } catch {
    return [];
  }
}

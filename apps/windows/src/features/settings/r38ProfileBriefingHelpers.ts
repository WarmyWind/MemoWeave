import type { BriefingSettings, UserMemoryProfile, WorkBriefing } from '../../bridge';

export const PROFILE_MAX_ROLE = 256;
export const PROFILE_MAX_STYLE = 1024;
export const PROFILE_MAX_PROJECTS = 48;
export const PROFILE_MAX_GLOSSARY = 128;
export const PROFILE_MAX_PREFS = 4000;

export const WEEKDAY_OPTIONS: Array<{ value: number; label: string }> = [
  { value: 1, label: '周一' },
  { value: 2, label: '周二' },
  { value: 3, label: '周三' },
  { value: 4, label: '周四' },
  { value: 5, label: '周五' },
  { value: 6, label: '周六' },
  { value: 7, label: '周日' },
];

export function dedupeTrimmed(items: string[], maxItems: number): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const raw of items) {
    const clean = raw.trim();
    if (!clean) continue;
    const key = clean.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(clean);
    if (out.length >= maxItems) break;
  }
  return out;
}

export function parseProfileChipsInput(raw: string, maxItems = PROFILE_MAX_PROJECTS): string[] {
  return dedupeTrimmed(raw.split(/[\n,，;；]+/), maxItems);
}

export function addProfileChips(
  existing: string[],
  raw: string,
  maxItems = PROFILE_MAX_PROJECTS,
): string[] {
  const incoming = parseProfileChipsInput(raw, maxItems);
  if (!incoming.length) return existing;
  return dedupeTrimmed([...existing, ...incoming], maxItems);
}

export function removeProfileChip(existing: string[], target: string): string[] {
  const key = target.trim().toLowerCase();
  return existing.filter(item => item.trim().toLowerCase() !== key);
}

export function parseGlossaryLines(raw: string, maxItems = PROFILE_MAX_GLOSSARY): string[] {
  return dedupeTrimmed(raw.split(/[\r\n;；]+/), maxItems);
}

export function formatGlossaryLines(items: string[]): string {
  return items.filter(Boolean).join('\n');
}

export function validateUserMemoryProfileDraft(
  draft: Omit<UserMemoryProfile, 'updated_at_ms'>,
): string | null {
  if (Array.from(draft.display_role).length > PROFILE_MAX_ROLE) {
    return `角色与职责不能超过 ${PROFILE_MAX_ROLE} 字。`;
  }
  if (Array.from(draft.reporting_style).length > PROFILE_MAX_STYLE) {
    return `偏好回复风格不能超过 ${PROFILE_MAX_STYLE} 字。`;
  }
  if (draft.focus_projects.length > PROFILE_MAX_PROJECTS) {
    return `当前重点项目最多保留 ${PROFILE_MAX_PROJECTS} 项。`;
  }
  if (draft.domain_glossary.length > PROFILE_MAX_GLOSSARY) {
    return `常用缩写与领域术语最多保留 ${PROFILE_MAX_GLOSSARY} 条。`;
  }
  if (Array.from(draft.custom_preferences).length > PROFILE_MAX_PREFS) {
    return `其他长期偏好不能超过 ${PROFILE_MAX_PREFS} 字。`;
  }
  return null;
}

export function isValidHm(hm: string): boolean {
  return /^(?:[01]\d|2[0-3]):[0-5]\d$/.test(hm.trim());
}

export function weekdayLabelZh(weekday: number): string {
  return WEEKDAY_OPTIONS.find(o => o.value === weekday)?.label ?? '周一';
}

export function formatBriefingScheduleBadge(settings: BriefingSettings | null): string {
  if (!settings) return '按需生成';
  const parts: string[] = [];
  if (settings.daily_enabled) parts.push(`每日 ${settings.daily_hm}`);
  if (settings.weekly_enabled) {
    parts.push(`每${weekdayLabelZh(settings.weekly_weekday)} ${settings.weekly_hm}`);
  }
  return parts.length ? parts.join(' · ') : '按需生成';
}

export const EMPTY_BRIEFING_COPY = '该周期内暂无新的活动、会议或文档记录。';

export function formatBriefingKindLabel(kind: string): string {
  return kind === 'weekly' ? '每周周报' : '每日简报';
}

export function stripLeadingBriefingH1(markdown: string, cardTitle?: string): string {
  const normalized = markdown.replace(/^\uFEFF/, '').replace(/\r\n?/g, '\n').trim();
  if (!normalized) return '';
  const lines = normalized.split('\n');
  const firstLine = lines[0]?.trim() ?? '';
  const secondLine = lines[1]?.trim() ?? '';
  let headingText: string | null = null;
  let bodyStartIdx = 0;

  const atxH1 = /^#\s+(.+?)\s*#*$/.exec(firstLine);
  if (atxH1) {
    headingText = atxH1[1].trim();
    bodyStartIdx = 1;
  } else if (firstLine && /^={3,}$/.test(secondLine)) {
    headingText = firstLine;
    bodyStartIdx = 2;
  }

  if (headingText === null) return normalized;
  const rest = lines.slice(bodyStartIdx).join('\n').trim();
  if (rest) return rest;
  const normTitle = (cardTitle ?? '').trim();
  if (normTitle && headingText === normTitle) return '';
  return headingText;
}

export function summarizeBriefingSections(briefing: WorkBriefing): {
  totalItems: number;
  badgeText: string;
} {
  const p = briefing.progress_items?.length ?? 0;
  const t = briefing.open_todos?.length ?? 0;
  const c = briefing.conflicts?.length ?? 0;
  const d = briefing.deadlines?.length ?? 0;
  const parts: string[] = [];
  if (p > 0) parts.push(`${p} 项进展`);
  if (t > 0) parts.push(`${t} 项待办`);
  if (c > 0) parts.push(`${c} 项冲突`);
  if (d > 0) parts.push(`${d} 项截止`);
  return {
    totalItems: p + t + c + d,
    badgeText: parts.length ? parts.join(' · ') : '暂无新动态',
  };
}

export type BriefingBodyView =
  | { mode: 'refined_markdown'; markdown: string }
  | { mode: 'structured' }
  | { mode: 'empty'; message: string };

export function resolveBriefingBodyView(briefing: WorkBriefing): BriefingBodyView {
  if (briefing.refined_by_ai) {
    const refined = stripLeadingBriefingH1(briefing.summary_md || '', briefing.title);
    if (refined) {
      return { mode: 'refined_markdown', markdown: refined };
    }
  }
  const { totalItems } = summarizeBriefingSections(briefing);
  if (totalItems > 0) {
    return { mode: 'structured' };
  }
  return { mode: 'empty', message: EMPTY_BRIEFING_COPY };
}

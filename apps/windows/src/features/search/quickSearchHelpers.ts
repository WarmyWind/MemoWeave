import type {
  QuickSearchEntity,
  QuickSearchEvent,
  QuickSearchEvidence,
  QuickSearchFact,
  QuickSearchResults,
  QuickSearchTask,
} from '../../bridge';

export type QuickSearchSourceFilter =
  | 'all'
  | 'graph'
  | 'event'
  | 'voice'
  | 'document'
  | 'task'
  | 'evidence';

export interface QuickSearchFilterOption {
  id: QuickSearchSourceFilter;
  label: string;
  crossCutting?: boolean;
}

export const QUICK_SEARCH_FILTERS: readonly QuickSearchFilterOption[] = [
  { id: 'all', label: '全部' },
  { id: 'graph', label: '图谱节点' },
  { id: 'event', label: '工作记录' },
  { id: 'task', label: '待办任务' },
  { id: 'evidence', label: '原话依据' },
  { id: 'voice', label: '语音转写', crossCutting: true },
  { id: 'document', label: '导入文档', crossCutting: true },
] as const;

const VOICE_RE = /语音|录音|麦克风|转写|转录|声纹|通话|会议录音|audio|voice|mic|transcript/i;
const DOC_RE = /导入|文档|资料|附件|纪要|方案|报告|pdf|docx?|xlsx?|pptx?|\.md\b|\.txt\b|file|doc/i;

export function isVoiceText(text: string): boolean {
  return VOICE_RE.test(text);
}

export function isDocumentText(text: string): boolean {
  return DOC_RE.test(text);
}

export interface FilteredQuickSearchSections {
  entities: QuickSearchEntity[];
  tasks: QuickSearchTask[];
  events: QuickSearchEvent[];
  facts: QuickSearchFact[];
  evidence: QuickSearchEvidence[];
  total: number;
}

export function filterQuickSearchResults(
  results: QuickSearchResults | null,
  filter: QuickSearchSourceFilter,
): FilteredQuickSearchSections {
  if (!results) {
    return { entities: [], tasks: [], events: [], facts: [], evidence: [], total: 0 };
  }
  const rawEntities = results.entities ?? [];
  const rawTasks = results.tasks ?? [];
  const rawEvents = results.events ?? [];
  const rawFacts = results.facts ?? [];
  const rawEvidence = results.evidence ?? [];

  let entities: QuickSearchEntity[] = [];
  let tasks: QuickSearchTask[] = [];
  let events: QuickSearchEvent[] = [];
  let facts: QuickSearchFact[] = [];
  let evidence: QuickSearchEvidence[] = [];

  switch (filter) {
    case 'all':
      entities = rawEntities;
      tasks = rawTasks;
      events = rawEvents;
      facts = rawFacts;
      evidence = rawEvidence;
      break;
    case 'graph':
      entities = rawEntities;
      facts = rawFacts;
      break;
    case 'event':
      events = rawEvents;
      break;
    case 'voice':
      entities = rawEntities.filter(
        e => e.kind === 'audio' || e.kind === 'transcript' || isVoiceText(`${e.label} ${e.summary}`),
      );
      events = rawEvents.filter(ev => isVoiceText(`${ev.title} ${ev.detail}`));
      evidence = rawEvidence.filter(ev => isVoiceText(`${ev.source_label} ${ev.exact_text}`));
      break;
    case 'document':
      entities = rawEntities.filter(
        e =>
          e.kind === 'document' ||
          e.kind === 'source' ||
          (!isVoiceText(`${e.label} ${e.summary}`) && isDocumentText(`${e.label} ${e.summary}`)),
      );
      events = rawEvents.filter(
        ev => !isVoiceText(`${ev.title} ${ev.detail}`) && isDocumentText(`${ev.title} ${ev.detail}`),
      );
      evidence = rawEvidence.filter(
        ev => !isVoiceText(ev.source_label) && isDocumentText(`${ev.source_label} ${ev.exact_text}`),
      );
      break;
    case 'task':
      tasks = rawTasks;
      break;
    case 'evidence':
      evidence = rawEvidence;
      break;
  }

  return {
    entities,
    tasks,
    events,
    facts,
    evidence,
    total: entities.length + tasks.length + events.length + facts.length + evidence.length,
  };
}

export function countQuickSearchFilters(
  results: QuickSearchResults | null,
): Record<QuickSearchSourceFilter, number> {
  return {
    all: filterQuickSearchResults(results, 'all').total,
    graph: filterQuickSearchResults(results, 'graph').total,
    event: filterQuickSearchResults(results, 'event').total,
    voice: filterQuickSearchResults(results, 'voice').total,
    document: filterQuickSearchResults(results, 'document').total,
    task: filterQuickSearchResults(results, 'task').total,
    evidence: filterQuickSearchResults(results, 'evidence').total,
  };
}

export function buildAskPromptForEntity(entity: QuickSearchEntity): string {
  const detail = entity.summary?.trim() ? `\n背景摘要：${entity.summary.trim().slice(0, 180)}` : '';
  return `请围绕知识图谱中的「${entity.label}」帮我梳理关键脉络、关联人员与最新进展。${detail}`;
}

export function buildAskPromptForTask(task: QuickSearchTask): string {
  const due = task.due_original ? `（期限：${task.due_original}）` : '';
  return `请结合本地工作记忆，帮我梳理待办「${task.title}」${due} 的相关背景、前置依赖与下一步行动建议。`;
}

export function buildAskPromptForEvent(ev: QuickSearchEvent): string {
  const snippet = ev.detail?.trim() ? `\n摘要：${ev.detail.trim().slice(0, 180)}` : '';
  return `请结合工作记录「${ev.title}」帮我提炼要点、结论与待跟进事项。${snippet}`;
}

export function buildAskPromptForFact(fact: QuickSearchFact): string {
  const snippet = fact.summary?.trim() ? `\n内容：${fact.summary.trim().slice(0, 180)}` : '';
  return `请核对并展开说明关于「${fact.predicate}」的相关记录与依据。${snippet}`;
}

export function buildAskPromptForEvidence(ev: QuickSearchEvidence): string {
  const snippet = ev.exact_text.trim().slice(0, 180);
  return `结合「${ev.source_label}」中的这段内容帮我整理要点：\n${snippet}`;
}

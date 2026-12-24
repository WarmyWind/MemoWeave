import type {
  AudioKnowledgeActivity,
  AudioKnowledgeActivityStage,
  AudioStatus,
} from '../../bridge';

export interface AudioActivityStagePresentation {
  label: string;
  tone: 'positive' | 'accent' | 'warning' | 'muted' | 'danger' | 'pulsing';
  actionLabel: string | null;
}

export interface AudioActivityToastSpec {
  kind: 'success' | 'info' | 'warning';
  title: string;
  description?: string;
  actionLabel?: string;
  actionKind?: 'timeline' | 'graph' | 'attribution';
}

export const AUDIO_PIPELINE_STEPS = [
  { step: 1, title: '监听收音', subtitle: '低功耗人声检测' },
  { step: 2, title: '自动保存', subtitle: '语音片段安全保存' },
  { step: 3, title: '本机转写纠偏', subtitle: '离线语音识别与热词纠偏' },
  { step: 4, title: '归档知识图谱', subtitle: '提取实体并关联项目时间线' },
] as const;

export function sanitizeAudioActivityText(text: string): string {
  return text.replace(/已自动落盘/g, '已自动保存').replace(/落盘/g, '保存');
}

export function mergeAudioActivities(
  existing: readonly AudioKnowledgeActivity[],
  incoming: readonly AudioKnowledgeActivity[],
  max = 12,
): AudioKnowledgeActivity[] {
  if (!existing.length && !incoming.length) return [];
  const normalizeItem = (item: AudioKnowledgeActivity): AudioKnowledgeActivity => ({
    ...item,
    detail: item.detail ? sanitizeAudioActivityText(item.detail) : item.detail,
  });
  const byId = new Map<string, AudioKnowledgeActivity>();
  for (const item of existing) {
    if (item?.id) byId.set(item.id, normalizeItem(item));
  }
  for (const rawItem of incoming) {
    if (!rawItem?.id) continue;
    const item = normalizeItem(rawItem);
    const prev = byId.get(item.id);
    if (!prev) {
      byId.set(item.id, item);
      continue;
    }
    // Prefer richer / later stage when merging the same activity id
    const prevTerminal = prev.stage !== 'persisted_transcribing';
    const nextTerminal = item.stage !== 'persisted_transcribing';
    if (nextTerminal || !prevTerminal || item.recorded_at_ms >= prev.recorded_at_ms) {
      byId.set(item.id, {
        ...prev,
        ...item,
        transcript_excerpt: item.transcript_excerpt || prev.transcript_excerpt,
        project_id: item.project_id ?? prev.project_id,
        project_title: item.project_title ?? prev.project_title,
        timeline_entry_id: item.timeline_entry_id ?? prev.timeline_entry_id,
        entities_extracted: Math.max(prev.entities_extracted || 0, item.entities_extracted || 0),
      });
    }
  }
  return Array.from(byId.values())
    .sort((a, b) => (b.recorded_at_ms || 0) - (a.recorded_at_ms || 0))
    .slice(0, Math.max(1, max));
}

export function formatAudioActivityStage(
  act: Pick<AudioKnowledgeActivity, 'stage' | 'project_title' | 'timeline_entry_id' | 'project_id'>,
): AudioActivityStagePresentation {
  const stage: AudioKnowledgeActivityStage = act.stage;
  switch (stage) {
    case 'filed_project':
      return {
        label: act.project_title ? `已归入「${act.project_title}」` : '已归入项目',
        tone: 'positive',
        actionLabel: act.timeline_entry_id || act.project_id ? '查看' : null,
      };
    case 'filed_timeline':
      return {
        label: '已入时间线',
        tone: 'accent',
        actionLabel: act.timeline_entry_id ? '查看' : null,
      };
    case 'pending_attribution':
      return {
        label: '待确认归属',
        tone: 'warning',
        actionLabel: '去确认',
      };
    case 'persisted_transcribing':
      return {
        label: '转写中…',
        tone: 'pulsing',
        actionLabel: null,
      };
    case 'filtered_noise':
      return {
        label: '已过滤噪音',
        tone: 'muted',
        actionLabel: null,
      };
    case 'saved_audio_only':
      return {
        label: '原音已保存 · 待整理',
        tone: 'muted',
        actionLabel: act.timeline_entry_id ? '查看' : null,
      };
    case 'failed':
      return {
        label: '待整理',
        tone: 'muted',
        actionLabel: null,
      };
    default:
      return {
        label: '已处理',
        tone: 'muted',
        actionLabel: null,
      };
  }
}

export function formatRelativeAudioTime(recordedAtMs: number, nowMs = Date.now()): string {
  if (!recordedAtMs || !Number.isFinite(recordedAtMs)) return '';
  const diff = Math.max(0, nowMs - recordedAtMs);
  if (diff < 60_000) return '刚刚';
  if (diff < 3_600_000) return `${Math.floor(diff / 60_000)} 分钟前`;
  if (diff < 86_400_000) return `${Math.floor(diff / 3_600_000)} 小时前`;
  const d = new Date(recordedAtMs);
  return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
}

export function formatAudioDurationShort(durationMs: number): string {
  if (!durationMs || !Number.isFinite(durationMs) || durationMs <= 0) return '';
  const totalSec = Math.max(1, Math.round(durationMs / 1000));
  if (totalSec < 60) return `${totalSec}s`;
  const mins = Math.floor(totalSec / 60);
  const secs = totalSec % 60;
  return secs > 0 ? `${mins}m ${secs}s` : `${mins}m`;
}

export function formatAudioActivityExcerpt(act: Pick<AudioKnowledgeActivity, 'transcript_excerpt' | 'detail' | 'stage'>, maxLen = 54): string {
  const transcript = (act.transcript_excerpt || '').trim();
  const detail = sanitizeAudioActivityText((act.detail || '').trim());
  if (!transcript && act.stage === 'failed') {
    const alarming = !detail || detail.includes('整理未完成') || detail.includes('处理未完成') || detail.includes('失败');
    if (alarming) {
      return '原音已保存，将在工作记忆与转写组件就绪后自动整理（也可在图谱中点击「智能梳理」立即整理）';
    }
  }
  if (!transcript && act.stage === 'saved_audio_only') {
    if (!detail) {
      return '原音已安全保存，语音转写组件与工作记忆就绪后将在空闲时自动整理，也可在「图谱 → 智能梳理」立即整理';
    }
  }
  const raw = transcript || detail;
  if (!raw) {
    if (act.stage === 'persisted_transcribing') return '原音片段已保存，正在本机转写…';
    if (act.stage === 'filtered_noise') return '环境杂音或空白片段，已自动过滤';
    if (act.stage === 'saved_audio_only') return '原音已安全保存，语音转写组件与工作记忆就绪后将在空闲时自动整理，也可在「图谱 → 智能梳理」立即整理';
    if (act.stage === 'failed') return '原音已保存，将在工作记忆与转写组件就绪后自动整理（也可在图谱中点击「智能梳理」立即整理）';
    return '已记录语音片段';
  }
  const clean = raw.replace(/\s+/g, ' ');
  const quoted = transcript
    ? `“${clean.length > maxLen ? `${clean.slice(0, maxLen)}…` : clean}”`
    : (clean.length > maxLen ? `${clean.slice(0, maxLen)}…` : clean);
  return quoted;
}

export function shouldShowAudioActivityDetail(excerpt: string, detail: string): boolean {
  const cleanDetail = (detail || '').trim().replace(/\s+/g, ' ');
  if (!cleanDetail) return false;
  const cleanExcerpt = (excerpt || '').trim().replace(/\s+/g, ' ');
  return cleanDetail !== cleanExcerpt;
}

export function resolveAudioProcessingCopy(
  processingStage: string | undefined,
): { hubText: string; subtitle: string; detail: string } | null {
  if (processingStage === 'transcribing') {
    return {
      hubText: '正在转写语音片段…',
      subtitle: '原音已自动保存 · 正在本机语音转写…',
      detail: '正在转写语音片段…',
    };
  }
  if (processingStage === 'filing') {
    return {
      hubText: '正在整理为知识…',
      subtitle: '转写完成 · 正在提取知识点并归档…',
      detail: '正在整理为知识…',
    };
  }
  return null;
}

export function resolveAudioPipelineStep(
  audioStatus: AudioStatus | null,
  memoryReady: boolean,
  emergencyStopped: boolean,
  recentActivities: readonly AudioKnowledgeActivity[] = [],
  nowMs = Date.now(),
): 0 | 1 | 2 | 3 | 4 {
  if (!audioStatus || !memoryReady || emergencyStopped) return 0;
  const stage = audioStatus.processing_stage;
  if (stage === 'filing') return 4;
  if (stage === 'transcribing') return 3;
  if (stage === 'recording') return 2;
  const proactiveLive = Boolean(audioStatus.proactive_enabled) &&
    ['recording', 'standby'].includes(audioStatus.proactive_phase ?? '');
  const activeMic = audioStatus.inputs.find(
    i => !i.input_stopped && ['auto_recording', 'recording', 'listening_standby', 'silent'].includes(i.state),
  );
  if (audioStatus.proactive_phase === 'recording' || activeMic?.state === 'auto_recording' || activeMic?.state === 'recording') {
    return 2;
  }
  // Briefly highlight step 4 if a real knowledge filing completed within the last 12 seconds
  const latest = recentActivities[0];
  if (
    latest &&
    (latest.stage === 'filed_project' || latest.stage === 'filed_timeline') &&
    nowMs - latest.recorded_at_ms <= 12_000
  ) {
    return 4;
  }
  if (stage === 'listening' || proactiveLive || activeMic) return 1;
  return 0;
}

export function buildAudioActivityToast(act: AudioKnowledgeActivity): AudioActivityToastSpec | null {
  const excerpt = (act.transcript_excerpt || '').trim().replace(/\s+/g, ' ');
  const desc = excerpt.length > 64 ? `${excerpt.slice(0, 64)}…` : excerpt || undefined;
  switch (act.stage) {
    case 'filed_project':
      return {
        kind: 'success',
        title: `🎙️ 已自动整理入「${act.project_title || '项目'}」`,
        description: desc,
        actionLabel: act.timeline_entry_id || act.project_id ? '查看' : undefined,
        actionKind: act.timeline_entry_id ? 'timeline' : act.project_id ? 'graph' : undefined,
      };
    case 'filed_timeline':
      return {
        kind: 'success',
        title: '🎙️ 语音已保存并沉淀至时间线',
        description: desc,
        actionLabel: act.timeline_entry_id ? '查看' : undefined,
        actionKind: act.timeline_entry_id ? 'timeline' : undefined,
      };
    case 'pending_attribution':
      return {
        kind: 'info',
        title: '🎙️ 语音已转写，请确认归属项目',
        description: desc,
        actionLabel: '去确认',
        actionKind: 'attribution',
      };
    case 'saved_audio_only':
      return {
        kind: 'warning',
        title: '🎙️ 原音已保存 · 待整理',
        description: '语音转写组件与工作记忆就绪后将在空闲时自动整理，也可在「图谱 → 智能梳理」立即整理',
      };
    default:
      // Never spam toasts on persisted_transcribing or filtered_noise
      return null;
  }
}

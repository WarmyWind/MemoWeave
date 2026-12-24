import { BridgeError, rawInvokeRequest } from './invoke';

export type WindowCloseBehavior = 'ask' | 'minimize_to_tray' | 'exit';

export interface SystemErgonomicsSettings {
  launch_at_login: boolean;
  shortcuts_enabled: boolean;
  quick_search_shortcut: string;
  toggle_perception_shortcut: string;
  post_meeting_summary_enabled: boolean;
  close_behavior?: WindowCloseBehavior;
}

export interface SystemErgonomicsSnapshot {
  settings: SystemErgonomicsSettings;
  autostart_registered: boolean;
  shortcut_warnings: string[];
}

export interface PostMeetingSummary {
  id: string;
  meeting_app: string;
  started_at_ms: number;
  ended_at_ms: number;
  duration_sec: number;
  segment_count: number;
  speakers: string[];
  key_points: string[];
  action_items: string[];
  refined_by_ai: boolean;
  materialized_entry_id?: string;
  materialized_node_id?: string;
  created_at_ms: number;
  dismissed: boolean;
}

export interface PostMeetingSummaryMaterializedResult {
  summary: PostMeetingSummary;
  timeline_entry_id: string;
  graph_node_id?: string;
  message: string;
}

export interface PostMeetingSummaryRefinedResult {
  summary: PostMeetingSummary;
  used_ai: boolean;
  note: string;
}

export interface UserMemoryProfile {
  enabled: boolean;
  display_role: string;
  reporting_style: string;
  focus_projects: string[];
  domain_glossary: string[];
  custom_preferences: string;
  updated_at_ms: number;
}

export type WorkBriefingKind = 'daily' | 'weekly';

export interface BriefingSettings {
  daily_enabled: boolean;
  daily_hm: string;
  weekly_enabled: boolean;
  weekly_weekday: number;
  weekly_hm: string;
  updated_at_ms: number;
}

export interface WorkBriefing {
  id: string;
  kind: WorkBriefingKind | string;
  period_label: string;
  title: string;
  summary_md: string;
  progress_items: string[];
  open_todos: string[];
  conflicts: string[];
  deadlines: string[];
  refined_by_ai: boolean;
  dismissed: boolean;
  created_at_ms: number;
}

export interface WorkBriefingGeneratedResult {
  briefing: WorkBriefing;
  created: boolean;
}

export interface WorkBriefingRefinedResult {
  briefing: WorkBriefing;
  used_ai: boolean;
  note: string;
}

export type ErgonomicsAction =
  | { kind: 'get_system_ergonomics' }
  | {
      kind: 'save_system_ergonomics';
      launch_at_login: boolean;
      shortcuts_enabled: boolean;
      quick_search_shortcut: string;
      toggle_perception_shortcut: string;
      post_meeting_summary_enabled: boolean;
      close_behavior?: WindowCloseBehavior;
    }
  | { kind: 'list_post_meeting_summaries' }
  | { kind: 'dismiss_post_meeting_summary'; id: string }
  | { kind: 'materialize_post_meeting_summary'; id: string; create_graph_node?: boolean }
  | { kind: 'refine_post_meeting_summary'; id: string }
  | { kind: 'get_user_memory_profile' }
  | {
      kind: 'save_user_memory_profile';
      enabled: boolean;
      display_role: string;
      reporting_style: string;
      focus_projects: string[];
      domain_glossary: string[];
      custom_preferences: string;
    }
  | { kind: 'get_briefing_settings' }
  | {
      kind: 'save_briefing_settings';
      daily_enabled: boolean;
      daily_hm: string;
      weekly_enabled: boolean;
      weekly_weekday: number;
      weekly_hm: string;
    }
  | { kind: 'list_work_briefings'; include_dismissed?: boolean }
  | { kind: 'generate_work_briefing'; briefing_kind: WorkBriefingKind }
  | { kind: 'refine_work_briefing'; id: string }
  | { kind: 'dismiss_work_briefing'; id: string };

export type ErgonomicsView =
  | {
      kind: 'system_ergonomics';
      settings: SystemErgonomicsSettings;
      autostart_registered: boolean;
      shortcut_warnings: string[];
    }
  | { kind: 'post_meeting_summaries'; summaries: PostMeetingSummary[] }
  | { kind: 'post_meeting_summary_dismissed'; id: string; pending_count: number }
  | {
      kind: 'post_meeting_summary_materialized';
      summary: PostMeetingSummary;
      timeline_entry_id: string;
      graph_node_id?: string;
      message: string;
    }
  | {
      kind: 'post_meeting_summary_refined';
      summary: PostMeetingSummary;
      used_ai: boolean;
      note: string;
    }
  | { kind: 'user_memory_profile'; profile: UserMemoryProfile }
  | { kind: 'briefing_settings'; settings: BriefingSettings }
  | { kind: 'work_briefings'; briefings: WorkBriefing[] }
  | { kind: 'work_briefing_generated'; briefing: WorkBriefing; created: boolean }
  | { kind: 'work_briefing_refined'; briefing: WorkBriefing; used_ai: boolean; note: string }
  | { kind: 'work_briefing_dismissed'; id: string; pending_count: number };

export async function getSystemErgonomics(): Promise<SystemErgonomicsSnapshot> {
  const v = await rawInvokeRequest<ErgonomicsView>({ kind: 'get_system_ergonomics' });
  if (v.kind !== 'system_ergonomics') throw new BridgeError('unexpected_view', '无法读取系统快捷设置。');
  return {
    settings: v.settings,
    autostart_registered: v.autostart_registered,
    shortcut_warnings: v.shortcut_warnings,
  };
}

export async function saveSystemErgonomics(
  input: SystemErgonomicsSettings,
): Promise<SystemErgonomicsSnapshot> {
  const v = await rawInvokeRequest<ErgonomicsView>({ kind: 'save_system_ergonomics', ...input });
  if (v.kind !== 'system_ergonomics') throw new BridgeError('unexpected_view', '保存系统快捷设置失败。');
  return {
    settings: v.settings,
    autostart_registered: v.autostart_registered,
    shortcut_warnings: v.shortcut_warnings,
  };
}

export async function listPostMeetingSummaries(): Promise<PostMeetingSummary[]> {
  const v = await rawInvokeRequest<ErgonomicsView>({ kind: 'list_post_meeting_summaries' });
  if (v.kind !== 'post_meeting_summaries') throw new BridgeError('unexpected_view', '无法读取会后摘要卡片。');
  return v.summaries;
}

export async function dismissPostMeetingSummary(id: string) {
  const v = await rawInvokeRequest<ErgonomicsView>({ kind: 'dismiss_post_meeting_summary', id });
  if (v.kind !== 'post_meeting_summary_dismissed') throw new BridgeError('unexpected_view', '关闭会后摘要失败。');
  return { id: v.id, pending_count: v.pending_count };
}

export async function materializePostMeetingSummary(
  id: string,
  createGraphNode = true,
): Promise<PostMeetingSummaryMaterializedResult> {
  const v = await rawInvokeRequest<ErgonomicsView>({
    kind: 'materialize_post_meeting_summary',
    id,
    create_graph_node: createGraphNode,
  });
  if (v.kind !== 'post_meeting_summary_materialized') {
    throw new BridgeError('unexpected_view', '写入时间线纪要与图谱失败。');
  }
  return {
    summary: v.summary,
    timeline_entry_id: v.timeline_entry_id,
    graph_node_id: v.graph_node_id,
    message: v.message,
  };
}

export async function refinePostMeetingSummary(
  id: string,
): Promise<PostMeetingSummaryRefinedResult> {
  const v = await rawInvokeRequest<ErgonomicsView>({
    kind: 'refine_post_meeting_summary',
    id,
  });
  if (v.kind !== 'post_meeting_summary_refined') {
    throw new BridgeError('unexpected_view', '提炼会议纪要与行动项失败。');
  }
  return {
    summary: v.summary,
    used_ai: v.used_ai,
    note: v.note,
  };
}

export async function getUserMemoryProfile(): Promise<UserMemoryProfile> {
  const v = await rawInvokeRequest<ErgonomicsView>({ kind: 'get_user_memory_profile' });
  if (v.kind !== 'user_memory_profile') throw new BridgeError('unexpected_view', '无法读取长期工作画像。');
  return v.profile;
}

export async function saveUserMemoryProfile(
  input: Omit<UserMemoryProfile, 'updated_at_ms'>,
): Promise<UserMemoryProfile> {
  const v = await rawInvokeRequest<ErgonomicsView>({ kind: 'save_user_memory_profile', ...input });
  if (v.kind !== 'user_memory_profile') throw new BridgeError('unexpected_view', '保存长期工作画像失败。');
  return v.profile;
}

export async function getBriefingSettings(): Promise<BriefingSettings> {
  const v = await rawInvokeRequest<ErgonomicsView>({ kind: 'get_briefing_settings' });
  if (v.kind !== 'briefing_settings') throw new BridgeError('unexpected_view', '无法读取工作简报计划设置。');
  return v.settings;
}

export async function saveBriefingSettings(
  input: Omit<BriefingSettings, 'updated_at_ms'>,
): Promise<BriefingSettings> {
  const v = await rawInvokeRequest<ErgonomicsView>({ kind: 'save_briefing_settings', ...input });
  if (v.kind !== 'briefing_settings') throw new BridgeError('unexpected_view', '保存工作简报计划失败。');
  return v.settings;
}

export async function listWorkBriefings(includeDismissed = false): Promise<WorkBriefing[]> {
  const v = await rawInvokeRequest<ErgonomicsView>({
    kind: 'list_work_briefings',
    include_dismissed: includeDismissed,
  });
  if (v.kind !== 'work_briefings') throw new BridgeError('unexpected_view', '无法读取工作简报列表。');
  return v.briefings;
}

export async function generateWorkBriefing(
  briefingKind: WorkBriefingKind,
): Promise<WorkBriefingGeneratedResult> {
  const v = await rawInvokeRequest<ErgonomicsView>({
    kind: 'generate_work_briefing',
    briefing_kind: briefingKind,
  });
  if (v.kind !== 'work_briefing_generated') throw new BridgeError('unexpected_view', '生成工作简报失败。');
  return { briefing: v.briefing, created: v.created };
}

export async function refineWorkBriefing(id: string): Promise<WorkBriefingRefinedResult> {
  const v = await rawInvokeRequest<ErgonomicsView>({ kind: 'refine_work_briefing', id });
  if (v.kind !== 'work_briefing_refined') throw new BridgeError('unexpected_view', 'AI 润色工作简报失败。');
  return { briefing: v.briefing, used_ai: v.used_ai, note: v.note };
}

export async function dismissWorkBriefing(id: string) {
  const v = await rawInvokeRequest<ErgonomicsView>({ kind: 'dismiss_work_briefing', id });
  if (v.kind !== 'work_briefing_dismissed') throw new BridgeError('unexpected_view', '收起工作简报失败。');
  return { id: v.id, pending_count: v.pending_count };
}

import { BridgeError, rawInvokeRequest } from './invoke';

export type PerceptionScheduleScope = 'both' | 'audio' | 'screen';
export type PerceptionWatchlistMode = 'watchlist_only' | 'all_except_denied';
export type PerceptionAudioState = 'active' | 'sleeping_schedule' | 'snoozed' | 'paused' | 'off';
export type PerceptionScreenState = 'active' | 'waiting_window' | 'sleeping_schedule' | 'snoozed' | 'paused' | 'off';
export type VisualStatus = 'none' | 'pending' | 'done' | 'skipped_no_vision' | 'failed';
export type AudioSensitivityPreset = 'quiet_study' | 'balanced' | 'noisy_office';

export type AudioKnowledgeActivityStage =
  | 'persisted_transcribing'
  | 'filed_project'
  | 'filed_timeline'
  | 'pending_attribution'
  | 'filtered_noise'
  | 'saved_audio_only'
  | 'failed';

export interface AudioKnowledgeActivity {
  id: string;
  recorded_at_ms: number;
  duration_ms: number;
  source_label: string;
  stage: AudioKnowledgeActivityStage;
  transcript_excerpt: string;
  project_id?: string | null;
  project_title?: string | null;
  timeline_entry_id?: string | null;
  entities_extracted: number;
  detail: string;
}

export interface AudioLiveLevel {
  active: boolean;
  device_name?: string;
  rms: number;
  db_fs: number;
  noise_floor_db: number;
  vad_active: boolean;
  clipping: boolean;
  sensitivity: AudioSensitivityPreset;
  updated_ms: number;
}

export type MicSelfCheckVerdict =
  | 'healthy'
  | 'too_quiet'
  | 'muted_or_silent'
  | 'clipping'
  | 'no_device';

export interface MicSelfCheckResult {
  device_name?: string;
  sample_rate: number;
  peak_db: number;
  avg_rms: number;
  noise_floor_db: number;
  signal_detected: boolean;
  clipping: boolean;
  verdict: MicSelfCheckVerdict;
  guidance: string;
}

export interface PerceptionScheduleRule {
  id: string;
  label: string;
  enabled: boolean;
  days_of_week: number[];
  start_hm: string;
  end_hm: string;
  scope: PerceptionScheduleScope;
}

export interface WindowWatchRule {
  id: string;
  label: string;
  enabled: boolean;
  process_names: string[];
  title_include: string[];
  title_exclude: string[];
  capture_text: boolean;
  capture_images: boolean;
  auto_project_id?: string | null;
}

export interface PerceptionPolicy {
  revision: number;
  schedule_enabled: boolean;
  snooze_until_ms?: number | null;
  schedules: PerceptionScheduleRule[];
  watchlist_enabled: boolean;
  watchlist_mode: PerceptionWatchlistMode;
  watchlist: WindowWatchRule[];
  denied_process_names: string[];
  denied_title_keywords: string[];
  image_vision_enabled: boolean;
  allow_visual_chat_context?: boolean;
  auto_archive_enabled: boolean;
  auto_archive_after_days: number;
  hotwords: string[];
  hotword_correction_enabled: boolean;
  hotword_use_kb_names: boolean;
  hotword_fuzzy_pinyin: boolean;
  auto_meeting_dual_track?: boolean;
  meeting_apps?: string[];
  audio_sensitivity?: AudioSensitivityPreset;
  hotwords_revision?: number;
  hotwords_updated_at_ms?: number;
  updated_at_ms: number;
}

export interface MeetingDualTrackStatus {
  enabled: boolean;
  active: boolean;
  meeting_app?: string | null;
  process_id?: number | null;
  local_track_active: boolean;
  remote_track_active: boolean;
  fallback_reason?: string | null;
  echo_suppressed_count?: number;
}

export interface PerceptionStatus {
  audio_state: PerceptionAudioState;
  screen_state: PerceptionScreenState;
  active_schedule_label?: string | null;
  next_transition_ms?: number | null;
  audio_next_transition_ms?: number | null;
  screen_next_transition_ms?: number | null;
  audio_active_schedule_label?: string | null;
  screen_active_schedule_label?: string | null;
  matched_window_rule_id?: string | null;
  matched_window_rule_label?: string | null;
  foreground_process?: string | null;
  foreground_title?: string | null;
  snooze_until_ms?: number | null;
  vision_ready: boolean;
  meeting_dual_track?: MeetingDualTrackStatus;
}

export interface RunningWindowInfo {
  process_name: string;
  title: string;
  pid: number;
  is_denied: boolean;
}

export interface WindowWatchPreset {
  id: string;
  label: string;
  category: string;
  process_names: string[];
  capture_text: boolean;
  capture_images: boolean;
}

export interface AutoArchiveResult {
  archived_count: number;
  archive_bucket: string;
  cutoff_days: number;
}

export interface EventKeyframeData {
  event_id: string;
  mime_type: string;
  data_url: string;
  bytes: number;
}

export interface EventImageAnalysisResult {
  event_id: string;
  visual_status: VisualStatus;
  visual_summary?: string | null;
  visual_model?: string | null;
}

export interface HotwordReplacement {
  from: string;
  to: string;
  start_char: number;
  end_char: number;
  reason: 'alias' | 'exact_pinyin' | 'fuzzy_pinyin' | 'ascii_case' | string;
}

export interface HotwordCorrectionPreview {
  text: string;
  replacements: HotwordReplacement[];
  changed: boolean;
  kb_term_count: number;
}

export interface HotwordSuggestion {
  id: string;
  entry: string;
  term: string;
  wrong_form?: string | null;
  reason: string;
  source_title?: string | null;
  status: 'pending' | 'accepted' | 'dismissed' | string;
  created_at_ms: number;
}

export interface AudioSpeakerClaimResult {
  source_id: string;
  updated_units: number;
  speaker_label: string;
  person_id: string;
  enrolled_voiceprint: boolean;
}

export interface AudioTranscriptUnitUpdatedResult {
  source_id: string;
  source_revision: string;
  unit_index: number;
  text: string;
  suggestions_added: number;
}

export interface HotwordsReappliedResult {
  scanned_sources: number;
  updated_sources: number;
  total_replacements: number;
  summary: string;
}

export type PerceptionAction =
  | { kind: 'get_perception_policy' }
  | { kind: 'save_perception_policy'; expected_revision?: number | null; policy: PerceptionPolicy }
  | { kind: 'get_perception_status' }
  | { kind: 'list_running_windows' }
  | { kind: 'get_window_watch_presets' }
  | { kind: 'snooze_perception_today' }
  | { kind: 'clear_perception_snooze' }
  | { kind: 'run_auto_archive_now' }
  | { kind: 'read_event_keyframe'; event_id: string }
  | { kind: 'analyze_event_image_now'; event_id: string }
  | {
      kind: 'preview_hotword_correction';
      text: string;
      hotwords?: string[];
      hotword_use_kb_names?: boolean;
      hotword_fuzzy_pinyin?: boolean;
    }
  | { kind: 'list_hotword_suggestions' }
  | { kind: 'accept_hotword_suggestion'; id: string }
  | { kind: 'dismiss_hotword_suggestion'; id: string }
  | {
      kind: 'claim_audio_speaker';
      source_id: string;
      unit_index?: number;
      speaker_cluster_id?: string;
      person_name: string;
      person_id?: string;
      enroll_voiceprint?: boolean;
    }
  | { kind: 'update_audio_transcript_unit'; source_id: string; unit_index: number; text: string }
  | { kind: 'reapply_hotwords_recent'; days?: number }
  | { kind: 'get_audio_live_level' }
  | { kind: 'run_mic_self_check'; duration_ms?: number };

export type PerceptionView =
  | { kind: 'perception_policy'; policy: PerceptionPolicy }
  | { kind: 'perception_status'; status: PerceptionStatus }
  | { kind: 'running_windows'; windows: RunningWindowInfo[] }
  | { kind: 'window_watch_presets'; presets: WindowWatchPreset[] }
  | { kind: 'auto_archive_completed'; result: AutoArchiveResult }
  | { kind: 'event_keyframe'; keyframe: EventKeyframeData }
  | { kind: 'event_image_analyzed'; result: EventImageAnalysisResult }
  | { kind: 'hotword_correction_preview'; preview: HotwordCorrectionPreview }
  | { kind: 'hotword_suggestions'; suggestions: HotwordSuggestion[] }
  | { kind: 'hotword_suggestion_updated'; suggestion: HotwordSuggestion; policy: PerceptionPolicy; pending_count: number }
  | ({ kind: 'audio_speaker_claimed' } & AudioSpeakerClaimResult)
  | ({ kind: 'audio_transcript_unit_updated' } & AudioTranscriptUnitUpdatedResult)
  | ({ kind: 'hotwords_reapplied' } & HotwordsReappliedResult)
  | { kind: 'audio_live_level'; level: AudioLiveLevel }
  | { kind: 'mic_self_check_result'; result: MicSelfCheckResult };

export async function getPerceptionPolicy() {
  const v = await rawInvokeRequest<PerceptionView>({ kind: 'get_perception_policy' });
  if (v.kind !== 'perception_policy') throw new BridgeError('unexpected_view', '无法读取感知策略。');
  return v.policy;
}
export async function savePerceptionPolicy(policy: PerceptionPolicy, expected_revision?: number | null) {
  const v = await rawInvokeRequest<PerceptionView>({ kind: 'save_perception_policy', expected_revision, policy });
  if (v.kind !== 'perception_policy') throw new BridgeError('unexpected_view', '保存感知策略失败。');
  return v.policy;
}
export async function getPerceptionStatus() {
  const v = await rawInvokeRequest<PerceptionView>({ kind: 'get_perception_status' });
  if (v.kind !== 'perception_status') throw new BridgeError('unexpected_view', '无法读取感知运行状态。');
  return v.status;
}
export async function listRunningWindows() {
  const v = await rawInvokeRequest<PerceptionView>({ kind: 'list_running_windows' });
  if (v.kind !== 'running_windows') throw new BridgeError('unexpected_view', '无法获取当前可见窗口列表。');
  return v.windows;
}
export async function getWindowWatchPresets() {
  const v = await rawInvokeRequest<PerceptionView>({ kind: 'get_window_watch_presets' });
  if (v.kind !== 'window_watch_presets') throw new BridgeError('unexpected_view', '无法读取窗口监控预设。');
  return v.presets;
}
export async function snoozePerceptionToday() {
  const v = await rawInvokeRequest<PerceptionView>({ kind: 'snooze_perception_today' });
  if (v.kind !== 'perception_policy') throw new BridgeError('unexpected_view', '暂停今日感知失败。');
  return v.policy;
}
export async function clearPerceptionSnooze() {
  const v = await rawInvokeRequest<PerceptionView>({ kind: 'clear_perception_snooze' });
  if (v.kind !== 'perception_policy') throw new BridgeError('unexpected_view', '取消今日暂停失败。');
  return v.policy;
}
export async function runAutoArchiveNow() {
  const v = await rawInvokeRequest<PerceptionView>({ kind: 'run_auto_archive_now' });
  if (v.kind !== 'auto_archive_completed') throw new BridgeError('unexpected_view', '执行自动归档失败。');
  return v.result;
}
export async function readEventKeyframe(event_id: string) {
  const v = await rawInvokeRequest<PerceptionView>({ kind: 'read_event_keyframe', event_id });
  if (v.kind !== 'event_keyframe') throw new BridgeError('unexpected_view', '无法读取事件关键帧。');
  return v.keyframe;
}
export async function analyzeEventImageNow(event_id: string) {
  const v = await rawInvokeRequest<PerceptionView>({ kind: 'analyze_event_image_now', event_id });
  if (v.kind !== 'event_image_analyzed') throw new BridgeError('unexpected_view', '分析事件关键帧失败。');
  return v.result;
}
export async function previewHotwordCorrection(input: {
  text: string;
  hotwords?: string[];
  hotword_use_kb_names?: boolean;
  hotword_fuzzy_pinyin?: boolean;
}) {
  const v = await rawInvokeRequest<PerceptionView>({ kind: 'preview_hotword_correction', ...input });
  if (v.kind !== 'hotword_correction_preview') throw new BridgeError('unexpected_view', '热词纠偏试测失败。');
  return v.preview;
}
export async function listHotwordSuggestions() {
  const v = await rawInvokeRequest<PerceptionView>({ kind: 'list_hotword_suggestions' });
  if (v.kind !== 'hotword_suggestions') throw new BridgeError('unexpected_view', '无法读取热词纠偏建议。');
  return v.suggestions;
}
export async function acceptHotwordSuggestion(id: string) {
  const v = await rawInvokeRequest<PerceptionView>({ kind: 'accept_hotword_suggestion', id });
  if (v.kind !== 'hotword_suggestion_updated') throw new BridgeError('unexpected_view', '加入热词库失败。');
  return { suggestion: v.suggestion, policy: v.policy, pending_count: v.pending_count };
}
export async function dismissHotwordSuggestion(id: string) {
  const v = await rawInvokeRequest<PerceptionView>({ kind: 'dismiss_hotword_suggestion', id });
  if (v.kind !== 'hotword_suggestion_updated') throw new BridgeError('unexpected_view', '忽略热词建议失败。');
  return { suggestion: v.suggestion, policy: v.policy, pending_count: v.pending_count };
}
export async function claimAudioSpeaker(input: {
  source_id: string;
  unit_index?: number;
  speaker_cluster_id?: string;
  person_name: string;
  person_id?: string;
  enroll_voiceprint?: boolean;
}): Promise<AudioSpeakerClaimResult> {
  const v = await rawInvokeRequest<PerceptionView>({ kind: 'claim_audio_speaker', ...input });
  if (v.kind !== 'audio_speaker_claimed') throw new BridgeError('unexpected_view', '认领说话人失败。');
  return {
    source_id: v.source_id,
    updated_units: v.updated_units,
    speaker_label: v.speaker_label,
    person_id: v.person_id,
    enrolled_voiceprint: v.enrolled_voiceprint,
  };
}
export async function updateAudioTranscriptUnit(
  sourceId: string,
  unitIndex: number,
  text: string,
): Promise<AudioTranscriptUnitUpdatedResult> {
  const v = await rawInvokeRequest<PerceptionView>({
    kind: 'update_audio_transcript_unit',
    source_id: sourceId,
    unit_index: unitIndex,
    text,
  });
  if (v.kind !== 'audio_transcript_unit_updated') throw new BridgeError('unexpected_view', '保存转写修改失败。');
  return {
    source_id: v.source_id,
    source_revision: v.source_revision,
    unit_index: v.unit_index,
    text: v.text,
    suggestions_added: v.suggestions_added,
  };
}
export async function reapplyHotwordsRecent(days?: number): Promise<HotwordsReappliedResult> {
  const v = await rawInvokeRequest<PerceptionView>({ kind: 'reapply_hotwords_recent', days });
  if (v.kind !== 'hotwords_reapplied') throw new BridgeError('unexpected_view', '重新应用热词纠偏失败。');
  return {
    scanned_sources: v.scanned_sources,
    updated_sources: v.updated_sources,
    total_replacements: v.total_replacements,
    summary: v.summary,
  };
}

export async function getAudioLiveLevel(): Promise<AudioLiveLevel> {
  const v = await rawInvokeRequest<PerceptionView>({ kind: 'get_audio_live_level' });
  if (v.kind !== 'audio_live_level') throw new BridgeError('unexpected_view', '无法读取实时音频电平。');
  return v.level;
}

export async function runMicSelfCheck(duration_ms = 2000): Promise<MicSelfCheckResult> {
  const v = await rawInvokeRequest<PerceptionView>({ kind: 'run_mic_self_check', duration_ms });
  if (v.kind !== 'mic_self_check_result') throw new BridgeError('unexpected_view', '麦克风自检未能完成。');
  return v.result;
}

import type { AudioStatus, PerceptionStatus, Status } from '../bridge';
import { resolveAudioProcessingCopy } from '../features/audio/audioActivityHelpers';
import { summarizePerceptionHubBadge } from '../features/settings/perceptionHelpers';

export const sourceTitles: Record<'microphone' | 'screen' | 'phone', string> = {
  microphone: '麦克风',
  screen: '工作窗口',
  phone: '手机同步',
};

export interface CaptureHubSummary {
  emergencyStopped: boolean;
  hasActiveCapture: boolean;
  proactiveEnabled: boolean;
  proactivePhase: string;
  proactiveCardPhase: string;
  proactiveSubtitle: string;
  hubVisualState: string;
  hubText: string;
  policyBadge: ReturnType<typeof summarizePerceptionHubBadge>;
}

export function deriveCaptureHubSummary(
  status: Status | null,
  audioStatus: AudioStatus | null,
  perceptionStatus: PerceptionStatus | null,
  memoryReady: boolean,
): CaptureHubSummary {
  const emergencyStopped = Boolean(status?.global_stopped);
  const activeSourcesCount = status?.sources.filter(s => s.state === 'ready').length ?? 0;
  const waitingSourcesCount = status?.sources.filter(s => s.state === 'waiting_ack').length ?? 0;
  const failedSourcesCount = status?.sources.filter(s => s.state === 'failed').length ?? 0;
  const pausedSourcesCount = status?.sources.filter(s => s.state === 'paused').length ?? 0;
  const micSource = status?.sources.find(s => s.id === 'microphone');
  const screenSource = status?.sources.find(s => s.id === 'screen');
  const phoneSource = status?.sources.find(s => s.id === 'phone');
  const transitionalMic = micSource?.state === 'waiting_ack';
  const screenWaiting = screenSource?.state === 'waiting_ack';
  const phoneWaiting = phoneSource?.state === 'waiting_ack';
  const proactiveEnabled = memoryReady && Boolean(audioStatus?.proactive_enabled);
  const proactivePhase = proactiveEnabled ? (audioStatus?.proactive_phase ?? 'off') : 'off';
  const proactiveLive = proactiveEnabled && (proactivePhase === 'standby' || proactivePhase === 'recording' || proactivePhase === 'paused');
  const processingCopy = !emergencyStopped && memoryReady
    ? resolveAudioProcessingCopy(audioStatus?.processing_stage)
    : null;

  const proactiveCardPhase = emergencyStopped ? 'paused'
    : !memoryReady ? 'locked'
    : processingCopy ? 'processing'
    : !proactiveEnabled ? 'off'
    : ['recording', 'snoozed', 'sleeping_schedule', 'paused', 'standby'].includes(proactivePhase) ? proactivePhase
    : 'off';

  const proactiveSubtitle = emergencyStopped ? '已急停 · 请先恢复后台与新工作'
    : !memoryReady ? '需先开启本机工作记忆才能启用主动感知'
    : processingCopy ? processingCopy.subtitle
    : !proactiveEnabled ? '已关闭 · 说话不自动录制'
    : proactivePhase === 'recording' ? '检测到人声 · 正在录制'
    : proactivePhase === 'snoozed' ? '今日已暂停 · 已布防（次日 00:00 恢复）'
    : proactivePhase === 'sleeping_schedule' ? '非感知时段 · 已布防（休眠中）'
    : proactivePhase === 'paused' ? '已暂停监听'
    : proactivePhase === 'standby' ? '监听待机中 · 静音不存空片'
    : proactivePhase === 'waiting_model' ? '等待语音组件就绪'
    : proactivePhase === 'no_microphone' ? '未检测到可用麦克风'
    : proactivePhase === 'unavailable' ? '麦克风输入异常，请核对设备'
    : '监听已停止 · 可重新开启';

  const hasActiveCapture = activeSourcesCount > 0 || waitingSourcesCount > 0 || pausedSourcesCount > 0 || failedSourcesCount > 0 || proactiveLive;
  const phonePolicyState = perceptionStatus?.audio_state;
  const hubVisualState = emergencyStopped ? 'emergency-stopped'
    : failedSourcesCount > 0 ? 'issue'
    : processingCopy ? 'vad-processing'
    : proactiveEnabled && proactivePhase === 'recording' ? 'vad-recording'
    : proactiveEnabled && (proactivePhase === 'standby' || transitionalMic) ? 'vad-standby'
    : activeSourcesCount > 0 ? 'active'
    : waitingSourcesCount > 0 ? 'vad-standby'
    : pausedSourcesCount > 0 || ['paused', 'snoozed', 'sleeping_schedule'].includes(proactivePhase) ? 'paused'
    : 'idle';

  const hubText = emergencyStopped ? '采集已急停'
    : failedSourcesCount > 0 ? '采集需核对'
    : processingCopy ? processingCopy.hubText
    : proactiveEnabled && proactivePhase === 'recording' ? '检测到人声 · 录制中'
    : proactiveEnabled && (proactivePhase === 'standby' || transitionalMic) ? '主动感知 · 监听中'
    : activeSourcesCount > 0 ? (activeSourcesCount === 1 && phoneSource?.state === 'ready' ? (phonePolicyState === 'snoozed' ? '手机今日已暂停' : phonePolicyState === 'sleeping_schedule' ? '手机非感知休眠中' : '手机收音中') : `正在采集 (${activeSourcesCount})`)
    : screenWaiting && waitingSourcesCount === 1 ? (screenSource?.detail.includes('退出') ? '窗口感知 · 停止中' : '窗口感知 · 等待前台')
    : phoneWaiting && waitingSourcesCount === 1 ? (phoneSource?.detail === '已授权 · 手机待机' ? '手机同步 · 已授权' : phoneSource?.detail.startsWith('已授权') ? '手机同步 · 待同步' : '手机同步 · 待确认')
    : waitingSourcesCount > 0 ? '本机采集 · 运行中'
    : proactiveEnabled && proactivePhase === 'snoozed' ? '今日已暂停 · 已布防'
    : proactiveEnabled && proactivePhase === 'sleeping_schedule' ? '非感知时段 · 休眠中'
    : pausedSourcesCount === 1 && phoneSource?.state === 'paused' ? (phoneSource.detail.includes('今日已暂停') ? '手机今日已暂停' : phoneSource.detail.includes('休眠') ? '手机非感知休眠中' : '采集已暂停')
    : pausedSourcesCount > 0 || proactivePhase === 'paused' ? '采集已暂停'
    : '本机采集 · 待机';

  return {
    emergencyStopped,
    hasActiveCapture,
    proactiveEnabled,
    proactivePhase,
    proactiveCardPhase,
    proactiveSubtitle,
    hubVisualState,
    hubText,
    policyBadge: emergencyStopped ? null : summarizePerceptionHubBadge(perceptionStatus),
  };
}

export function formatCaptureSourceDetail(
  id: 'microphone' | 'screen' | 'phone',
  status: Status | null,
  audioStatus: AudioStatus | null,
  perceptionStatus: PerceptionStatus | null,
  summary: CaptureHubSummary,
): string {
  const s = status?.sources.find(src => src.id === id);
  const fallbackDetail = (s?.detail || '未就绪 · 点击配置').replace(/，/g, ' · ').replace(/[。.]+\s*$/, '');
  if (id === 'microphone' && audioStatus) {
    const micInput = audioStatus.inputs.find(i => i.input === 'microphone');
    if (summary.emergencyStopped) return '音频输入已停止';
    const processingCopy = resolveAudioProcessingCopy(audioStatus.processing_stage);
    if (processingCopy) return processingCopy.detail;
    if (micInput?.cleanup_pending) return micInput.input_stopped ? '音频已停采 · 正在处理已缓存片段' : '正在等待音频输入停采回执';
    if (summary.proactiveEnabled && (summary.proactivePhase === 'recording' || micInput?.state === 'auto_recording')) return '检测到人声 · 正在录制';
    if (summary.proactiveEnabled && (summary.proactivePhase === 'standby' || micInput?.state === 'listening_standby')) return '主动感知 · 监听待机';
    if (summary.proactiveEnabled && summary.proactivePhase === 'snoozed') return '今日已暂停 · 已布防';
    if (summary.proactiveEnabled && summary.proactivePhase === 'sleeping_schedule') return '非感知时段 · 已布防';
    if (summary.proactiveEnabled && (summary.proactivePhase === 'paused' || micInput?.state === 'paused' || micInput?.state === 'pausing')) return '已暂停采集';
    if (micInput?.state === 'recording') return '正在记录';
    if (micInput?.state === 'silent') return '输入正常 · 当前安静';
    if (micInput?.state === 'paused' || micInput?.state === 'pausing') return '已暂停采集';
    if (micInput?.state === 'stopped') return '音频输入已停止';
    if (micInput?.state === 'starting') return '正在打开所选音频输入';
    if (!micInput && audioStatus.inputs.length === 0) return '尚未选择音频输入';
  } else if (id === 'phone' && s) {
    const phonePolicyState = perceptionStatus?.audio_state;
    if (s.detail.includes('今日已暂停') || (phonePolicyState === 'snoozed' && (s.state === 'ready' || s.state === 'paused'))) return '手机今日已暂停';
    if (s.detail.includes('休眠') || (phonePolicyState === 'sleeping_schedule' && (s.state === 'ready' || s.state === 'paused'))) return '手机非感知休眠中';
  }
  return fallbackDetail;
}

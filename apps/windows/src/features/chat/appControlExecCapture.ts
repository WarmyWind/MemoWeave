import { request } from '../../bridge';
import { cardSummaryText, type AppControlExecResult } from './appControlExec';
import type { AppControlCardData, AppControlHost, AppControlIntent, StatusRowItem } from './appControlTypes';

export type CaptureControlIntent = Extract<
  AppControlIntent,
  | { kind: 'capture_inspect' }
  | { kind: 'proactive_vad_toggle' }
  | { kind: 'windows_list' }
  | { kind: 'window_capture_start' }
  | { kind: 'window_capture_stop' }
  | { kind: 'phone_start_qr' }
  | { kind: 'phone_stop' }
  | { kind: 'phone_status' }
  | { kind: 'phone_grant_capture' }
  | { kind: 'phone_pause_capture' }
>;

function matchWindow(query: string, label: string): boolean {
  const q = query.trim().toLowerCase();
  const l = label.toLowerCase();
  if (!q) return false;
  if (l.includes(q)) return true;
  if ((q.includes('记事本') || q.includes('notepad')) && (l.includes('记事本') || l.includes('notepad'))) return true;
  if ((q.includes('浏览器') || q.includes('edge') || q.includes('chrome')) && (l.includes('edge') || l.includes('chrome'))) return true;
  if ((q.includes('代码') || q.includes('vscode') || q.includes('code')) && l.includes('visual studio code')) return true;
  return false;
}

const CAPTURE_STATE_LABELS: Record<string, string> = {
  stopped: '已停止',
  running: '运行中',
  observing: '观察中',
  processing: '识别中',
  recording: '录制中',
  auto_recording: '人声录制中',
  standby: '监听待机',
  listening_standby: '监听待机',
  idle: '空闲',
  paused: '已暂停',
  pausing: '暂停中',
  sleeping_schedule: '非感知时段休眠',
  snoozed: '今日已暂停',
  waiting_window: '等待前台窗口',
  waiting_model: '等待语音组件',
  starting: '启动中',
  active: '运行中',
  off: '已关闭',
  silent: '当前安静',
  unavailable: '暂不可用',
  storage_blocked: '存储空间不足',
  no_microphone: '未检测到麦克风',
};

function localizeCaptureState(state: string | null | undefined, fallback = '待机'): string {
  if (!state) return fallback;
  return CAPTURE_STATE_LABELS[state] ?? state;
}

export async function executeCaptureAndPhoneControl(
  intent: CaptureControlIntent,
  host: AppControlHost,
): Promise<AppControlExecResult> {
  switch (intent.kind) {
    case 'capture_inspect': {
      const [statusRes, audioRes, inputsRes, screenRes, phoneRes] = await Promise.all([
        request({ kind: 'get_status' }).catch(() => null),
        request({ kind: 'get_audio_capture_status' }).catch(() => null),
        request({ kind: 'list_audio_inputs' }).catch(() => null),
        request({ kind: 'get_screen_capture_status' }).catch(() => null),
        request({ kind: 'get_phone_sync_settings' }).catch(() => null),
      ]);
      const st = statusRes?.kind === 'status' ? statusRes.status : null;
      const au = audioRes?.kind === 'audio_capture_status' ? audioRes : null;
      const mics = inputsRes?.kind === 'audio_inputs' ? inputsRes.options : [];
      const sc = screenRes?.kind === 'screen_capture_status' ? screenRes : null;
      const ph = phoneRes?.kind === 'phone_sync_settings' ? phoneRes.settings : null;
      const rows: StatusRowItem[] = [
        {
          label: '麦克风与主动感知',
          value: au?.proactive_enabled
            ? `主动感知已开启（${au.proactive_phase === 'recording' ? '人声录制中' : localizeCaptureState(au.proactive_phase, '运行中')}）`
            : st?.sources.find(s => s.id === 'microphone')?.detail || '待机未开启',
          tone: au?.proactive_enabled && !['sleeping_schedule', 'snoozed', 'paused', 'off'].includes(au.proactive_phase || '') ? 'ok' : 'neutral',
          actionLabel: '配置音频',
          settingsTarget: 'microphone',
        },
        {
          label: '工作窗口感知',
          value: sc?.input ? `${sc.input.label}（${localizeCaptureState(sc.input.state, '待机')}）` : '未选择采集窗口',
          tone: sc?.input && !['stopped', 'paused', 'unavailable', 'storage_blocked'].includes(sc.input.state)
            ? 'ok'
            : sc?.input && ['unavailable', 'storage_blocked'].includes(sc.input.state)
              ? 'warn'
              : 'neutral',
          actionLabel: '配置窗口',
          settingsTarget: 'screen',
        },
        {
          label: '手机局域网同步',
          value: ph?.listener ? `监听中 ${ph.listener} · ${ph.devices.length} 台已配对` : '未开启局域网监听',
          tone: ph?.listener ? 'ok' : 'neutral',
          actionLabel: '连接手机',
          settingsTarget: 'phone',
        },
      ];
      const card: AppControlCardData = {
        card: 'capture_overview',
        title: '采集状态与可用麦克风',
        globalStopped: Boolean(st?.global_stopped),
        memoryEnabled: st?.memory_ready !== false,
        proactiveEnabled: Boolean(au?.proactive_enabled),
        proactivePhase: au?.proactive_phase ?? 'off',
        rows,
        microphones: mics,
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'proactive_vad_toggle': {
      const au = await request({ kind: 'get_audio_capture_status' }).catch(() => null);
      const curOn = au?.kind === 'audio_capture_status' ? Boolean(au.proactive_enabled) : false;
      if (curOn === intent.enabled) {
        const card: AppControlCardData = {
          card: 'receipt',
          domain: 'capture',
          title: `主动感知（VAD 自动收音）已处于${intent.enabled ? '开启' : '关闭'}状态`,
          statusLabel: intent.enabled ? '监听中' : '已关闭',
          tone: 'ok',
          summary: `无需重复调整，主动感知当前为${intent.enabled ? '开启' : '关闭'}状态。`,
        };
        return { card, summary: cardSummaryText(card) };
      }
      const card: AppControlCardData = {
        card: 'confirm_toggle',
        actionKind: intent.enabled ? 'vad_enable' : 'vad_disable',
        title: intent.enabled ? '开启主动感知（VAD 自动收音）' : '关闭主动感知（VAD 自动收音）',
        description: intent.enabled
          ? '开启后将使用本机离线 Silero VAD 监听人声，仅在检测到说话时自动分段录音并转录，静音不保存空音频。（若尚未开启工作记忆将一并启用。）'
          : '关闭后立即停止后台麦克风人声监听，不再自动录制新语音。',
        currentState: `当前状态：${curOn ? '已开启' : '未开启'}`,
        confirmLabel: intent.enabled ? '确认开启主动感知' : '确认关闭主动感知',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'windows_list':
    case 'window_capture_start': {
      const [winRes, scRes] = await Promise.all([
        request({ kind: 'list_screen_windows' }),
        request({ kind: 'get_screen_capture_status' }).catch(() => null),
      ]);
      if (winRes.kind !== 'screen_windows') throw Error('未能读取可采集窗口列表。');
      const activeLabel = scRes?.kind === 'screen_capture_status' ? scRes.input?.label ?? null : null;
      if (intent.kind === 'window_capture_start' && intent.query) {
        const hit = winRes.options.find(w => matchWindow(intent.query, w.label));
        if (hit) {
          const mem = await request({ kind: 'get_memory_settings' });
          let policy = mem.kind === 'memory_settings' ? mem.settings.policy_revision : winRes.policy_revision;
          if (mem.kind === 'memory_settings' && !mem.settings.enabled) {
            const enabled = await request({ kind: 'set_memory_settings', enabled: true, expected_policy: policy });
            if (enabled.kind === 'memory_settings') policy = enabled.settings.policy_revision;
          }
          await request({ kind: 'start_screen_window', selection: hit.id, expected_policy: policy });
          await host.onRefreshStatus();
          const card: AppControlCardData = {
            card: 'window_picker',
            title: `已开启对「${hit.label}」的窗口感知`,
            activeLabel: hit.label,
            windows: winRes.options,
            startedLabel: hit.label,
          };
          return { card, summary: cardSummaryText(card) };
        }
      }
      const card: AppControlCardData = {
        card: 'window_picker',
        title: intent.kind === 'window_capture_start' && intent.query
          ? `未找到匹配「${intent.query}」的窗口，请从下方选择`
          : '当前可采集的工作窗口',
        activeLabel,
        windows: winRes.options,
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'window_capture_stop': {
      await request({ kind: 'stop_screen_capture' });
      await host.onRefreshStatus();
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'capture',
        title: '已停止窗口感知',
        statusLabel: '已停止',
        tone: 'ok',
        summary: '已立即停止当前工作窗口的屏幕文字采集（OCR）。',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'phone_start_qr': {
      let cur = await request({ kind: 'get_phone_sync_settings' });
      if (cur.kind !== 'phone_sync_settings') throw Error('未能读取手机同步配置。');
      let settings = cur.settings;
      if (!settings.listener) {
        const addr = settings.suggested_listener || '0.0.0.0:37277';
        const started = await request({ kind: 'start_phone_sync', address: addr });
        if (started.kind === 'phone_sync_settings') settings = started.settings;
        await host.onRefreshStatus();
      }
      const codeView = await request({ kind: 'create_phone_pair_code' });
      if (codeView.kind !== 'phone_pair_code') throw Error('未能生成手机配对二维码。');
      const card: AppControlCardData = {
        card: 'phone_qr',
        title: '手机局域网同步与配对二维码',
        listener: settings.listener || settings.suggested_listener || '局域网监听已开启',
        pairingCode: codeView.pairing.code,
        expiresInSeconds: codeView.pairing.expires_in_seconds,
        deviceCount: settings.devices.length,
        pendingApproval: settings.pending_approval,
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'phone_stop': {
      await request({ kind: 'stop_phone_sync' });
      await host.onRefreshStatus();
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'phone',
        title: '已停止手机局域网监听',
        statusLabel: '已停止',
        tone: 'ok',
        summary: '局域网监听已关闭，手机端将无法继续连接电脑端直至重新开启。',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'phone_status': {
      const view = await request({ kind: 'get_phone_sync_settings' });
      if (view.kind !== 'phone_sync_settings') throw Error('未能读取手机同步状态。');
      const s = view.settings;
      const rows: StatusRowItem[] = [
        { label: '局域网监听', value: s.listener ? `已开启 (${s.listener})` : '未开启', tone: s.listener ? 'ok' : 'warn' },
        { label: '已配对手机', value: `${s.devices.length} 台`, tone: s.devices.length > 0 ? 'ok' : 'neutral' },
        ...s.devices.map(d => ({
          label: `手机 ${d.device.slice(0, 8)}`,
          value: `${d.capture_until ? `已授权采集至 ${new Date(d.capture_until.utc).toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit' })}` : '待授权'} · 已接收 ${d.stored_sources} 条`,
          tone: (d.capture_until ? 'ok' : 'warn') as 'ok' | 'warn',
        })),
      ];
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'phone',
        title: '手机配对与同步状态',
        statusLabel: s.listener ? (s.devices.length ? `${s.devices.length} 台已配对` : '等待扫码') : '未开启监听',
        tone: s.listener ? 'ok' : 'warn',
        summary: s.devices.length
          ? '已配对手机可在同一局域网下同步录音、草稿与桌面待办。'
          : '尚未配对手机，可对我说「开启手机局域网监听并生成配对二维码」。',
        rows,
        ctaLabel: '打开手机同步设置',
        ctaSettingsTarget: 'phone',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'phone_grant_capture':
    case 'phone_pause_capture': {
      const view = await request({ kind: 'get_phone_sync_settings' });
      if (view.kind !== 'phone_sync_settings') throw Error('未能读取手机配对列表。');
      const dev = view.settings.devices[0];
      if (!dev) {
        const card: AppControlCardData = {
          card: 'receipt',
          domain: 'phone',
          title: intent.kind === 'phone_grant_capture' ? '尚未配对手机，无法授予采集权限' : '当前无已配对手机',
          statusLabel: '需先配对',
          tone: 'warn',
          summary: '请先对我说「帮我开启手机局域网监听并生成配对二维码」完成手机扫码配对，再授权手机采集。',
          ctaLabel: '打开手机同步设置',
          ctaSettingsTarget: 'phone',
        };
        return { card, summary: cardSummaryText(card) };
      }
      if (intent.kind === 'phone_grant_capture') {
        const mem = await request({ kind: 'get_memory_settings' });
        let policy = view.settings.policy_revision ?? (mem.kind === 'memory_settings' ? mem.settings.policy_revision : 1);
        if (mem.kind === 'memory_settings' && !mem.settings.enabled) {
          const on = await request({ kind: 'set_memory_settings', enabled: true, expected_policy: mem.settings.policy_revision });
          if (on.kind === 'memory_settings') policy = on.settings.policy_revision;
        }
        await request({
          kind: 'grant_phone_capture',
          device: dev.device,
          expected_generation: dev.generation,
          expected_policy: policy,
          minutes: intent.minutes,
        });
        await host.onRefreshStatus();
        const card: AppControlCardData = {
          card: 'receipt',
          domain: 'phone',
          title: `已授权手机采集 ${intent.minutes} 分钟`,
          statusLabel: '已授权',
          tone: 'ok',
          summary: `已为手机 ${dev.device.slice(0, 8)} 授予 ${intent.minutes} 分钟采集与同步权限。`,
        };
        return { card, summary: cardSummaryText(card) };
      }
      await request({ kind: 'pause_phone_capture', device: dev.device, expected_generation: dev.generation });
      await host.onRefreshStatus();
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'phone',
        title: '已暂停手机采集授权',
        statusLabel: '已暂停',
        tone: 'warn',
        summary: `已暂停手机 ${dev.device.slice(0, 8)} 的采集授权。`,
      };
      return { card, summary: cardSummaryText(card) };
    }
  }
}

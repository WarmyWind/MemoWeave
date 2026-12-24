import type { AppControlExecResult } from './appControlExec';
import { executeCaptureAndPhoneControl } from './appControlExecCapture';
import { executeKbControl } from './appControlExecKb';
import { executePerceptionControl } from './appControlExecPerception';
import { executeSettingsAndModelControl } from './appControlExecSettings';
import type { AppControlHost, AppControlIntent } from './appControlTypes';

export async function executeAppControlExtra(
  intent: AppControlIntent,
  host: AppControlHost,
): Promise<AppControlExecResult> {
  switch (intent.kind) {
    case 'capture_inspect':
    case 'proactive_vad_toggle':
    case 'windows_list':
    case 'window_capture_start':
    case 'window_capture_stop':
    case 'phone_start_qr':
    case 'phone_stop':
    case 'phone_status':
    case 'phone_grant_capture':
    case 'phone_pause_capture':
      return executeCaptureAndPhoneControl(intent, host);

    case 'perception_schedule_set':
    case 'perception_schedule_disable':
    case 'perception_snooze_today':
    case 'perception_snooze_clear':
    case 'perception_watchlist_add':
    case 'perception_watchlist_toggle':
    case 'perception_hotwords_add':
    case 'perception_hotwords_toggle':
    case 'perception_meeting_dual_track_toggle':
    case 'perception_status_inspect':
      return executePerceptionControl(intent, host);

    case 'model_inspect':
    case 'harness_scan':
    case 'provider_switch':
    case 'external_memory_consent':
    case 'model_probe':
    case 'open_settings':
    case 'navigate':
      return executeSettingsAndModelControl(intent, host);

    case 'memory_search':
    case 'person_verify':
    case 'kb_curate_graph':
    case 'kb_curate_timeline':
    case 'kb_smart_archive':
    case 'kb_create_node':
    case 'kb_create_timeline':
    case 'kb_merge_nodes':
      return executeKbControl(intent, host);

    default:
      throw Error('暂不支持的本地控制指令。');
  }
}

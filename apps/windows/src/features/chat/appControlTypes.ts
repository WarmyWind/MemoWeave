import type { Appearance } from '../appearance/appearance';
import type { SettingsTarget } from '../settings/SettingsWorkspace';
import type {
  AudioInputOption,
  ExternalAgent,
  QuickSearchResults,
  ScreenWindowOption,
  SystemReminderItem,
} from '../../bridge';

export type AppControlHost = {
  appearance: Appearance;
  onAppearance: (next: Appearance) => void;
  onNavigate: (page: 'chat' | 'timeline' | 'graph' | 'people') => void;
  onSettings: (target: SettingsTarget) => void;
  onReplayOnboarding: () => void;
  onRefreshStatus: () => Promise<void>;
  onAgentSwitched: () => void;
  onOpenTask: (id: string) => void;
  onOpenReport: (id: string) => void;
  onOpenObservation: (id: string) => void;
  onOpenObservations: () => void;
  onOpenEvent?: (id: string) => void;
  onOpenGraphNode?: (id: string) => void;
};

export type AppControlIntent =
  | { kind: 'emergency_stop' }
  | { kind: 'resume_global_work' }
  | { kind: 'pause_capture' }
  | { kind: 'resume_capture' }
  | { kind: 'appearance_inspect' }
  | { kind: 'appearance_set_mode'; mode: Appearance['mode'] }
  | { kind: 'appearance_set_accent'; accentName: string }
  | { kind: 'appearance_set_font_size'; fontSizePx?: number; deltaPx?: number; resetDefault?: boolean; presetLabel?: string }
  | { kind: 'owner_inspect' }
  | { kind: 'owner_set'; name: string }
  | { kind: 'todos_check' }
  | { kind: 'notifications_list' }
  | { kind: 'notifications_mark_all_read' }
  | { kind: 'reminders_toggle'; enabled: boolean }
  | { kind: 'onboarding_replay' }
  | { kind: 'memory_inspect' }
  | { kind: 'memory_toggle'; enabled: boolean }
  | { kind: 'semantic_rebuild' }
  | { kind: 'retention_inspect' }
  | { kind: 'retention_set'; audioDays?: number; workDays?: number; executionDays?: number; diagnosticDays?: number }
  | { kind: 'import_open' }
  | { kind: 'capture_inspect' }
  | { kind: 'proactive_vad_toggle'; enabled: boolean }
  | { kind: 'perception_schedule_set'; label: string; daysOfWeek: number[]; startHm: string; endHm: string; scope: 'both' | 'audio' | 'screen' }
  | { kind: 'perception_schedule_disable' }
  | { kind: 'perception_snooze_today' }
  | { kind: 'perception_snooze_clear' }
  | { kind: 'perception_watchlist_add'; appQueries: string[] }
  | { kind: 'perception_watchlist_toggle'; enabled: boolean }
  | { kind: 'perception_hotwords_add'; entries: string[] }
  | { kind: 'perception_hotwords_toggle'; enabled: boolean }
  | { kind: 'perception_meeting_dual_track_toggle'; enabled: boolean }
  | { kind: 'perception_status_inspect' }
  | { kind: 'windows_list' }
  | { kind: 'window_capture_start'; query: string }
  | { kind: 'window_capture_stop' }
  | { kind: 'phone_start_qr' }
  | { kind: 'phone_stop' }
  | { kind: 'phone_status' }
  | { kind: 'phone_grant_capture'; minutes: number }
  | { kind: 'phone_pause_capture' }
  | { kind: 'model_inspect' }
  | { kind: 'harness_scan' }
  | { kind: 'provider_switch'; backend: 'builtin_pi' | 'codex' | 'agy' | 'pi' | 'hermes' }
  | { kind: 'external_memory_consent'; enabled: boolean }
  | { kind: 'model_probe' }
  | { kind: 'navigate'; target: 'timeline' | 'graph' | 'people' }
  | { kind: 'open_settings'; target: SettingsTarget; label: string }
  | { kind: 'memory_search'; query: string }
  | { kind: 'person_verify'; name: string }
  | { kind: 'kb_curate_graph' }
  | { kind: 'kb_curate_timeline' }
  | { kind: 'kb_smart_archive'; targetName?: string }
  | { kind: 'kb_create_node'; nodeKind: 'project' | 'person' | 'topic' | 'decision' | 'note'; title: string }
  | { kind: 'kb_create_timeline'; title: string; occurredTime?: string }
  | { kind: 'kb_merge_nodes'; sourceName: string; targetName: string };

export type StatusRowItem = {
  label: string;
  value: string;
  tone?: 'ok' | 'warn' | 'danger' | 'neutral';
  actionLabel?: string;
  settingsTarget?: SettingsTarget;
};

export type AppControlCardData =
  | {
      card: 'receipt';
      domain: 'appearance' | 'profile' | 'memory' | 'capture' | 'phone' | 'model' | 'nav' | 'safety';
      title: string;
      statusLabel: string;
      tone: 'ok' | 'warn' | 'danger' | 'info';
      summary: string;
      rows?: StatusRowItem[];
      steps?: string[];
      ctaLabel?: string;
      ctaSettingsTarget?: SettingsTarget;
      ctaNavigate?: 'timeline' | 'graph' | 'people';
    }
  | {
      card: 'confirm_toggle';
      actionKind: 'memory_enable' | 'memory_disable' | 'vad_enable' | 'vad_disable' | 'external_memory_enable' | 'external_memory_disable' | 'reminders_enable' | 'reminders_disable';
      title: string;
      description: string;
      currentState: string;
      confirmLabel: string;
      applied?: boolean;
      appliedText?: string;
    }
  | {
      card: 'owner_for_todos';
      title: string;
      description: string;
      savedName?: string;
    }
  | {
      card: 'todos_list';
      title: string;
      ownerName: string | null;
      tasks: { id: string; title: string; due: string; state: string }[];
      candidates: { id: string; title: string; due: string | null; source: string }[];
    }
  | {
      card: 'notifications';
      title: string;
      unreadCount: number;
      remindersEnabled: boolean;
      items: SystemReminderItem[];
      markedRead?: boolean;
    }
  | {
      card: 'capture_overview';
      title: string;
      globalStopped: boolean;
      memoryEnabled: boolean;
      proactiveEnabled: boolean;
      proactivePhase: string;
      rows: StatusRowItem[];
      microphones: AudioInputOption[];
    }
  | {
      card: 'window_picker';
      title: string;
      activeLabel: string | null;
      windows: ScreenWindowOption[];
      startedLabel?: string;
    }
  | {
      card: 'phone_qr';
      title: string;
      listener: string;
      pairingCode: string;
      expiresInSeconds: number;
      deviceCount: number;
      pendingApproval: { request: string; device: string; public_key_sha256: string } | null;
    }
  | {
      card: 'import_picker';
      title: string;
      memoryEnabled: boolean;
      importedNames?: string[];
    }
  | {
      card: 'model_overview';
      title: string;
      activeLabel: string;
      ready: boolean;
      agents: ExternalAgent[];
      summary?: string;
      rows?: StatusRowItem[];
    }
  | {
      card: 'memory_search';
      title: string;
      query: string;
      results: QuickSearchResults;
    }
  | {
      card: 'person_verify';
      title: string;
      queryName: string;
      matches: { name: string; identity: string | null; role: string | null; evidence: string | null; confirmed: boolean }[];
      confirmedName?: string;
    }
  | {
      card: 'offline_memory_fallback';
      title: string;
      query: string;
      results: QuickSearchResults;
      graphNodes: Array<{ id: string; label: string; kind: string; time_label?: string | null }>;
      unconfiguredReason?: string;
    };

export type PersistedAppControlPayload = {
  __appControl: true;
  card: AppControlCardData;
};

export function isPersistedAppControl(value: unknown): value is PersistedAppControlPayload {
  return !!value && typeof value === 'object' && (value as Record<string, unknown>).__appControl === true && typeof (value as Record<string, unknown>).card === 'object';
}

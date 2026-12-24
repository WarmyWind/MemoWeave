import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { build } from 'esbuild';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '..');
const cacheDir = path.join(root, 'node_modules', '.cache');
fs.mkdirSync(cacheDir, { recursive: true });

async function loadTs(relPath) {
  const out = path.join(
    cacheDir,
    `mw-r51-${path.basename(relPath)}.${process.pid}.${Date.now()}.${Math.random().toString(36).slice(2, 6)}.mjs`,
  );
  await build({
    entryPoints: [path.resolve(root, relPath)],
    bundle: true,
    format: 'esm',
    platform: 'node',
    jsx: 'automatic',
    packages: 'external',
    loader: { '.css': 'empty' },
    outfile: out,
  });
  try {
    return await import(pathToFileURL(out).href);
  } finally {
    fs.rmSync(out, { force: true });
  }
}

const folderHelpersMod = await loadTs('src/features/import/folderImportHelpers.ts');
const folderCardMod = await loadTs('src/features/import/ConversationalFolderImportCard.tsx');
const audioActMod = await loadTs('src/features/audio/audioActivityHelpers.ts');
const captureHubHelpersMod = await loadTs('src/app/captureHubHelpers.ts');
const audioSettingsMod = await loadTs('src/features/settings/AudioSettingsPane.tsx');
const importTrayMod = await loadTs('src/features/import/ImportTray.tsx');
const sessionHelpersMod = await loadTs('src/features/chat/sessionHistoryHelpers.ts');
const sidebarMod = await loadTs('src/app/AppSidebar.tsx');
const chatPrimitivesMod = await loadTs('src/features/chat/ChatStreamPrimitives.tsx');
const settingsMetaMod = await loadTs('src/features/settings/settingsMeta.tsx');
const settingsWorkspaceMod = await loadTs('src/features/settings/SettingsWorkspace.tsx');

const baseStatus = {
  mode: 'local',
  today: '2026-12-22',
  timezone: 'Asia/Shanghai',
  core_ready: true,
  memory_ready: true,
  chat_ready: true,
  detail: '',
  sources: [{ id: 'microphone', label: '麦克风', state: 'ready', detail: '监听待机' }],
  initial_event: null,
};

// ---------------------------------------------------------------------------
// BUG-1 [P0]: Two-Phase Folder Picker + Zero Unmount Race in Empty Chat
// ---------------------------------------------------------------------------
test('BUG-1: Two-phase pickLocalFolder contract, initial stage resolution, and zero unmount race in ChatFolderImportSession', () => {
  assert.equal(folderHelpersMod.resolveInitialFolderImportStage(null), 'input');
  assert.equal(
    folderHelpersMod.resolveInitialFolderImportStage({ nonce: 1, mode: 'path', path: 'D:\\Work\\星桥资料' }),
    'scanning',
  );
  assert.equal(
    folderHelpersMod.resolveInitialFolderImportStage({
      nonce: 2,
      mode: 'plan',
      plan: { plan_id: 'p1', root_path: 'D:\\Work', root_name: 'Work', large_file_threshold_mb: 100, scan_elapsed_ms: 12, total_dirs: 2, total_files: 5, total_bytes: 1024, parseable_files: 5, noise_files: 0, noise_bytes: 0, large_files: [], groups: [], merged_group_count: 0, questions: [], summary: 'ok' },
    }),
    'preview',
  );
  assert.equal(folderHelpersMod.shouldStartFreshSessionForFolderImport(false, true), false);
  assert.equal(folderHelpersMod.shouldStartFreshSessionForFolderImport(true, true), true);
  assert.equal(folderHelpersMod.shouldStartFreshSessionForFolderImport(true, false), false);

  // SSR immediately mounts visible scanning card with selected path (NO initial false unmount!)
  const scanningHtml = renderToStaticMarkup(
    createElement(folderCardMod.ChatFolderImportSession, {
      trigger: { nonce: 101, mode: 'path', path: 'D:\\Work\\星桥项目资料', startFreshSession: true },
      sessionId: 'sess-fresh',
      onOpenGraphNode: () => {},
      onDismiss: () => {},
    }),
  );
  assert.ok(scanningHtml.includes('data-testid="conversational-folder-import-card"'));
  assert.ok(scanningHtml.includes('data-stage="scanning"'));
  assert.ok(scanningHtml.includes('正在扫描目录结构…'));
  assert.ok(scanningHtml.includes('D:\\Work\\星桥项目资料'));

  // Preview stage renders plan summary, >=2 preset options, and confirm CTA cleanly
  const samplePlan = {
    plan_id: 'plan-51',
    root_path: 'D:\\Work\\星桥项目资料',
    root_name: '星桥项目资料',
    large_file_threshold_mb: 100,
    scan_elapsed_ms: 38,
    total_dirs: 4,
    total_files: 18,
    total_bytes: 4_800_000,
    parseable_files: 15,
    noise_files: 3,
    noise_bytes: 4200,
    large_files: [],
    groups: [
      {
        id: 'g1',
        canonical_name: '星桥迁移专项',
        category: 'project',
        importance: 'high',
        file_count: 10,
        parseable_count: 10,
        total_bytes: 3_200_000,
        large_file_count: 0,
        merged_from: ['2026-Q4/星桥', '汇报/星桥'],
        sub_topics: ['压测', '回滚'],
        sample_files: ['迁移方案.docx'],
        rationale: '识别为推进项目',
        default_include: true,
      },
    ],
    merged_group_count: 1,
    questions: [
      {
        id: 'q_merge',
        kind: 'merge',
        title: '发现跨目录同名主题，是否合并为同一项目节点？',
        detail: '建议合并以便统一追踪。',
        examples: ['2026-Q4/星桥', '汇报/星桥'],
        options: [
          { id: 'merge_all', label: '自动合并同名主题', description: '建立统一项目层级', recommended: true },
          { id: 'keep_split', label: '按原目录分开建节点', description: '保留各自目录边界', recommended: false },
        ],
      },
    ],
    summary: '已识别 1 个推进项目，建议自动合并跨目录同名主题。',
  };
  const previewHtml = renderToStaticMarkup(
    createElement(folderCardMod.ChatFolderImportSession, {
      trigger: { nonce: 102, mode: 'plan', plan: samplePlan },
      sessionId: 'sess-fresh',
      onOpenGraphNode: () => {},
      onDismiss: () => {},
    }),
  );
  assert.ok(previewHtml.includes('data-stage="preview"'));
  assert.ok(previewHtml.includes('星桥项目资料'));
  assert.ok(previewHtml.includes('自动合并同名主题'));
  assert.ok(previewHtml.includes('按原目录分开建节点'));
  assert.ok(previewHtml.includes('确认方案并开始分层整理'));

  // Structural guards: pickLocalFolder contract + NO dangerous onActiveChange(visible) unmount race
  const kbContractsSrc = fs.readFileSync(path.join(root, 'src/kbContracts.ts'), 'utf8');
  const kbBridgeSrc = fs.readFileSync(path.join(root, 'src/bridge/kb.ts'), 'utf8');
  const cardSrc = fs.readFileSync(path.join(root, 'src/features/import/ConversationalFolderImportCard.tsx'), 'utf8');
  const mainSrc = fs.readFileSync(path.join(root, 'src/main.tsx'), 'utf8');
  const chatSrc = fs.readFileSync(path.join(root, 'src/features/chat/ChatPane.tsx'), 'utf8');
  const builtinSrc = fs.readFileSync(path.join(root, 'src/features/chat/BuiltinChatPane.tsx'), 'utf8');

  assert.ok(kbContractsSrc.includes("kind: 'pick_local_folder'"));
  assert.ok(kbContractsSrc.includes("kind: 'local_folder_picked'"));
  assert.ok(kbBridgeSrc.includes('export async function pickLocalFolder'));
  assert.ok(!cardSrc.includes('onActiveChange'), 'ChatFolderImportSession must NOT expose auto-false onActiveChange');
  assert.ok(cardSrc.includes('onDismiss'), 'ChatFolderImportSession must use explicit onDismiss');
  assert.ok(mainSrc.includes('pickLocalFolder('));
  assert.ok(mainSrc.includes('startFreshSession:true'));
  assert.ok(chatSrc.includes('pickLocalFolder('));
  assert.ok(builtinSrc.includes('pickLocalFolder('));
});

// ---------------------------------------------------------------------------
// BUG-3 [P1]: Real-Time Audio Auto-Persistence & Knowledge Filing Perception
// ---------------------------------------------------------------------------
test('BUG-3: AudioKnowledgeActivity helpers, CaptureHub processing_stage, and AudioSettings 4-step pipeline & log', () => {
  const now = 1_766_360_000_000;
  const rawList = [
    {
      id: 'act-1',
      recorded_at_ms: now - 15_000,
      duration_ms: 8200,
      source_label: '主动感知麦克风',
      stage: 'persisted_transcribing',
      transcript_excerpt: '',
      entities_extracted: 0,
      detail: '原音已落盘',
    },
    {
      id: 'act-2',
      recorded_at_ms: now - 180_000,
      duration_ms: 14_500,
      source_label: '会议双轨',
      stage: 'pending_attribution',
      transcript_excerpt: '把玄武冷备压测脚本在周四前合并上线。',
      entities_extracted: 1,
      detail: '待确认项目归属',
    },
  ];
  const upgraded = {
    id: 'act-1',
    recorded_at_ms: now - 12_000,
    duration_ms: 8200,
    source_label: '主动感知麦克风',
    stage: 'filed_project',
    transcript_excerpt: '下周三前完成星桥迁移压测与灰度回滚演练。',
    project_id: 'proj:star',
    project_title: '星桥迁移方案',
    timeline_entry_id: 'tl-99',
    entities_extracted: 3,
    detail: '已自动归入项目并提取 3 项知识',
  };

  const merged = audioActMod.mergeAudioActivities(rawList, [upgraded], 12);
  assert.equal(merged.length, 2);
  assert.equal(merged[0].id, 'act-1');
  assert.equal(merged[0].stage, 'filed_project');
  assert.equal(merged[0].entities_extracted, 3);

  // Stage formatting & non-spammy toast rules
  assert.equal(audioActMod.formatAudioActivityStage(merged[0]).label, '已归入「星桥迁移方案」');
  assert.equal(audioActMod.formatAudioActivityStage(merged[0]).tone, 'positive');
  assert.equal(audioActMod.formatAudioDurationShort(8200), '8s');
  assert.equal(audioActMod.formatRelativeAudioTime(now - 10_000, now), '刚刚');

  const projToast = audioActMod.buildAudioActivityToast(merged[0]);
  assert.equal(projToast?.kind, 'success');
  assert.ok(projToast?.title.includes('星桥迁移方案'));
  assert.equal(projToast?.actionLabel, '查看');

  const pendingToast = audioActMod.buildAudioActivityToast(merged[1]);
  assert.equal(pendingToast?.kind, 'info');
  assert.equal(pendingToast?.actionLabel, '去确认');

  const savedOnlyToast = audioActMod.buildAudioActivityToast({ ...merged[0], stage: 'saved_audio_only' });
  assert.equal(savedOnlyToast?.kind, 'warning');
  assert.ok(savedOnlyToast?.title.includes('原音已保存'));

  // Must NOT spam toasts on transcribing or filtered noise
  assert.equal(audioActMod.buildAudioActivityToast({ ...merged[0], stage: 'persisted_transcribing' }), null);
  assert.equal(audioActMod.buildAudioActivityToast({ ...merged[0], stage: 'filtered_noise' }), null);

  // CaptureHub reflects processing_stage = 'transcribing' & 'filing'
  const transcribingAudio = {
    kind: 'audio_capture_status',
    model_state: 'ready',
    inputs: [],
    proactive_enabled: true,
    proactive_phase: 'standby',
    processing_stage: 'transcribing',
  };
  const sumTranscribing = captureHubHelpersMod.deriveCaptureHubSummary(baseStatus, transcribingAudio, null, true);
  assert.equal(sumTranscribing.hubText, '正在转写语音片段…');
  assert.equal(sumTranscribing.hubVisualState, 'vad-processing');
  assert.equal(
    captureHubHelpersMod.formatCaptureSourceDetail('microphone', baseStatus, transcribingAudio, null, sumTranscribing),
    '正在转写语音片段…',
  );

  const filingAudio = { ...transcribingAudio, processing_stage: 'filing' };
  const sumFiling = captureHubHelpersMod.deriveCaptureHubSummary(baseStatus, filingAudio, null, true);
  assert.equal(sumFiling.hubText, '正在整理为知识…');
  assert.equal(audioActMod.resolveAudioPipelineStep(filingAudio, true, false), 4);
  assert.equal(audioActMod.resolveAudioPipelineStep(transcribingAudio, true, false), 3);

  // AudioSettingsPane renders 4-step pipeline + recent activity log + does NOT render MeetingDualTrackCard inline
  const audioPaneHtml = renderToStaticMarkup(
    createElement(audioSettingsMod.AudioSettingsPane, {
      connected: true,
      memoryReady: true,
      initialAudioStatus: filingAudio,
      recentActivities: merged,
      onChanged: async () => {},
      onOpenEvent: () => {},
      onOpenGraphNode: () => {},
      onOpenAudioAttribution: () => {},
    }),
  );
  assert.ok(audioPaneHtml.includes('data-testid="audio-knowledge-pipeline"'));
  for (const label of ['监听收音', '自动保存', '本机转写纠偏', '归档知识图谱']) {
    assert.ok(audioPaneHtml.includes(label), `Missing pipeline step "${label}"`);
  }
  assert.ok(audioPaneHtml.includes('data-testid="audio-knowledge-activity-log"'));
  assert.ok(audioPaneHtml.includes('已归入「星桥迁移方案」'));
  assert.ok(audioPaneHtml.includes('+3 知识点'));
  assert.ok(audioPaneHtml.includes('查看时间线'));
  assert.ok(audioPaneHtml.includes('前往项目图谱'));
  assert.ok(audioPaneHtml.includes('去对话确认归属'));
  assert.ok(!audioPaneHtml.includes('meeting-dual-track-card'), 'MeetingDualTrackCard must live on its own dedicated sub-page');

  // main.tsx binds real-time memoweave-audio-activity event
  const mainSrc = fs.readFileSync(path.join(root, 'src/main.tsx'), 'utf8');
  assert.ok(mainSrc.includes("'memoweave-audio-activity'"));
});

// ---------------------------------------------------------------------------
// UI-1 [P1]: Deduplicated ImportTray + BatchImports
// ---------------------------------------------------------------------------
test('UI-1: ImportTray + BatchImports render ONE unified 导入本地资料 card with zero duplicate buttons', () => {
  const html = renderToStaticMarkup(
    createElement(importTrayMod.ImportTray, {
      connected: true,
      memoryReady: true,
      onChanged: async () => {},
      onStartFolderImport: () => {},
    }),
  );
  assert.equal((html.match(/导入本地资料/g) || []).length, 1, 'Expected exactly one 导入本地资料 heading');
  assert.equal((html.match(/智能整理文件夹/g) || []).length, 1, 'Expected exactly one 智能整理文件夹 button');
  assert.equal((html.match(/选择文件/g) || []).length, 1, 'Expected exactly one 选择文件 button');
  assert.ok(!html.includes('加入本地资料'), 'Duplicate 加入本地资料 card must be removed completely');
});

// ---------------------------------------------------------------------------
// UI-2 [P1]: ChatGPT-Style Unified Left Sidebar History Under 图谱 (No 2nd Column)
// ---------------------------------------------------------------------------
test('UI-2: Unified left sidebar renders grouped 历史对话 under 图谱 and removes 2nd column from Chat', () => {
  const now = new Date('2026-12-22T15:00:00+08:00').getTime();
  const sessions = [
    { id: 's-pin', title: '星桥迁移核心纪要', backend: 'codex', model: 'gpt-5', updated_at_ms: now - 5 * 86_400_000, pinned: true, turns: [] },
    { id: 's-today', title: '今日压测复盘', backend: 'builtin_pi', model: 'gemini', updated_at_ms: now - 10_000, turns: [] },
    { id: 's-yest', title: '昨日需求评审', backend: 'codex', model: 'gpt-5', updated_at_ms: now - 26 * 3_600_000, turns: [] },
    { id: 's-old', title: '上月归档汇总', backend: 'mobile', source: 'mobile', model: null, updated_at_ms: now - 10 * 86_400_000, turns: [] },
  ];

  const grouped = sessionHelpersMod.groupChatSessions(sessions, '', now);
  assert.deepEqual(grouped.map(g => g.label), ['置顶', '今天', '昨天', '更早']);
  assert.equal(sessionHelpersMod.groupChatSessions(sessions, '压测', now).length, 1);

  const sidebarHtml = renderToStaticMarkup(
    createElement(sidebarMod.AppSidebar, {
      settings: false,
      onboardingOpen: false,
      page: 'chat',
      settingsTarget: 'capture',
      status: baseStatus,
      audioStatus: null,
      perceptionStatus: null,
      memoryReady: true,
      settingsRevision: 1,
      captureHubOpen: false,
      proactiveBusy: false,
      proactiveError: '',
      chatSessions: sessions,
      activeChatSessionId: 's-today',
      onExitSettings: () => {},
      onSelectSettingsGroup: () => {},
      onOpenSearch: () => {},
      onSelectPage: () => {},
      onNewChat: () => {},
      onSelectChatSession: () => {},
      onDeleteChatSession: () => {},
      onRenameChatSession: () => {},
      onTogglePinChatSession: () => {},
      onCaptureHubOpenChange: () => {},
      onToggleProactive: async () => {},
      onOpenSettings: () => {},
      onPerceptionStatus: () => {},
      onRefreshStatus: async () => {},
      onRefreshCaptureStatus: () => {},
      onOpenTask: () => {},
      onNotificationsOpenChange: () => {},
      onNotificationAction: () => {},
      onToggleSettingsGear: () => {},
    }),
  );

  // Divider sits between primary nav (图谱) and 历史对话
  const graphIdx = sidebarHtml.indexOf('图谱');
  const dividerIdx = sidebarHtml.indexOf('class="rail-divider"');
  const historyIdx = sidebarHtml.indexOf('data-testid="rail-chat-history"');
  assert.ok(graphIdx > 0 && dividerIdx > graphIdx && historyIdx > dividerIdx, 'rail-divider & 历史对话 must appear directly below 图谱');
  assert.ok(sidebarHtml.includes('data-testid="rail-new-chat-btn"'));
  assert.ok(sidebarHtml.includes('星桥迁移核心纪要'));
  assert.ok(sidebarHtml.includes('今日压测复盘'));
  assert.ok(sidebarHtml.includes('rail-history-item is-active'));

  // ChatToolbarHeader no longer renders redundant 历史会话 button & Chat panes no longer render SessionSidebar
  const toolbarHtml = renderToStaticMarkup(
    createElement(chatPrimitivesMod.ChatToolbarHeader, {
      connectionSlot: createElement('span', null, 'Codex'),
      newDisabled: false,
      onNewSession: () => {},
    }),
  );
  assert.ok(!toolbarHtml.includes('历史会话'), 'ChatToolbarHeader must not render duplicate 历史会话 toggle');

  const chatSrc = fs.readFileSync(path.join(root, 'src/features/chat/ChatPane.tsx'), 'utf8');
  const builtinSrc = fs.readFileSync(path.join(root, 'src/features/chat/BuiltinChatPane.tsx'), 'utf8');
  assert.ok(!chatSrc.includes('<SessionSidebar'), 'ChatPane must not render 2nd-column SessionSidebar');
  assert.ok(!builtinSrc.includes('<SessionSidebar'), 'BuiltinChatPane must not render 2nd-column SessionSidebar');
});

// ---------------------------------------------------------------------------
// UI-3 [P1]: Paginated Settings by Sub-Menu + Top Horizontal Quick-Switch Bar
// ---------------------------------------------------------------------------
test('UI-3: resolveSettingsSubTarget, SettingsWorkspace pagination & top quick-switch subnav bar', () => {
  assert.equal(settingsMetaMod.resolveSettingsSubTarget('capture'), 'audio');
  assert.equal(settingsMetaMod.resolveSettingsSubTarget('watchlist'), 'screen');
  assert.equal(settingsMetaMod.resolveSettingsSubTarget('memory'), 'retention');
  assert.equal(settingsMetaMod.resolveSettingsSubTarget('model'), 'external_agents');
  assert.equal(settingsMetaMod.resolveSettingsSubTarget('personal'), 'owner');
  assert.equal(settingsMetaMod.resolveSettingsSubTarget('appearance'), 'theme');
  assert.equal(settingsMetaMod.resolveSettingsSubTarget('font_size'), 'theme');
  assert.equal(settingsMetaMod.resolveSettingsSubTarget('meeting_dual_track'), 'audio');
  assert.equal(settingsMetaMod.resolveSettingsSubTarget('advanced'), 'dev_integrations');

  // Import sub-menu label consolidated to 资料导入与工作目录
  assert.equal(
    settingsMetaMod.settingsSubItems.find(s => s.target === 'import')?.label,
    '资料导入与工作目录',
  );

  const mkWorkspaceProps = target => ({
    status: baseStatus,
    memoryReady: true,
    revision: 1,
    target,
    onTarget: () => {},
    refresh: async () => {},
    modelChanged: () => {},
    guide: { progress: null, open: false, busy: false, error: '', start: async () => {}, visit: async () => {}, advance: async () => {}, skipAll: async () => {}, navigate: () => {} },
    appearance: { mode: 'light', theme: 'paper', font_size_px: 14 },
    onAppearance: () => {},
    onGuide: () => {},
    onClose: () => {},
    onStartFolderImport: () => {},
  });

  // 1) capture -> defaults to audio, renders top quick-switch bar with 3 crisp sub-tabs, and ONLY audio page
  const captureDefaultHtml = renderToStaticMarkup(
    createElement(settingsWorkspaceMod.SettingsWorkspace, mkWorkspaceProps('capture')),
  );
  assert.ok(captureDefaultHtml.includes('data-testid="settings-subnav-bar"'));
  assert.ok(captureDefaultHtml.includes('role="tablist"'));
  assert.ok(captureDefaultHtml.includes('data-subtarget="audio"'));
  assert.ok(captureDefaultHtml.includes('data-subtarget="screen"'));
  assert.ok(captureDefaultHtml.includes('data-subtarget="phone"'));
  assert.ok(captureDefaultHtml.includes('data-settings-target="audio"'));
  assert.ok(!captureDefaultHtml.includes('data-settings-target="phone"'), 'Paginated capture/audio must NOT stack PhoneSyncPane');
  assert.ok(!captureDefaultHtml.includes('data-settings-target="screen"'), 'Paginated capture/audio must NOT stack ScreenSettingsPane');

  // 2) legacy alias capture/meeting_dual_track -> lands on audio page with MeetingDualTrackCard anchor
  const meetingHtml = renderToStaticMarkup(
    createElement(settingsWorkspaceMod.SettingsWorkspace, mkWorkspaceProps('meeting_dual_track')),
  );
  assert.ok(meetingHtml.includes('data-settings-target="meeting_dual_track"'));
  assert.ok(meetingHtml.includes('meeting-dual-track-card'));

  // 3) memory/import -> renders deduplicated ImportTray + WatchedFolders ONLY (not Backup or Retention)
  const importHtml = renderToStaticMarkup(
    createElement(settingsWorkspaceMod.SettingsWorkspace, mkWorkspaceProps('import')),
  );
  assert.ok(importHtml.includes('data-settings-target="import"'));
  assert.ok(importHtml.includes('资料导入与工作目录'));
  assert.ok(!importHtml.includes('data-settings-target="backup"'));
  assert.ok(!importHtml.includes('data-settings-target="retention"'));

  // 4) model/external_agents vs model/builtin_llm strictly separated
  const extModelHtml = renderToStaticMarkup(
    createElement(settingsWorkspaceMod.SettingsWorkspace, mkWorkspaceProps('external_agents')),
  );
  assert.ok(extModelHtml.includes('data-settings-target="external_agents"'));
  assert.ok(!extModelHtml.includes('data-settings-target="builtin_llm"'));
  assert.ok(!extModelHtml.includes('data-settings-target="local_mcp"'));

  const builtinModelHtml = renderToStaticMarkup(
    createElement(settingsWorkspaceMod.SettingsWorkspace, mkWorkspaceProps('builtin_llm')),
  );
  assert.ok(builtinModelHtml.includes('data-settings-target="builtin_llm"'));
  assert.ok(!builtinModelHtml.includes('data-settings-target="external_agents"'));

  // 5) AppSidebar in Settings mode highlights resolved sub-target when opened at group-level 'capture'
  const settingsSidebarHtml = renderToStaticMarkup(
    createElement(sidebarMod.AppSidebar, {
      settings: true,
      onboardingOpen: false,
      page: 'timeline',
      settingsTarget: 'capture',
      status: baseStatus,
      audioStatus: null,
      perceptionStatus: null,
      memoryReady: true,
      settingsRevision: 1,
      captureHubOpen: false,
      proactiveBusy: false,
      proactiveError: '',
      onExitSettings: () => {},
      onSelectSettingsGroup: () => {},
      onOpenSearch: () => {},
      onSelectPage: () => {},
      onCaptureHubOpenChange: () => {},
      onToggleProactive: async () => {},
      onOpenSettings: () => {},
      onPerceptionStatus: () => {},
      onRefreshStatus: async () => {},
      onRefreshCaptureStatus: () => {},
      onOpenTask: () => {},
      onNotificationsOpenChange: () => {},
      onNotificationAction: () => {},
      onToggleSettingsGear: () => {},
    }),
  );
  assert.match(settingsSidebarHtml, /class="rail-sub-item is-active"[^>]*><span>语音与会议采集<\/span>/);
});

// ---------------------------------------------------------------------------
// R52 Polish Fixes: P2-2 (Audio Dedup), P3-1 (Settings Wrap), P3-2 (Auto-Isolated Chip & Header Alignment)
// ---------------------------------------------------------------------------
test('R52 P2-2: shouldShowAudioActivityDetail suppresses duplicate filtered-noise detail and empty footer', () => {
  // Pure helper behavior
  assert.equal(
    audioActMod.shouldShowAudioActivityDetail(
      '已过滤短噪音/静音片段，未写入知识库',
      '已过滤短噪音/静音片段，未写入知识库',
    ),
    false,
  );
  assert.equal(
    audioActMod.shouldShowAudioActivityDetail(
      '已过滤短噪音/静音片段，未写入知识库',
      '  已过滤短噪音/静音片段，未写入知识库  ',
    ),
    false,
  );
  assert.equal(
    audioActMod.shouldShowAudioActivityDetail('已过滤短噪音/静音片段，未写入知识库', ''),
    false,
  );
  assert.equal(
    audioActMod.shouldShowAudioActivityDetail(
      '“请把Q4预算控制在120万元以内。”',
      '已自动落盘、转写并沉淀至今日时间线',
    ),
    true,
  );

  const now = 1_766_360_000_000;
  const noiseOnlyHtml = renderToStaticMarkup(
    createElement(audioSettingsMod.AudioSettingsPane, {
      connected: true,
      memoryReady: true,
      initialAudioStatus: {
        kind: 'audio_capture_status',
        model_state: 'ready',
        inputs: [],
        proactive_enabled: false,
      },
      recentActivities: [
        {
          id: 'act-noise-1',
          recorded_at_ms: now - 5_000,
          duration_ms: 4000,
          source_label: '麦克风 · ATR USB',
          stage: 'filtered_noise',
          transcript_excerpt: '',
          entities_extracted: 0,
          detail: '已过滤短噪音/静音片段，未写入知识库',
        },
      ],
      onChanged: async () => {},
      onOpenEvent: () => {},
      onOpenGraphNode: () => {},
      onOpenAudioAttribution: () => {},
    }),
  );

  // Filtered-noise copy appears ONCE (in excerpt), never duplicated in detail/footer
  assert.equal(
    (noiseOnlyHtml.match(/已过滤短噪音\/静音片段，未写入知识库/g) || []).length,
    1,
    'Filtered-noise activity row must NOT duplicate its verbatim message twice',
  );
  assert.ok(!noiseOnlyHtml.includes('audio-activity-log-detail'), 'Duplicate detail span must be suppressed');
  assert.ok(!noiseOnlyHtml.includes('audio-activity-log-footer'), 'Empty footer must be omitted when no detail or buttons');
});

test('R52 P3-1 & P3-2: settings header subtitle full width, folder auto-isolated chip & crisp header alignment', () => {
  // P3-1: settings.css removes premature text-wrap: balance on .settings-card-head p
  const settingsCss = fs.readFileSync(path.join(root, 'src/features/settings/settings.css'), 'utf8');
  const headPMatch = settingsCss.match(/\.settings-card-head p\s*\{[^}]*\}/);
  assert.ok(headPMatch, 'Expected .settings-card-head p CSS rule');
  assert.ok(!headPMatch[0].includes('text-wrap: balance'), '.settings-card-head p must not force premature mid-word wrap');
  assert.ok(settingsCss.includes('.settings-card-head > div:first-child { min-width: 0; flex: 1; }'));

  // P3-2: folder-import.css keeps .fi-card-head-main flexible and actions pinned right on top row
  const fiCss = fs.readFileSync(path.join(root, 'src/features/import/folder-import.css'), 'utf8');
  const fiHeadMain = fiCss.match(/\.fi-card-head-main\s*\{[^}]*\}/);
  assert.ok(fiHeadMain && fiHeadMain[0].includes('flex: 1;') && fiHeadMain[0].includes('min-width: 0;'));
  assert.ok(fiCss.includes('.fi-group-auto-isolated'));

  // Pure helper behavior for auto-isolated junk/misc clusters
  const noiseGroup = {
    id: 'g-noise',
    canonical_name: '临时杂项',
    category: 'unrelated',
    importance: 'low',
    file_count: 2,
    parseable_count: 0,
    total_bytes: 14,
    large_file_count: 0,
    merged_from: [],
    sub_topics: [],
    sample_files: ['a.pyc', 'cache.tmp'],
    rationale: '识别为工程代码/脚本/缓存目录',
    default_include: false,
  };
  const parseableMiscGroup = { ...noiseGroup, id: 'g-misc', parseable_count: 2 };
  const projectGroup = {
    id: 'g-proj',
    canonical_name: '星桥二期上线项目',
    category: 'project',
    importance: 'medium',
    file_count: 2,
    parseable_count: 2,
    total_bytes: 396,
    large_file_count: 0,
    merged_from: [],
    sub_topics: [],
    sample_files: ['plan.md'],
    rationale: '识别为独立工作专项',
    default_include: true,
  };

  assert.equal(folderHelpersMod.isFolderClusterAutoIsolated(noiseGroup, {}), true);
  assert.equal(folderHelpersMod.isFolderClusterAutoIsolated({ ...noiseGroup, role: 'noise' }, {}), true);
  assert.equal(folderHelpersMod.isFolderClusterAutoIsolated(parseableMiscGroup, { q_noise_unrelated: 'exclude_all_noise' }), true);
  assert.equal(folderHelpersMod.isFolderClusterAutoIsolated(parseableMiscGroup, { q_noise_unrelated: 'keep_unrelated_as_archive' }), false);
  assert.equal(folderHelpersMod.isFolderClusterAutoIsolated(projectGroup, { q_noise_unrelated: 'exclude_all_noise' }), false);

  // SSR render verifies calm muted 已自动隔离 chip on junk cluster and 本次跳过 ONLY on active project cluster
  const previewHtml = renderToStaticMarkup(
    createElement(folderCardMod.ConversationalFolderImportCard, {
      stage: 'preview',
      defaultClustersOpen: true,
      answers: { q_noise_unrelated: 'exclude_all_noise' },
      plan: {
        plan_id: 'plan-52',
        root_path: 'D:\\Projects\\MemoWeave\\.local\\iteration-loop\\round-51\\sample-work-folder',
        root_name: 'sample-work-folder',
        large_file_threshold_mb: 100,
        scan_elapsed_ms: 4,
        total_dirs: 3,
        total_files: 4,
        total_bytes: 410,
        parseable_files: 2,
        noise_files: 2,
        noise_bytes: 14,
        large_files: [],
        groups: [projectGroup, noiseGroup],
        merged_group_count: 0,
        questions: [],
        summary: 'ok',
      },
      onToggleGroupInclude: () => {},
      onPickNativeFolder: () => {},
      onClose: () => {},
    }),
  );

  assert.ok(previewHtml.includes('<span class="fi-group-auto-isolated">已自动隔离</span>'));
  assert.equal((previewHtml.match(/本次跳过/g) || []).length, 1, 'Only active project cluster should render 本次跳过');
  assert.ok(previewHtml.includes('data-group-id="g-noise" data-auto-isolated="true"'));
});

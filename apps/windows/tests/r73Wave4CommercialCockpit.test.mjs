import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { build } from 'esbuild';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '..');
const cacheDir = path.join(root, 'node_modules', '.cache');
fs.mkdirSync(cacheDir, { recursive: true });

async function loadTs(relPath) {
  const out = path.join(cacheDir, `mw-r73-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

const dailyPulseHelpers = await loadTs('src/features/timeline/dailyPulseHelpers.ts');
const dailyPulseMod = await loadTs('src/features/timeline/DailyPulseStrip.tsx');
const onboardingMod = await loadTs('src/features/onboarding/OnboardingPanel.tsx');
const welcomeMod = await loadTs('src/features/chat/ChatWelcomeHero.tsx');
const slimBannerMod = await loadTs('src/components/SlimOnboardingBanner.tsx');
const updateBannerMod = await loadTs('src/components/AppUpdatePushBanner.tsx');
const updaterHelpersMod = await loadTs('src/features/settings/updaterHelpers.ts');

function makeEntry(overrides) {
  return {
    id: 'e-1',
    entry_type: 'note',
    source_type: 'manual',
    title: '工作记录',
    body: '',
    occurred_date: '2026-12-25',
    occurred_time: '10:00',
    tags: [],
    project_id: null,
    project_label: null,
    person_ids: [],
    person_labels: [],
    todo_status: null,
    archived: false,
    archived_at: null,
    archive_bucket: null,
    archive_reason: null,
    source_ref: null,
    source_label: null,
    editable: true,
    deletable: true,
    ...overrides,
  };
}

// ---------------------------------------------------------------------------
// R73-T1: Desktop Daily Pulse Cockpit Math, Modality Counts, Todos & Entities
// ---------------------------------------------------------------------------
test('R73-T1: computeDesktopDailyPulse aggregates modalities, open/cleared todos, entity chips, and hides when empty/archived', () => {
  const empty = dailyPulseHelpers.computeDesktopDailyPulse({
    entries: [],
    date: '2026-12-25',
    today: '2026-12-25',
    allDatesMode: false,
    archiveMode: 'active',
  });
  assert.equal(empty.shouldShow, false);
  assert.equal(empty.heading, '今日脉络与待办');

  const archived = dailyPulseHelpers.computeDesktopDailyPulse({
    entries: [makeEntry({ id: 'a1', archived: true })],
    date: '2026-12-25',
    today: '2026-12-25',
    allDatesMode: false,
    archiveMode: 'archived',
  });
  assert.equal(archived.shouldShow, false);

  const sample = [
    makeEntry({
      id: 'v1',
      entry_type: 'voice',
      source_type: 'mobile',
      title: '星桥架构评审语音',
      occurred_time: '09:30',
      project_id: 'proj-1',
      project_label: '星桥平台',
      person_ids: ['p-1', 'p-raw'],
      person_labels: ['林知微', 'entity:raw-leak'],
    }),
    makeEntry({
      id: 's1',
      entry_type: 'work_event',
      source_type: 'screen',
      title: '压测监控面板',
      occurred_time: '10:15',
      project_id: 'proj-1',
      project_label: '星桥平台',
    }),
    makeEntry({
      id: 'd1',
      entry_type: 'import_doc',
      source_type: 'import',
      title: 'Q4 交付基线.docx',
      occurred_time: '11:00',
      person_ids: ['p-2'],
      person_labels: [''],
    }),
    makeEntry({
      id: 't1',
      entry_type: 'todo',
      source_type: 'manual',
      title: '确认同步压测报告',
      todo_status: 'open',
      occurred_time: '14:20',
      project_id: 'proj-1',
      project_label: '星桥平台',
    }),
    makeEntry({
      id: 't2',
      entry_type: 'todo',
      source_type: 'manual',
      title: '发送版本说明',
      todo_status: 'done',
      occurred_time: '08:50',
    }),
  ];

  const pulse = dailyPulseHelpers.computeDesktopDailyPulse({
    entries: sample,
    date: '2026-12-25',
    today: '2026-12-25',
    allDatesMode: false,
    archiveMode: 'active',
    personLabelById: new Map([['p-2', '周远']]),
  });

  assert.equal(pulse.shouldShow, true);
  assert.equal(pulse.totalMoments, 5);
  assert.deepEqual(
    pulse.modalities.map(m => [m.kind, m.count]),
    [['voice', 1], ['screen', 1], ['document', 1], ['note', 2]],
  );
  assert.equal(pulse.openTodoCount, 1);
  assert.equal(pulse.doneTodoCount, 1);
  assert.equal(pulse.allTodosCleared, false);
  assert.equal(pulse.openTodos[0].id, 't1');

  // Entity chips rank by count, resolve fallback person labels, and filter raw entity:* labels
  assert.deepEqual(
    pulse.entityChips.map(c => ({ id: c.id, label: c.label, kind: c.kind, count: c.count })),
    [
      { id: 'proj-1', label: '星桥平台', kind: 'project', count: 3 },
      { id: 'p-1', label: '林知微', kind: 'person', count: 1 },
      { id: 'p-2', label: '周远', kind: 'person', count: 1 },
    ],
  );

  // Todo focus filter keeps strictly open todos
  const focused = dailyPulseHelpers.filterEntriesByTodoFocus(sample, true);
  assert.deepEqual(focused.map(e => e.id), ['t1']);
  assert.equal(dailyPulseHelpers.filterEntriesByTodoFocus(sample, false).length, 5);

  // Client-side pulse modality focus preserves exact 1:1 count parity including mobile voice memos
  assert.deepEqual(
    dailyPulseHelpers.filterEntriesByPulseFocus(sample, { todoFocusOnly: false, modalityFocus: 'voice' }).map(e => e.id),
    ['v1'],
    'Voice modality focus must include Android mobile voice memos (source_type=mobile, entry_type=voice)',
  );
  assert.deepEqual(
    dailyPulseHelpers.filterEntriesByPulseFocus(sample, { todoFocusOnly: false, modalityFocus: 'screen' }).map(e => e.id),
    ['s1'],
  );
  assert.deepEqual(
    dailyPulseHelpers.filterEntriesByPulseFocus(sample, { todoFocusOnly: false, modalityFocus: 'document' }).map(e => e.id),
    ['d1'],
  );
  assert.deepEqual(
    dailyPulseHelpers.filterEntriesByPulseFocus(sample, { todoFocusOnly: false, modalityFocus: 'note' }).map(e => e.id),
    ['t1', 't2'],
  );
  // Mutual priority: todoFocusOnly wins over modalityFocus if both set
  assert.deepEqual(
    dailyPulseHelpers.filterEntriesByPulseFocus(sample, { todoFocusOnly: true, modalityFocus: 'voice' }).map(e => e.id),
    ['t1'],
  );

  // All todos cleared state
  const clearedPulse = dailyPulseHelpers.computeDesktopDailyPulse({
    entries: [sample[4]],
    date: '2026-12-24',
    today: '2026-12-25',
    allDatesMode: false,
    archiveMode: 'active',
  });
  assert.equal(clearedPulse.heading, '2026-12-24 脉络与待办');
  assert.equal(clearedPulse.allTodosCleared, true);
  assert.equal(clearedPulse.openTodoCount, 0);
  assert.equal(clearedPulse.doneTodoCount, 1);
});

// ---------------------------------------------------------------------------
// R73-T2: DailyPulseStrip SSR & TimelineWorkspace Integration
// ---------------------------------------------------------------------------
test('R73-T2: DailyPulseStrip renders expanded, collapsed, and all-todos-cleared states cleanly', () => {
  const pulse = dailyPulseHelpers.computeDesktopDailyPulse({
    entries: [
      makeEntry({
        id: 't1',
        entry_type: 'todo',
        title: '核对压测数据',
        todo_status: 'open',
        project_id: 'proj-1',
        project_label: '星桥平台',
      }),
      makeEntry({ id: 'v1', entry_type: 'voice', source_type: 'audio', title: '站会录音' }),
    ],
    date: '2026-12-25',
    today: '2026-12-25',
    allDatesMode: false,
    archiveMode: 'active',
  });

  const expandedHtml = renderToStaticMarkup(
    createElement(dailyPulseMod.DailyPulseStrip, {
      pulse,
      collapsed: false,
      todoFocusOnly: false,
      modalityFocus: 'voice',
      busy: false,
      onToggleCollapse: () => {},
      onToggleTodoFocus: () => {},
      onSelectModalityFocus: () => {},
      onToggleTodo: () => {},
      onSelectEntry: () => {},
      onOpenGraphNode: () => {},
    }),
  );
  assert.ok(expandedHtml.includes('data-testid="tl-daily-pulse"'));
  assert.ok(expandedHtml.includes('今日脉络与待办'));
  assert.ok(expandedHtml.includes('仅看待办'));
  assert.ok(expandedHtml.includes('核对压测数据'));
  assert.ok(expandedHtml.includes('data-testid="daily-pulse-entity-proj-1"'));
  assert.ok(expandedHtml.includes('data-kind="voice" aria-pressed="true"'));

  const collapsedHtml = renderToStaticMarkup(
    createElement(dailyPulseMod.DailyPulseStrip, {
      pulse,
      collapsed: true,
      todoFocusOnly: true,
      modalityFocus: null,
      busy: false,
      onToggleCollapse: () => {},
      onToggleTodoFocus: () => {},
      onSelectModalityFocus: () => {},
      onToggleTodo: () => {},
      onSelectEntry: () => {},
      onOpenGraphNode: () => {},
    }),
  );
  assert.ok(collapsedHtml.includes('正在仅看待办'));
  assert.ok(!collapsedHtml.includes('tl-daily-pulse-body'));

  const clearedPulse = {
    ...pulse,
    openTodos: [],
    openTodoCount: 0,
    doneTodoCount: 2,
    allTodosCleared: true,
  };
  const clearedHtml = renderToStaticMarkup(
    createElement(dailyPulseMod.DailyPulseStrip, {
      pulse: clearedPulse,
      collapsed: false,
      todoFocusOnly: false,
      modalityFocus: null,
      busy: false,
      onToggleCollapse: () => {},
      onToggleTodoFocus: () => {},
      onSelectModalityFocus: () => {},
      onToggleTodo: () => {},
      onSelectEntry: () => {},
      onOpenGraphNode: () => {},
    }),
  );
  assert.ok(clearedHtml.includes('data-testid="daily-pulse-all-cleared"'));
  assert.ok(clearedHtml.includes('待办已清空 (2)'));

  const tlSrc = fs.readFileSync(path.join(root, 'src/features/timeline/TimelineWorkspace.tsx'), 'utf8');
  assert.ok(tlSrc.includes('<DailyPulseStrip'));
  assert.ok(tlSrc.includes('filterEntriesByPulseFocus'));
  assert.ok(tlSrc.includes('onSelectModalityFocus'));
  assert.ok(tlSrc.includes('tl-todo-cleared-hero'));
  assert.ok(tlSrc.includes('!e.nativeEvent.isComposing && e.keyCode !== 229'));
});

// ---------------------------------------------------------------------------
// R73-T3: Commercial First-Impression — Onboarding, Empty Graph, Chat & Phone
// ---------------------------------------------------------------------------
test('R73-T3: Onboarding welcome, Chat starters, Empty/Loading Graph & Unpaired Phone Sync deliver flagship UX', () => {
  const welcomeHtml = renderToStaticMarkup(
    createElement(onboardingMod.OnboardingPanel, {
      guide: {
        progress: { step: null, steps: ['pending', 'pending', 'pending', 'pending'] },
        open: true,
        busy: false,
        error: '',
        start: async () => {},
        visit: async () => {},
        advance: async () => {},
        skipAll: async () => {},
        navigate: () => {},
      },
      connected: true,
      memoryEnabled: false,
      refreshRevision: 0,
      onChanged: async () => {},
      onModelChanged: () => {},
      onNavigate: () => {},
    }),
  );
  assert.ok(welcomeHtml.includes('data-testid="onboarding-welcome-card"'));
  assert.ok(welcomeHtml.includes('本地隐私优先'));
  assert.ok(welcomeHtml.includes('多源脉络自动沉淀'));
  assert.ok(welcomeHtml.includes('知识图谱与有据问答'));
  assert.ok(welcomeHtml.includes('开始 4 步引导'));

  const startersHtml = renderToStaticMarkup(
    createElement(welcomeMod.ChatStarterGrid, {
      onPickPrompt: () => {},
      onStartFolderImport: () => {},
    }),
  );
  assert.ok(startersHtml.includes('chat-welcome-shortcuts'));
  assert.ok(startersHtml.includes('Ctrl+K'));
  assert.ok(startersHtml.includes('Ctrl+/'));

  const graphSrc = fs.readFileSync(path.join(root, 'src/features/graph/MemoryGraphPane.tsx'), 'utf8');
  assert.ok(graphSrc.includes('data-testid="graph-loading-skeleton"'));
  assert.ok(graphSrc.includes('data-testid="graph-empty-hero"'));
  assert.ok(graphSrc.includes('graph-empty-steps'));

  const phoneSrc = fs.readFileSync(path.join(root, 'src/features/settings/PhoneSyncPane.tsx'), 'utf8');
  assert.ok(phoneSrc.includes('phone-empty-steps'));
  assert.ok(phoneSrc.includes('立即生成配对二维码'));
});

// ---------------------------------------------------------------------------
// R73-T4: Slim Hydration Banner, App Update Push Banner & Updater Cards
// ---------------------------------------------------------------------------
test('R73-T4: SlimOnboardingBanner, AppUpdatePushBanner, and Updater cards offer calm retry/resume & zero jargon', () => {
  assert.equal(updaterHelpersMod.formatRuntimeComponentLabel('local-runtime'), '离线语音与文字识别组件');
  assert.equal(updaterHelpersMod.formatRuntimeComponentLabel('pi-runtime'), '内置助手运行环境');
  assert.equal(updaterHelpersMod.formatRuntimeComponentLabel(''), '离线运行组件');

  const slimHtml = renderToStaticMarkup(
    createElement(slimBannerMod.SlimOnboardingBanner, {
      runtimeStatus: {
        app_version: '0.1.72',
        distribution_mode: 'slim',
        needs_hydration: true,
        updater_configured: true,
        update_channel: 'stable',
        runtimes_dir: 'C:\\Temp\\runtimes',
        components: [
          {
            id: 'local-runtime',
            label: '本地识别与执行组件',
            version: 'v1',
            installed: false,
            verified: false,
            bytes: 850_000_000,
            sha256: 'a'.repeat(64),
            url_template: 'https://example.com/local-runtime.zip',
            detail: '未安装',
          },
        ],
      },
      dismissed: false,
      onDismiss: () => {},
      onOpenRuntimeSettings: () => {},
      onHydrated: () => {},
    }),
  );
  assert.ok(slimHtml.includes('data-testid="slim-onboarding-banner"'));
  assert.ok(slimHtml.includes('一键安装本机离线组件'));
  assert.ok(!slimHtml.includes('OCR'), 'Slim onboarding banner should avoid raw OCR acronym');

  const validSha = 'b'.repeat(64);
  const updateResult = {
    current_version: '0.1.72',
    latest_version: '0.1.73',
    update_available: true,
    signature_verified: true,
    updater_configured: true,
    download_url: 'https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.73/MemoWeave_0.1.73_x64-setup.exe',
    sha256: validSha,
    release_notes: '## 亮点\n- 新增桌面今日脉络与待办看板',
    message: '发现新版本',
  };
  const okBannerHtml = renderToStaticMarkup(
    createElement(updateBannerMod.AppUpdatePushBanner, {
      updater: {
        bannerVisible: true,
        result: updateResult,
        installing: false,
        error: '',
        installNow: async () => {},
        openReleasePage: async () => {},
        dismissUpdateBanner: () => {},
      },
      onOpenSettings: () => {},
    }),
  );
  assert.ok(okBannerHtml.includes('data-tone="accent"'));
  assert.ok(okBannerHtml.includes('一键升级'));

  const errBannerHtml = renderToStaticMarkup(
    createElement(updateBannerMod.AppUpdatePushBanner, {
      updater: {
        bannerVisible: true,
        result: updateResult,
        installing: false,
        error: '连接超时，请稍后重试',
        installNow: async () => {},
        openReleasePage: async () => {},
        dismissUpdateBanner: () => {},
      },
      onOpenSettings: () => {},
    }),
  );
  assert.ok(errBannerHtml.includes('data-tone="warning"'), 'Update install error must use calm warm amber tone');
  assert.ok(errBannerHtml.includes('重试升级'), 'Update banner must expose direct retry affordance on error');
});

// ---------------------------------------------------------------------------
// R73-T5: Calm Chinese Jargon Audit & Reduced-Motion Guards
// ---------------------------------------------------------------------------
test('R73-T5: Polished setup/control views contain zero raw SQLite/OCR/VAD/ASR jargon and honor prefers-reduced-motion', () => {
  const checkedFiles = [
    ['src/components/SlimOnboardingBanner.tsx', ['OCR', 'ONNX', 'SQLite']],
    ['src/features/settings/DbHealthCard.tsx', ['SQLite', 'WAL 日志', 'Checkpoint']],
    ['src/features/settings/ScreenSettingsPane.tsx', ['models/ocr']],
    ['src/features/settings/PerceptionPolicyPane.tsx', ['纯文本 OCR', '文字 OCR']],
    ['src/features/settings/WindowWatchlistCard.tsx', ['· OCR', '识别文字 (OCR)']],
    ['src/features/chat/AppControlCard.tsx', ['VAD 自动收音']],
    ['src/features/chat/appControlExec.ts', ['ASR/VAD', '主动感知 VAD', '窗口 OCR']],
    ['src/features/chat/appControlExecCapture.ts', ['Silero VAD', 'VAD 自动收音', '文字采集（OCR）']],
  ];
  for (const [rel, forbidden] of checkedFiles) {
    const src = fs.readFileSync(path.join(root, rel), 'utf8');
    for (const term of forbidden) {
      assert.ok(!src.includes(term), `${rel} should not contain engineering jargon "${term}"`);
    }
  }

  for (const cssRel of [
    'src/features/timeline/timeline-kb.css',
    'src/features/onboarding/onboarding.css',
    'src/features/graph/graph.css',
    'src/components/slim-onboarding-banner.css',
    'src/features/settings/backup.css',
    'src/styles/precision-aero.css',
  ]) {
    const css = fs.readFileSync(path.join(root, cssRel), 'utf8');
    assert.ok(css.includes('prefers-reduced-motion'), `${cssRel} must include prefers-reduced-motion safety`);
  }

  // Frameless Windows controls clearance when top banners render directly at y=0
  const slimCss = fs.readFileSync(path.join(root, 'src/components/slim-onboarding-banner.css'), 'utf8');
  assert.ok(slimCss.includes('.window-controls-slot + .slim-banner'), 'Slim banner must clear top-right window controls');
  const aeroCss = fs.readFileSync(path.join(root, 'src/styles/precision-aero.css'), 'utf8');
  assert.ok(aeroCss.includes('.window-controls-slot + .app-update-push-banner'), 'Update push banner must clear top-right window controls');
});

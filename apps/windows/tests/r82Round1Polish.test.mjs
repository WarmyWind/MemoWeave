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
const repoRoot = path.resolve(root, '..', '..');
const cacheDir = path.join(root, 'node_modules', '.cache');
fs.mkdirSync(cacheDir, { recursive: true });

async function loadTs(relPath) {
  const out = path.join(cacheDir, `mw-r82-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

const composerAssistMod = await loadTs('src/features/chat/ComposerAssistPopover.tsx');
const execPermsMod = await loadTs('src/features/chat/ExecutionPermissions.tsx');
const appearanceSettingsMod = await loadTs('src/features/appearance/AppearanceSettings.tsx');
const appearanceMod = await loadTs('src/features/appearance/appearance.ts');
const audioSettingsMod = await loadTs('src/features/settings/AudioSettingsPane.tsx');
const timelineMod = await loadTs('src/features/timeline/TimelineWorkspace.tsx');
const onboardingMod = await loadTs('src/features/onboarding/OnboardingPanel.tsx');
const graphSurfaceMod = await loadTs('src/features/graph/GraphSurface.tsx');
const graphLayoutMod = await loadTs('src/features/graph/layout.ts');

// ---------------------------------------------------------------------------
// G1-C1: @ Mention Popover isolates long alias paths to secondary sub-row
// ---------------------------------------------------------------------------
test('G1-C1: ComposerAssistPopover renders primary label in .composer-assist-row-top and alias in truncated .composer-assist-alias-sub', () => {
  const { ComposerAssistPopover } = composerAssistMod;
  const html = renderToStaticMarkup(
    createElement(ComposerAssistPopover, {
      trigger: { kind: 'mention', query: '', start: 0, end: 1 },
      memoryReady: true,
      activeIndex: 0,
      onActiveIndexChange: () => {},
      onPickSlash: () => {},
      onPickMention: () => {},
      onDismiss: () => {},
    }),
  );
  // Empty initial cache renders status/empty without crashing; verify JSX & CSS separation
  assert.ok(html.includes('data-testid="composer-assist-popover"'), html);

  const src = fs.readFileSync(path.resolve(root, 'src/features/chat/ComposerAssistPopover.tsx'), 'utf8');
  assert.ok(
    src.includes('<span className="composer-assist-row-top">\n                    <strong>{ent.label}</strong>\n                  </span>'),
    'Primary entity label must sit alone inside .composer-assist-row-top without inline alias crowding',
  );
  assert.ok(
    src.includes('className="composer-assist-alias-sub" title={ent.aliases[0]}'),
    'Alias must render in dedicated .composer-assist-alias-sub with full title tooltip',
  );
  assert.ok(src.includes('又称 {ent.aliases[0]}'), 'Alias prefix 又称 must stay in .composer-assist-alias-sub');

  const chatCss = fs.readFileSync(path.resolve(root, 'src/features/chat/chat-flagship.css'), 'utf8');
  assert.match(
    chatCss,
    /\.composer-assist-alias-sub\s*\{[^}]*display:\s*block;[^}]*overflow:\s*hidden;[^}]*text-overflow:\s*ellipsis;[^}]*white-space:\s*nowrap;/s,
    'chat-flagship.css must enforce single-line ellipsis truncation on .composer-assist-alias-sub',
  );
});

// ---------------------------------------------------------------------------
// G1-C2: Ctrl+/ Shortcuts Modal sizing prevents bottom card clipping
// ---------------------------------------------------------------------------
test('G1-C2: keyboard-shortcuts.css gives .shortcuts-modal comfortable max-height and bottom grid padding', () => {
  const css = fs.readFileSync(path.resolve(root, 'src/components/keyboard-shortcuts.css'), 'utf8');
  assert.match(
    css,
    /\.shortcuts-modal\s*\{[^}]*max-height:\s*min\(680px,\s*calc\(100vh\s*-\s*40px\)\);/s,
    '.shortcuts-modal max-height must allow comfortable 4-card rendering at 1360x920 and clean scrolling at 1024x720',
  );
  assert.match(
    css,
    /\.shortcuts-modal-grid\s*\{[^}]*overflow-y:\s*auto;[^}]*padding:\s*14px\s+18px\s+18px;/s,
    '.shortcuts-modal-grid must include bottom padding and scrollable overflow',
  );
});

// ---------------------------------------------------------------------------
// G1-C3: ExecutionPermissions aria-disabled guidance + 深色 naming + zero models leak
// ---------------------------------------------------------------------------
test('G1-C3: ExecutionPermissions uses aria-disabled + calm toast guidance; AppearanceSettings uses 深色; AudioSettingsPane avoids models 目录 leak', () => {
  const { ExecutionPermissions } = execPermsMod;
  const html = renderToStaticMarkup(
    createElement(ExecutionPermissions, {
      mode: 'request_approval',
      disabled: true,
      onChange: () => {},
    }),
  );
  assert.ok(html.includes('aria-disabled="true"'), html);
  assert.ok(!html.includes(' disabled=""') && !html.includes(' disabled '), `Trigger must use aria-disabled instead of native disabled: ${html}`);
  assert.ok(html.includes('逐次确认'), html);

  const execSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/ExecutionPermissions.tsx'), 'utf8');
  assert.ok(execSrc.includes('toast.info('), 'ExecutionPermissions must surface calm toast.info when clicked while disabled/unsupported');
  assert.ok(execSrc.includes('if (isDisabled)'), 'ExecutionPermissions onOpenChange must guard disabled/unsupported state');

  const chatCss = fs.readFileSync(path.resolve(root, 'src/features/chat/chat-flagship.css'), 'utf8');
  assert.ok(chatCss.includes('.permission-trigger[aria-disabled="true"]'), 'chat-flagship.css must style aria-disabled permission trigger');

  // AppearanceSettings uses 深色 (not 暗色)
  const { AppearanceSettings } = appearanceSettingsMod;
  const appearanceHtml = renderToStaticMarkup(
    createElement(AppearanceSettings, {
      value: appearanceMod.defaultAppearance,
      onPreview: () => {},
    }),
  );
  assert.ok(appearanceHtml.includes('深色'), appearanceHtml);
  assert.ok(!appearanceHtml.includes('暗色'), `AppearanceSettings must not render 暗色: ${appearanceHtml}`);

  // AudioSettingsPane does not leak 'models 目录'
  const { AudioSettingsPane } = audioSettingsMod;
  const audioHtml = renderToStaticMarkup(
    createElement(AudioSettingsPane, {
      connected: true,
      memoryReady: true,
      initialAudioStatus: {
        model_state: 'missing',
        proactive_enabled: false,
        proactive_phase: 'off',
        preferred_microphone: null,
        processing_stage: 'idle',
        inputs: [],
        recent_activities: [],
      },
      onChanged: async () => {},
    }),
  );
  assert.ok(!audioHtml.includes('models 目录'), `AudioSettingsPane must not leak models 目录: ${audioHtml}`);
  assert.ok(audioHtml.includes('重新校验本机语音识别组件完整性'), audioHtml);
});

// ---------------------------------------------------------------------------
// G1-T1: Timeline 1024x720 responsive source chips + compact quick-capture hint
// ---------------------------------------------------------------------------
test('G1-T1: TimelineWorkspace renders all 7 source chips and timeline-kb.css wraps without mask clipping at <= 1180px', () => {
  const { TimelineWorkspace } = timelineMod;
  const html = renderToStaticMarkup(
    createElement(TimelineWorkspace, {
      date: '2026-12-27',
      today: '2026-12-27',
      memoryReady: true,
      coreReady: true,
      statusDetail: '',
      nativeItems: [
        {
          id: 'ev-1',
          occurred_at: { utc: '2026-12-27T09:30:00+08:00' },
          title: '工作进展记录',
          detail: '推进产品体验优化',
          source_label: '手记',
          keyframe_path: null,
          visual_summary: null,
          visual_status: null,
          visual_model: null,
        },
      ],
      nativePending: false,
      nativeNext: null,
      nativeCoverage: '',
      targetEventId: null,
      restrictionRevision: 0,
      refreshRevision: 0,
      onLoadMoreNative: () => {},
      onCommitDate: () => {},
      onOpenSettings: () => {},
      onOpenSearch: () => {},
      onOpenGraph: () => {},
      onOpenGraphNode: () => {},
      onOpenPerson: () => {},
      onQuoteInChat: () => {},
      onReviewSaved: () => {},
    }),
  );
  for (const chip of ['全部', '手记', '导入资料', '语音', '屏幕', '手机同步', '智能摘要']) {
    assert.ok(html.includes(`>${chip}</button>`), `Missing timeline source chip ${chip}`);
  }
  assert.ok(html.includes('class="tl-quick-capture-hint"'), html);
  assert.ok(html.includes('N 速记 · ↑↓'), html);

  const tlCss = fs.readFileSync(path.resolve(root, 'src/features/timeline/timeline-kb.css'), 'utf8');
  const idxMedia1180 = tlCss.indexOf('@media (max-width: 1180px)');
  assert.ok(idxMedia1180 !== -1, 'timeline-kb.css must define @media (max-width: 1180px)');
  const media1180Block = tlCss.slice(idxMedia1180, tlCss.indexOf('@media (max-width: 1080px)'));
  assert.match(media1180Block, /\.tl-subbar-row\s*\{[^}]*flex-wrap:\s*wrap;/s);
  assert.match(media1180Block, /\.tl-source-chips\s*\{[^}]*flex-wrap:\s*wrap;[^}]*mask-image:\s*none;/s);
  assert.match(media1180Block, /\.tl-quick-capture-hint\s*\{[^}]*display:\s*inline-flex;/s);
});

// ---------------------------------------------------------------------------
// G1-T2: Onboarding completion lands on Chat + Timeline empty hero CTA
// ---------------------------------------------------------------------------
test('G1-T2: OnboardingPanel triggers onCompleted only on dismissal and TimelineWorkspace empty hero exposes 前往对话工作台', () => {
  const { OnboardingPanel } = onboardingMod;
  const step0Html = renderToStaticMarkup(
    createElement(OnboardingPanel, {
      guide: {
        open: true,
        busy: false,
        error: '',
        progress: { step: 0, steps: ['pending', 'pending', 'pending', 'pending'] },
        start: async () => {},
        visit: async () => {},
        advance: async () => {},
        skipAll: async () => {},
      },
      connected: true,
      memoryEnabled: true,
      refreshRevision: 0,
      onChanged: async () => {},
      onModelChanged: () => {},
      onNavigate: () => {},
      onCompleted: () => {},
    }),
  );
  assert.ok(step0Html.includes('下一步'), step0Html);
  assert.ok(step0Html.includes('结束引导'), step0Html);

  const onboardingSrc = fs.readFileSync(path.resolve(root, 'src/features/onboarding/OnboardingPanel.tsx'), 'utf8');
  assert.ok(onboardingSrc.includes('await guide.skipAll();onCompleted?.()'), 'Welcome skip and footer 结束引导 must invoke onCompleted');
  assert.ok(onboardingSrc.includes("await guide.advance('read');if(step===3)onCompleted?.()"), 'Only step 3 开始使用 (not steps 0-2 下一步) may invoke onCompleted');

  const mainSrc = fs.readFileSync(path.resolve(root, 'src/main.tsx'), 'utf8');
  assert.ok(mainSrc.includes("onCompleted={()=>{userNavigated.current=true;setSettings(false);setPage('chat')}}"), 'main.tsx must wire OnboardingPanel onCompleted to land on Chat');
  assert.ok(mainSrc.includes('onOpenChat={openConversation}'), 'main.tsx must wire TimelineWorkspace onOpenChat');

  const emptyHtml = renderToStaticMarkup(
    createElement(timelineMod.TimelineWorkspace, {
      date: '2026-12-27',
      today: '2026-12-27',
      memoryReady: true,
      coreReady: true,
      statusDetail: '',
      nativeItems: [],
      nativePending: false,
      nativeNext: null,
      nativeCoverage: '',
      targetEventId: null,
      restrictionRevision: 0,
      refreshRevision: 0,
      onLoadMoreNative: () => {},
      onCommitDate: () => {},
      onOpenSettings: () => {},
      onOpenSearch: () => {},
      onOpenGraph: () => {},
      onOpenGraphNode: () => {},
      onOpenPerson: () => {},
      onQuoteInChat: () => {},
      onReviewSaved: () => {},
      onOpenChat: () => {},
    }),
  );
  assert.ok(emptyHtml.includes('data-testid="tl-empty-open-chat-btn"'), emptyHtml);
  assert.ok(emptyHtml.includes('前往对话工作台'), emptyHtml);
});

// ---------------------------------------------------------------------------
// G1-G1: Graph document cards avoid 3rd-line timestamp vertical clipping
// ---------------------------------------------------------------------------
test('G1-G1: GraphSurface enforces scale-independent twoLineMetaFloor and layout.ts sets document/source box to 174x84', () => {
  const { nodeBoxSize, layoutGraph } = graphLayoutMod;
  const docNode = {
    id: 'doc-1',
    label: '2026年度Q4重点项目复盘与跨部门协同纪要.md',
    kind: 'document',
    time_label: '2026-12-18',
    availability: '可读取',
  };
  assert.deepEqual(nodeBoxSize(docNode, 'ego', false), { width: 174, height: 84 });
  assert.deepEqual(nodeBoxSize({ id: 'src-1', label: '参考资料', kind: 'source' }, 'ego', false), { width: 174, height: 84 });
  assert.deepEqual(nodeBoxSize(docNode, 'overview', false), { width: 224, height: 100 });

  const layout = layoutGraph([docNode], [], 'doc-1', 'ego', 1.5);
  const noopRef = { current: null };
  const surfaceHtml = renderToStaticMarkup(
    createElement(graphSurfaceMod.GraphSurface, {
      nodes: [docNode],
      edges: [],
      layout,
      layoutMode: 'ego',
      center: undefined,
      selected: null,
      list: false,
      colors: {
        'graph-active-thread': '#2563EB',
        'graph-thread': '#94A3B8',
        warning: '#D97706',
      },
      fontSizePx: 14,
      camera: noopRef,
      zoom: 1,
      onZoom: () => {},
      onSelect: () => {},
      onCanvasError: () => {},
    }),
  );
  const heightMatch = surfaceHtml.match(/style="[^"]*height:(\d+)px[^"]*"[^>]*data-node-id="doc-1"/i);
  assert.ok(heightMatch, `Expected inline height on rendered graph card: ${surfaceHtml}`);
  assert.ok(Number(heightMatch[1]) >= 96, `Expected 2-line document card height >= 96px (84 + twoLineHBonus 18), got ${heightMatch[1]}px`);
  assert.ok(surfaceHtml.includes('<time title="2026-12-18">2026-12-18</time>'), surfaceHtml);

  const surfaceSrc = fs.readFileSync(path.resolve(root, 'src/features/graph/GraphSurface.tsx'), 'utf8');
  assert.ok(surfaceSrc.includes('twoLineHBonus = !compactLod && node.kind !== \'person\' && !group && displayName.length >= 9'), surfaceSrc);
  assert.ok(surfaceSrc.includes('Math.round(82 * fontBoxScale)'), surfaceSrc);
  assert.ok(!surfaceSrc.includes('cam.scale >= 0.85'), 'twoLineMetaFloor must NOT be gated on cam.scale >= 0.85');

  const graphCss = fs.readFileSync(path.resolve(root, 'src/features/graph/graph-flagship.css'), 'utf8');
  assert.match(graphCss, /\.graph-nodes-layer > \.graph-node \.graph-card-meta\s*\{[^}]*flex-shrink:\s*0;/s);
  assert.match(graphCss, /\.graph-nodes-layer > \.graph-node strong\s*\{[^}]*line-height:\s*1\.28;[^}]*-webkit-line-clamp:\s*2;/s);
});

// ---------------------------------------------------------------------------
// G1-G2: Graph .graph-heading preserves single-line header at <= 1120px without clipping
// ---------------------------------------------------------------------------
test('G1-G2: graph-flagship.css keeps single-line .graph-heading at <= 1120px with compact .nav-return-pill and unclipped tabs/search', () => {
  const graphCss = fs.readFileSync(path.resolve(root, 'src/features/graph/graph-flagship.css'), 'utf8');
  const idxMedia1120 = graphCss.indexOf('@media (max-width: 1120px)');
  assert.ok(idxMedia1120 !== -1, 'graph-flagship.css must define @media (max-width: 1120px)');
  const block = graphCss.slice(idxMedia1120, idxMedia1120 + 1400);

  assert.match(block, /\.graph-heading\s*\{[^}]*flex-wrap:\s*nowrap;[^}]*height:\s*48px;[^}]*padding:\s*0\s+122px\s+0\s+10px;/s);
  assert.match(block, /\.graph-heading-left\s*\{[^}]*flex-shrink:\s*0;/s);
  assert.match(block, /\.graph-heading \.nav-return-pill\s*\{[^}]*max-width:\s*78px;[^}]*overflow:\s*hidden;/s);
  assert.match(block, /\.graph-seg-pill button\s*\{[^}]*flex-shrink:\s*0;[^}]*white-space:\s*nowrap;/s);
  assert.match(block, /\.graph-search\s*\{[^}]*width:\s*112px;[^}]*min-width:\s*92px;/s);
});

// ---------------------------------------------------------------------------
// G1-G3: Rust KB Markdown export localizes scope while keeping JSON enum
// ---------------------------------------------------------------------------
test('G1-G3: kb_archive.rs localizes Markdown scope_label and preserves JSON scope enum', () => {
  const kbArchiveSrc = fs.readFileSync(path.resolve(repoRoot, 'crates/app-runtime/src/kb_archive.rs'), 'utf8');
  assert.ok(kbArchiveSrc.includes('"all" => "全部知识库（图谱 + 时间线）"'));
  assert.ok(kbArchiveSrc.includes('"graph" => "仅知识图谱（节点与关系）"'));
  assert.ok(kbArchiveSrc.includes('"timeline" => "仅时间线记录"'));
  assert.ok(kbArchiveSrc.includes('"project" => "按单个项目导出"'));
  assert.ok(kbArchiveSrc.includes('"scope": scope,'));
  assert.ok(kbArchiveSrc.includes('fn kb_export_markdown_localizes_scope_and_preserves_json_enum()'));
});

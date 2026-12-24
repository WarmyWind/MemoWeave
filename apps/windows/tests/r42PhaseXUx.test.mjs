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
  const out = path.join(cacheDir, `mw-r42-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

const folderHelpers = await loadTs('src/features/import/folderImportHelpers.ts');
const folderCardMod = await loadTs('src/features/import/ConversationalFolderImportCard.tsx');
const onboardingMod = await loadTs('src/features/onboarding/OnboardingPanel.tsx');
const llmMod = await loadTs('src/features/settings/LlmSettingsPane.tsx');
const piContractsMod = await loadTs('src/features/settings/piContracts.ts');
const phoneSyncMod = await loadTs('src/features/settings/PhoneSyncPane.tsx');
const audioSettingsMod = await loadTs('src/features/settings/AudioSettingsPane.tsx');
const audioAttrMod = await loadTs('src/features/chat/AudioAttributionCard.tsx');
const smoothRevealMod = await loadTs('src/features/chat/smoothStreamReveal.ts');
const builtinAnswerMod = await loadTs('src/features/chat/BuiltinAnswer.tsx');

function sampleFolderPlan() {
  return {
    plan_id: 'plan-ops-001',
    root_path: 'C:\\Work\\OperationsDept',
    root_name: '示例运营目录',
    large_file_threshold_mb: 100,
    scan_elapsed_ms: 557,
    total_dirs: 572,
    total_files: 5043,
    total_bytes: 9_878_424_780,
    parseable_files: 2133,
    noise_files: 2889,
    noise_bytes: 3_120_000_000,
    large_files: [
      {
        rel_path: '业务运营数据经营分析\\analysis.duckdb',
        file_name: 'analysis.duckdb',
        size_bytes: 1_610_612_736,
        ext: 'duckdb',
        parent_group: '业务运营数据经营分析',
        is_data_dump: true,
      },
      {
        rel_path: '会议\\录音机-20261203-0855.m4a',
        file_name: '录音机-20261203-0855.m4a',
        size_bytes: 105_277_030,
        ext: 'm4a',
        parent_group: '会议',
        is_data_dump: false,
      },
    ],
    groups: [
      {
        id: 'grp-1',
        canonical_name: '业务运营数据经营分析',
        category: 'project',
        importance: 'high',
        file_count: 186,
        parseable_count: 142,
        total_bytes: 420_000_000,
        large_file_count: 1,
        merged_from: ['业务运营数据经营分析', '会议\\业务运营数据经营分析'],
        sub_topics: ['月度经营分析', '专项复盘'],
        sample_files: ['2026Q4经营分析.pptx'],
        rationale: '跨目录同名项目与会议纪要已自动归并',
        default_include: true,
      },
      {
        id: 'grp-2',
        canonical_name: '公务通知',
        category: 'knowledge',
        importance: 'medium',
        file_count: 64,
        parseable_count: 64,
        total_bytes: 18_500_000,
        large_file_count: 0,
        merged_from: ['公务通知'],
        sub_topics: [],
        sample_files: ['2026年度考勤办法.pdf'],
        rationale: '规章制度与长期参考知识资料',
        default_include: true,
      },
      {
        id: 'grp-3',
        canonical_name: '团建活动方案',
        category: 'unrelated',
        importance: 'low',
        file_count: 12,
        parseable_count: 8,
        total_bytes: 4_200_000,
        large_file_count: 0,
        merged_from: ['团建活动方案'],
        sub_topics: [],
        sample_files: ['春游行程.docx'],
        rationale: '与核心推进项目关联较弱',
        default_include: false,
      },
      {
        id: 'grp-4',
        canonical_name: '根目录散落文档',
        category: 'ambiguous',
        importance: 'medium',
        file_count: 15,
        parseable_count: 15,
        total_bytes: 9_600_000,
        large_file_count: 0,
        merged_from: ['根目录散落文档'],
        sub_topics: [],
        sample_files: ['临时汇报草稿.docx'],
        rationale: '位于根目录，需确认归属类别',
        default_include: true,
      },
    ],
    merged_group_count: 8,
    questions: [
      {
        id: 'q_large_files',
        kind: 'large_files',
        title: '发现 2 个超 100MB 大文件，如何处理？',
        detail: '大文件深度解析耗时且容易占满存储，建议默认仅建元信息索引。',
        examples: ['analysis.duckdb (1536 MB)', '录音机-20261203-0855.m4a (100.4 MB)'],
        options: [
          {
            id: 'index_only_large',
            label: '仅建路径与元信息索引（跳过全文解析）',
            description: '图谱可搜到文件名与所属项目，秒级完成。',
            recommended: true,
          },
          {
            id: 'skip_large',
            label: '完全忽略所有超大文件',
            description: '不在知识图谱中记录超大文件。',
            recommended: false,
          },
        ],
      },
      {
        id: 'q_merge_duplicates',
        kind: 'merge_duplicates',
        title: '检测到 8 组跨目录同名/关联主题，是否自动归并？',
        detail: '将分散在会议目录与项目目录中的同一专项合并为一个项目节点。',
        examples: ['业务运营数据经营分析 ← 会议\\业务运营数据经营分析'],
        options: [
          {
            id: 'merge_all',
            label: '自动归并为同一项目并保留子来源标签',
            description: '避免图谱重复节点，层级结构更清晰。',
            recommended: true,
          },
          {
            id: 'keep_separate',
            label: '按原目录分别建独立节点',
            description: '保留磁盘物理目录的一一对应结构。',
            recommended: false,
          },
        ],
      },
    ],
    summary: '共扫描 572 个目录、5,043 份文件，识别出可解析业务文档 2,133 份，并隔离 2,889 份缓存与环境杂项。',
  };
}

test('R42-2a: ConversationalFolderImportCard renders 3 stages (scanning, triage+multi-option questions, completion+live batch)', () => {
  const scanningHtml = renderToStaticMarkup(
    createElement(folderCardMod.ConversationalFolderImportCard, {
      stage: 'scanning',
      scanningPath: 'C:\\Work\\OperationsDept',
    }),
  );
  assert.ok(scanningHtml.includes('正在扫描目录结构…'), scanningHtml);
  assert.ok(scanningHtml.includes('OperationsDept'), scanningHtml);

  const plan = sampleFolderPlan();
  const initialAnswers = folderHelpers.buildInitialFolderAnswers(plan);
  assert.equal(initialAnswers.q_large_files, 'index_only_large');
  assert.equal(initialAnswers.q_merge_duplicates, 'merge_all');

  const previewHtml = renderToStaticMarkup(
    createElement(folderCardMod.ConversationalFolderImportCard, {
      stage: 'preview',
      plan,
      answers: initialAnswers,
      defaultClustersOpen: true,
      onSelectAnswer: () => {},
      onConfirmExecute: () => {},
    }),
  );

  // Stage 1: Metrics & collapsible cluster preview
  assert.ok(previewHtml.includes('目录体检完成（耗时 557 ms）'), previewHtml);
  assert.ok(previewHtml.includes('目录数'), previewHtml);
  assert.ok(previewHtml.includes('572'), previewHtml);
  assert.ok(previewHtml.includes('文件数'), previewHtml);
  assert.ok(previewHtml.includes('5,043'), previewHtml);
  assert.ok(previewHtml.includes('推进项目'), previewHtml);
  assert.ok(previewHtml.includes('知识资料'), previewHtml);
  assert.ok(previewHtml.includes('跨目录归并'), previewHtml);
  assert.ok(previewHtml.includes('超 100MB 大文件'), previewHtml);
  assert.ok(previewHtml.includes('已隔离缓存/杂项'), previewHtml);
  assert.ok(previewHtml.includes('重要度：高'), previewHtml);
  assert.ok(previewHtml.includes('重要度：中'), previewHtml);
  assert.ok(previewHtml.includes('重要度：低'), previewHtml);
  assert.ok(previewHtml.includes('会议\\业务运营数据经营分析'), previewHtml);

  // Stage 2: Every question renders >= 2 clickable preset options with 推荐 pre-selected
  for (const q of plan.questions) {
    assert.ok(q.options.length >= 2);
    assert.ok(previewHtml.includes(`data-question-id="${q.id}"`), previewHtml);
    for (const opt of q.options) {
      assert.ok(previewHtml.includes(`data-option-id="${opt.id}"`), previewHtml);
      assert.ok(previewHtml.includes(opt.label), previewHtml);
    }
  }
  assert.ok(previewHtml.includes('推荐'), previewHtml);
  assert.ok(previewHtml.includes('确认方案并开始分层整理'), previewHtml);

  // Stage 3: Completion + live batch progress + 1-click graph CTA
  const completedHtml = renderToStaticMarkup(
    createElement(folderCardMod.ConversationalFolderImportCard, {
      stage: 'completed',
      plan,
      result: {
        plan_id: plan.plan_id,
        root_node_id: 'kb-folder-root-1',
        batch_id: 'batch-99',
        projects_created: 14,
        knowledge_created: 5,
        documents_linked: 320,
        edges_created: 348,
        indexed_large_files: 10,
        skipped_files: 2889,
        queued_for_parse: 120,
        queue_capped: false,
        hierarchy_preview: [
          {
            id: 'kb-proj-1',
            title: '业务运营数据经营分析',
            kind: 'project',
            importance: 'high',
            file_count: 186,
            merged_from: ['业务运营数据经营分析', '会议\\业务运营数据经营分析'],
            children: ['月度经营分析', '专项复盘'],
          },
        ],
        summary: '层级知识图谱已建立。',
      },
      liveBatch: {
        id: 'batch-99',
        revision: 2,
        purpose: 'background',
        expected: 10,
        created_ms: 1766200000000,
        cancelled: false,
        items: [
          { id: '1', source: { device_id: 'd', stream_id: 's', sequence: 1 }, metadata: null, state: 'parsed', attempt: 1, result: null },
          { id: '2', source: { device_id: 'd', stream_id: 's', sequence: 2 }, metadata: null, state: 'partial', attempt: 1, result: null },
          { id: '3', source: { device_id: 'd', stream_id: 's', sequence: 3 }, metadata: null, state: 'queued', attempt: 1, result: null },
        ],
      },
      onOpenGraphHierarchy: () => {},
    }),
  );

  assert.ok(
    completedHtml.includes('新建项目节点 14 个 · 知识资料 5 类 · 关联文档 320 份 · 层级关系 348 条 · 索引大文件 10 个 · 过滤杂项 2889 个'),
    completedHtml,
  );
  assert.ok(completedHtml.includes('后台文档深度解析进行中'), completedHtml);
  assert.ok(completedHtml.includes('前往图谱查看项目分层'), completedHtml);
});

test('R42-2b: Onboarding Step 0 supports External Harness & Builtin tabs, and Qianfan standalone banner is completely removed', () => {
  const mockGuide = {
    progress: {
      revision: 1,
      step: 0,
      steps: ['pending', 'pending', 'pending', 'pending'],
      dismissed: false,
    },
    open: true,
    busy: false,
    error: '',
    start: async () => {},
    visit: async () => {},
    advance: async () => {},
    skipAll: async () => {},
    navigate: () => {},
  };

  const externalHtml = renderToStaticMarkup(
    createElement(onboardingMod.OnboardingPanel, {
      guide: mockGuide,
      connected: true,
      memoryEnabled: true,
      refreshRevision: 1,
      onChanged: async () => {},
      onModelChanged: () => {},
      onNavigate: () => {},
      initialModelTab: 'external',
    }),
  );

  assert.ok(externalHtml.includes('外部代理（推荐 · 复用本机订阅）'), externalHtml);
  assert.ok(externalHtml.includes('内置模型 / API Key'), externalHtml);
  assert.ok(externalHtml.includes('暂不配模型，先体验本地工作记忆'), externalHtml);
  assert.ok(externalHtml.includes('Codex'), externalHtml);
  assert.ok(externalHtml.includes('Antigravity CLI'), externalHtml);
  assert.ok(externalHtml.includes('Pi CLI'), externalHtml);
  assert.ok(externalHtml.includes('Hermes Agent'), externalHtml);
  assert.ok(externalHtml.includes('代理与工作记忆权限'), externalHtml);

  const builtinHtml = renderToStaticMarkup(
    createElement(onboardingMod.OnboardingPanel, {
      guide: mockGuide,
      connected: true,
      memoryEnabled: true,
      refreshRevision: 1,
      onChanged: async () => {},
      onModelChanged: () => {},
      onNavigate: () => {},
      initialModelTab: 'builtin',
    }),
  );
  assert.ok(builtinHtml.includes('内置对话助手的模型连接'), builtinHtml);
  assert.ok(!builtinHtml.includes('千帆 Token Plan'), builtinHtml);
  assert.ok(!builtinHtml.includes('llm-qianfan-bar'), builtinHtml);

  const llmHtml = renderToStaticMarkup(
    createElement(llmMod.LlmSettingsPane, { connected: true, onChanged: () => {} }),
  );
  assert.ok(!llmHtml.includes('千帆 Token Plan'), llmHtml);
  assert.ok(!llmHtml.includes('llm-qianfan-bar'), llmHtml);

  const llmSrc = fs.readFileSync(path.resolve(root, 'src/features/settings/LlmSettingsPane.tsx'), 'utf8');
  assert.ok(!llmSrc.includes('QianfanPresetBar'), 'LlmSettingsPane.tsx must not import or render QianfanPresetBar');
  assert.equal(
    fs.existsSync(path.resolve(root, 'src/features/settings/QianfanPresetBar.tsx')),
    false,
    'QianfanPresetBar.tsx should be removed',
  );

  // Neutral standard provider entry remains available inside PiProviderPicker provider list
  const merged = piContractsMod.mergeNeutralProviders([
    { id: 'openai', name: 'OpenAI', official: true, authMethods: ['api-key'], models: [] },
    { id: 'deepseek', name: 'DeepSeek', official: true, authMethods: ['api-key'], models: [] },
  ]);
  const groups = piContractsMod.groupProviders(merged, '');
  const cnGroup = groups.find(g => g.key === 'cn');
  assert.ok(cnGroup, 'cn provider group should exist');
  assert.ok(cnGroup.items.some(p => p.id === 'qianfan' && p.name === '百度千帆'), '百度千帆 should appear neutrally under 国产模型');
});

test('R42-2c: PhoneSyncPane shows 6-digit short code + QR + persistent sync badge without 60-minute friction', () => {
  assert.equal(phoneSyncMod.formatShortSyncCode('482916'), '482 916');
  assert.equal(phoneSyncMod.formatShortSyncCode('482-916'), '482 916');

  const pairHtml = renderToStaticMarkup(
    createElement(phoneSyncMod.PhonePairCodeCard, {
      pairing: {
        code: JSON.stringify({ v: 1, host: '192.168.1.20:37277', short_code: '482916', token: 'tok_abc' }),
        short_code: '482916',
        expires_in_seconds: 300,
      },
      remainingSeconds: 295,
      onCopyShortCode: () => {},
      onCopyRawCode: () => {},
      onOpenZoom: () => {},
    }),
  );

  assert.ok(pairHtml.includes('class="qr-code-svg"'), pairHtml);
  assert.ok(pairHtml.includes('手机版织记扫码一键连接'), pairHtml);
  assert.ok(pairHtml.includes('482 916'), pairHtml);
  assert.ok(pairHtml.includes('复制 6 位同步码'), pairHtml);
  assert.ok(pairHtml.includes('需在电脑端确认安全校验码'), pairHtml);
  assert.ok(
    pairHtml.includes('手机版织记扫码可一步自动完成配对并持久同步；输入 6 位同步码后需在电脑端确认配对请求并核对安全校验码。'),
    pairHtml,
  );
  assert.ok(!pairHtml.includes('无需二次确认'), pairHtml);
  assert.ok(pairHtml.includes('高级：查看完整配对凭证'), pairHtml);

  const persistentDeviceHtml = renderToStaticMarkup(
    createElement(phoneSyncMod.PhonePairedDeviceCard, {
      device: {
        device: 'phone-alpha-001',
        generation: 2,
        public_key_sha256: 'a1b2c3d4e5f60718293a4b5c6d7e8f90',
        capture_until: { utc: '2036-12-21T00:00:00Z' },
        persistent_sync: true,
        stored_sources: 18,
        processed_sources: 18,
        confirmed_purge_batches: 2,
        latest_control: {
          version: 4,
          observed: 'stopped',
          received_at: { utc: '2026-12-21T03:00:00Z' },
          matches_current: true,
          last_sequence: 18,
        },
      },
      canGrantCapture: true,
      policyRevision: 5,
      busy: false,
      onGrantPersistent: () => {},
      onPauseCapture: () => {},
      onRevokePairing: () => {},
    }),
  );

  assert.ok(persistentDeviceHtml.includes('持久同步已启用'), persistentDeviceHtml);
  assert.ok(persistentDeviceHtml.includes('离线照常感知收音，恢复局域网自动同步，无需每 60 分钟反复授权'), persistentDeviceHtml);
  assert.ok(persistentDeviceHtml.includes('暂停采集'), persistentDeviceHtml);
  assert.ok(persistentDeviceHtml.includes('取消配对'), persistentDeviceHtml);
  assert.ok(!persistentDeviceHtml.includes('授权采集 60 分钟'), persistentDeviceHtml);
  assert.ok(!persistentDeviceHtml.includes('升级为持久同步'), persistentDeviceHtml);

  const legacyDeviceHtml = renderToStaticMarkup(
    createElement(phoneSyncMod.PhonePairedDeviceCard, {
      device: {
        device: 'phone-legacy-002',
        generation: 1,
        public_key_sha256: '11223344556677889900aabbccddeeff',
        capture_until: { utc: '2026-12-21T05:00:00Z' },
        persistent_sync: false,
        stored_sources: 3,
        processed_sources: 3,
        confirmed_purge_batches: 0,
        latest_control: null,
      },
      canGrantCapture: true,
      policyRevision: 5,
      busy: false,
      onGrantPersistent: () => {},
      onPauseCapture: () => {},
      onRevokePairing: () => {},
    }),
  );

  assert.ok(legacyDeviceHtml.includes('升级为持久同步'), legacyDeviceHtml);
  assert.ok(legacyDeviceHtml.includes('暂停采集'), legacyDeviceHtml);
  assert.ok(legacyDeviceHtml.includes('取消配对'), legacyDeviceHtml);
});

test('R42-2d: AudioSettingsPane cleanup button + AudioAttribution banner & >=2 clickable preset options', () => {
  const audioHtml = renderToStaticMarkup(
    createElement(audioSettingsMod.AudioSettingsPane, {
      connected: true,
      memoryReady: true,
      onChanged: async () => {},
    }),
  );
  assert.ok(audioHtml.includes('短噪音过滤与清理'), audioHtml);
  assert.ok(audioHtml.includes('清理短噪音'), audioHtml);

  const bannerHtml = renderToStaticMarkup(
    createElement(audioAttrMod.AudioAttributionBannerView, {
      pendingCount: 3,
      onOpenChat: () => {},
      onLater: () => {},
    }),
  );
  assert.ok(bannerHtml.includes('发现 3 条待确认项目归属的语音记录'), bannerHtml);
  assert.ok(bannerHtml.includes('进入对话确认归属'), bannerHtml);
  assert.ok(bannerHtml.includes('稍后'), bannerHtml);

  const item = {
    id: 'aud-attr-1',
    source_id: 'src-1',
    timeline_entry_id: 'tl-1',
    transcript_excerpt: '下周三把调账专项的复核表和运营数据对齐一下。',
    recorded_at: '2026-12-21 10:15',
    status: 'pending_confirm',
    confidence: 0.48,
    options: [
      {
        id: 'opt_link_0',
        label: '归入项目「调账专项」',
        decision: 'link_project',
        project_id: 'proj-1',
        confidence: 0.48,
        recommended: true,
      },
      {
        id: 'opt_standalone',
        label: '单独存档（与项目无关）',
        decision: 'standalone',
        project_id: null,
        confidence: null,
        recommended: false,
      },
      {
        id: 'opt_create_project',
        label: '新建独立项目',
        decision: 'create_project',
        project_id: null,
        confidence: null,
        recommended: false,
      },
    ],
    updated_at: 1766280000000,
  };

  const cardHtml = renderToStaticMarkup(
    createElement(audioAttrMod.AudioAttributionCard, {
      items: [item],
      onChooseOption: () => {},
    }),
  );

  assert.ok(cardHtml.includes('下周三把调账专项的复核表和运营数据对齐一下'), cardHtml);
  assert.ok(cardHtml.includes('2026-12-21 10:15'), cardHtml);
  assert.ok(cardHtml.includes('归入项目「调账专项」'), cardHtml);
  assert.ok(cardHtml.includes('单独存档（与项目无关）'), cardHtml);
  assert.ok(cardHtml.includes('新建独立项目'), cardHtml);
  assert.ok(cardHtml.includes('推荐'), cardHtml);

  // Sparse fallback still guarantees >= 2 clickable options
  const sparseOptions = audioAttrMod.ensureAttributionOptions({ ...item, options: [] });
  assert.ok(sparseOptions.length >= 2, `Expected >=2 fallback options, got ${sparseOptions.length}`);
});

test('R42-2e: smoothStreamReveal drains bursts progressively, preserves CJK & emojis, snaps on done/hidden, and renders caret', () => {
  const richText = '织记🚀工作记忆👨‍👩‍👧‍👦中国🇨🇳✅';
  const graphemes = smoothRevealMod.splitGraphemes(richText);
  assert.ok(graphemes.includes('织'), graphemes.join('|'));
  assert.ok(graphemes.includes('🚀'), graphemes.join('|'));
  assert.ok(graphemes.includes('👨‍👩‍👧‍👦'), graphemes.join('|'));
  assert.ok(graphemes.includes('🇨🇳'), graphemes.join('|'));
  assert.equal(graphemes.join(''), richText);

  // Progressive drain of 150-char CJK + emoji burst
  const burst = '织记智能知识图谱整理完成🚀'.repeat(12); // 156 graphemes
  const totalGraphemes = smoothRevealMod.splitGraphemes(burst).length;
  assert.ok(totalGraphemes >= 150, `Expected >=150 graphemes, got ${totalGraphemes}`);

  const revealer = new smoothRevealMod.SmoothStreamRevealer('', true);
  let state = revealer.update(burst, true, false);
  assert.equal(state.shownCount, 0);

  const progression = [];
  let frames = 0;
  while (!state.done && frames < 100) {
    state = revealer.step(16.67, false);
    progression.push(state.shownCount);
    // Verify no torn surrogate pairs (every intermediate frame is valid UTF-16)
    assert.ok(!/[\uD800-\uDBFF](?![\uDC00-\uDFFF])/.test(state.text), 'No lone high surrogate');
    assert.ok(!/(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/.test(state.text), 'No lone low surrogate');
    frames += 1;
  }

  assert.ok(frames >= 20 && frames <= 90, `Expected silky typewriter multi-frame drain (20..90 frames), took ${frames}`);
  assert.ok(progression[0] > 0 && progression[0] < totalGraphemes, 'First frame must reveal partially, not dump 100%');
  assert.equal(state.text, burst);
  assert.equal(state.done, true);

  // Instant snap when animateReveal defaults to active (2/3-arg backward compat) and active becomes false
  const snapOnDone = new smoothRevealMod.SmoothStreamRevealer('', true);
  snapOnDone.update(burst, true, false);
  const partial = snapOnDone.step(16.67, false);
  assert.ok(partial.shownCount < totalGraphemes);
  const doneState = snapOnDone.update(burst, false, false);
  assert.equal(doneState.text, burst);
  assert.equal(doneState.done, true);
  assert.equal(doneState.revealing, false);

  // Instant snap when document.hidden === true
  const snapOnHidden = new smoothRevealMod.SmoothStreamRevealer('', true);
  snapOnHidden.update(burst, true, false);
  const hiddenState = snapOnHidden.step(16.67, true);
  assert.equal(hiddenState.text, burst);
  assert.equal(hiddenState.done, true);

  // BuiltinAnswer renders .chat-stream-caret while streaming, removes it when done
  const streamingAnswerHtml = renderToStaticMarkup(
    createElement(builtinAnswerMod.BuiltinAnswer, {
      text: '正在输出分析结论',
      streaming: true,
    }),
  );
  assert.ok(streamingAnswerHtml.includes('chat-stream-caret'), streamingAnswerHtml);

  const completedAnswerHtml = renderToStaticMarkup(
    createElement(builtinAnswerMod.BuiltinAnswer, {
      text: '最终分析结论已完成。',
      streaming: false,
    }),
  );
  assert.ok(!completedAnswerHtml.includes('chat-stream-caret'), completedAnswerHtml);
  assert.ok(completedAnswerHtml.includes('最终分析结论已完成。'), completedAnswerHtml);
});

test('R42-Guards: Standing CSS & Toaster regression guards remain intact', () => {
  const styleCss = fs.readFileSync(path.resolve(root, 'src/style.css'), 'utf8');
  assert.match(styleCss, /svg:not\(\.qr-code-svg\):not\(\.graph-edges-svg\)/);

  const mainTsx = fs.readFileSync(path.resolve(root, 'src/main.tsx'), 'utf8');
  assert.ok(mainTsx.includes('visibleToasts={1}'), 'Sonner Toaster must keep visibleToasts={1}');
});

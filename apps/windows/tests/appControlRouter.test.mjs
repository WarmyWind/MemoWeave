import assert from 'node:assert/strict';
import test from 'node:test';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';

const here = path.dirname(fileURLToPath(import.meta.url));
const routerEntry = path.resolve(here, '../src/features/chat/appControlRouter.ts');

const bundled = await build({
  entryPoints: [routerEntry],
  bundle: true,
  format: 'esm',
  platform: 'neutral',
  write: false,
});

const dataUrl = `data:text/javascript;base64,${Buffer.from(bundled.outputFiles[0].text, 'utf8').toString('base64')}`;
const { parseAppControlIntent } = await import(dataUrl);

test('CFUNC-R13-01 negative: CSS prefers-color-scheme explanation must NOT be hijacked', () => {
  const prompts = [
    '请用两句话解释 CSS 中 prefers-color-scheme 实现深色模式的原理（不要执行任何命令）。',
    '请解释一下深色模式和浅色模式的区别',
    '为什么系统要支持深色模式？',
    '如何在 HTML 和 CSS 中实现夜间模式切换？',
    '用三句话介绍 CSS 变量如何控制主题配色',
    '对比深色模式与浅色模式的优缺点',
    '不要执行任何命令，讲讲深色模式的原理',
  ];
  for (const p of prompts) {
    assert.equal(parseAppControlIntent(p), null, `Expected null for informational prompt: ${p}`);
  }
});

test('CFUNC-R13-01 & CUI-R13-04 positive: natural light/dark/system theme phrasing matches cleanly', () => {
  for (const p of ['把外观切到浅色', '把外观切换为浅色', '外观切到浅色', '切到浅色', '切换浅色模式', '切换回浅色模式']) {
    assert.deepEqual(parseAppControlIntent(p), { kind: 'appearance_set_mode', mode: 'light' }, `Prompt: ${p}`);
  }
  for (const p of ['把外观切到深色', '把外观切换为深色', '外观切到深色', '切到深色', '切换深色模式']) {
    assert.deepEqual(parseAppControlIntent(p), { kind: 'appearance_set_mode', mode: 'dark' }, `Prompt: ${p}`);
  }
  for (const p of ['把外观切到跟随系统', '外观设置成跟随系统']) {
    assert.deepEqual(parseAppControlIntent(p), { kind: 'appearance_set_mode', mode: 'system' }, `Prompt: ${p}`);
  }
});

test('Safety-critical emergency stop ALWAYS takes highest priority', () => {
  assert.deepEqual(parseAppControlIntent('紧急停止全部采集'), { kind: 'emergency_stop' });
  assert.deepEqual(parseAppControlIntent('立刻紧急停止'), { kind: 'emergency_stop' });
  assert.deepEqual(parseAppControlIntent('emergency stop now'), { kind: 'emergency_stop' });
});

test('CFUNC-R13-06 navigation to people directory and model inspection match accurately', () => {
  assert.deepEqual(parseAppControlIntent('打开人物档案'), { kind: 'navigate', target: 'people' });
  assert.deepEqual(parseAppControlIntent('打开知识图谱'), { kind: 'navigate', target: 'graph' });
  assert.deepEqual(parseAppControlIntent('查看当前正在使用什么模型和外部代理'), { kind: 'model_inspect' });
  assert.deepEqual(parseAppControlIntent('帮我重建本地语义检索索引'), { kind: 'semantic_rebuild' });
});

test('CFUNC-R14-02 local bundled recognition/memory models route to memory_inspect before model_inspect', () => {
  const localModelPrompts = [
    '检查本机语音、OCR 和语义模型状态',
    '检查本机识别能力与本地模型状态',
    '查看 5 项本地模型状态',
    '检查本机 ASR、VAD、声纹和嵌入模型状态',
    '查看本机模型是否就绪',
    '检查向量模型和语义模型状态',
    '查看本机工作记忆状态',
  ];
  for (const p of localModelPrompts) {
    assert.deepEqual(parseAppControlIntent(p), { kind: 'memory_inspect' }, `Expected memory_inspect for: ${p}`);
  }

  const llmAndHarnessPrompts = [
    '查看当前正在使用什么模型和外部代理',
    '查看外部代理',
    '当前对话模型',
    '查看当前对话模型',
    '查看 LLM 模型状态',
    '检查当前模型状态',
  ];
  for (const p of llmAndHarnessPrompts) {
    assert.deepEqual(parseAppControlIntent(p), { kind: 'model_inspect' }, `Expected model_inspect for: ${p}`);
  }

  // Ensure mutating toggles still route to their dedicated handlers
  assert.deepEqual(parseAppControlIntent('开启本机工作记忆'), { kind: 'memory_toggle', enabled: true });
  assert.deepEqual(parseAppControlIntent('开启主动感知'), { kind: 'proactive_vad_toggle', enabled: true });
  assert.deepEqual(parseAppControlIntent('开启窗口 OCR'), { kind: 'window_capture_start', query: 'OCR' });
});

test('R16 Knowledge Base chat shortcuts route accurately without hijacking explanations', () => {
  assert.deepEqual(parseAppControlIntent('智能梳理图谱'), { kind: 'kb_curate_graph' });
  assert.deepEqual(parseAppControlIntent('帮我智能梳理时间线'), { kind: 'kb_curate_timeline' });
  assert.deepEqual(parseAppControlIntent('智能归档'), { kind: 'kb_smart_archive', targetName: undefined });
  assert.deepEqual(parseAppControlIntent('帮我归档已完成的项目“旧版迁移2025”'), {
    kind: 'kb_smart_archive',
    targetName: '旧版迁移2025',
  });
  assert.deepEqual(parseAppControlIntent('把知识图谱里的‘知微’合并到‘林知微’'), {
    kind: 'kb_merge_nodes',
    sourceName: '知微',
    targetName: '林知微',
  });
  assert.deepEqual(parseAppControlIntent('新建项目节点：织记知识库'), {
    kind: 'kb_create_node',
    nodeKind: 'project',
    title: '织记知识库',
  });
  assert.deepEqual(parseAppControlIntent('在今天的时间线新增一条工作记录：15:00 完成织记知识库评审会'), {
    kind: 'kb_create_timeline',
    occurredTime: '15:00',
    title: '完成织记知识库评审会',
  });
  // Informational prompt must NOT be hijacked
  assert.equal(parseAppControlIntent('解释一下什么是知识图谱的实体去重原理'), null);
});

test('R24B-2 perception schedule, snooze, watchlist, and status intents route cleanly', () => {
  assert.deepEqual(parseAppControlIntent('设置工作日 9 点到 18 点开启主动感知'), {
    kind: 'perception_schedule_set',
    label: '工作日',
    daysOfWeek: [1, 2, 3, 4, 5],
    startHm: '09:00',
    endHm: '18:00',
    scope: 'both',
  });
  assert.deepEqual(parseAppControlIntent('每天 22 点到 2 点主动感知'), {
    kind: 'perception_schedule_set',
    label: '每天',
    daysOfWeek: [1, 2, 3, 4, 5, 6, 7],
    startHm: '22:00',
    endHm: '02:00',
    scope: 'both',
  });
  assert.deepEqual(parseAppControlIntent('周末 10:30 到 16:00 仅音频感知'), {
    kind: 'perception_schedule_set',
    label: '周末',
    daysOfWeek: [6, 7],
    startHm: '10:30',
    endHm: '16:00',
    scope: 'audio',
  });
  assert.deepEqual(parseAppControlIntent('关闭时间段限制'), { kind: 'perception_schedule_disable' });
  assert.deepEqual(parseAppControlIntent('今天暂停主动感知'), { kind: 'perception_snooze_today' });
  assert.deepEqual(parseAppControlIntent('恢复主动感知'), { kind: 'perception_snooze_clear' });
  assert.deepEqual(parseAppControlIntent('打开 Word、PPT、WPS 时自动感知'), {
    kind: 'perception_watchlist_add',
    appQueries: ['Word', 'PPT', 'WPS'],
  });
  assert.deepEqual(parseAppControlIntent('开启窗口白名单'), { kind: 'perception_watchlist_toggle', enabled: true });
  assert.deepEqual(parseAppControlIntent('关闭窗口白名单'), { kind: 'perception_watchlist_toggle', enabled: false });
  assert.deepEqual(parseAppControlIntent('查看主动感知规则'), { kind: 'perception_status_inspect' });
  assert.deepEqual(parseAppControlIntent('主动感知状态'), { kind: 'perception_status_inspect' });
  // Informational prompt & legacy toggle remain unaffected
  assert.equal(parseAppControlIntent('解释一下什么是主动感知时间段'), null);
  assert.deepEqual(parseAppControlIntent('开启主动感知'), { kind: 'proactive_vad_toggle', enabled: true });
});

test('R28A hotword add, alias mapping, and toggle intents route accurately', () => {
  assert.deepEqual(parseAppControlIntent('添加热词 林知微、灯塔计划'), {
    kind: 'perception_hotwords_add',
    entries: ['林知微', '灯塔计划'],
  });
  assert.deepEqual(parseAppControlIntent('帮我添加热词：Q4, MemoWeave'), {
    kind: 'perception_hotwords_add',
    entries: ['Q4', 'MemoWeave'],
  });
  assert.deepEqual(parseAppControlIntent('添加热词纠偏 PU4 改为 Q4'), {
    kind: 'perception_hotwords_add',
    entries: ['PU4=>Q4'],
  });
  assert.deepEqual(parseAppControlIntent('添加热词映射 林芝威->林知微'), {
    kind: 'perception_hotwords_add',
    entries: ['林芝威=>林知微'],
  });
  assert.deepEqual(parseAppControlIntent('开启热词纠偏'), {
    kind: 'perception_hotwords_toggle',
    enabled: true,
  });
  assert.deepEqual(parseAppControlIntent('关闭热词纠偏'), {
    kind: 'perception_hotwords_toggle',
    enabled: false,
  });
  assert.deepEqual(parseAppControlIntent('打开热词设置'), {
    kind: 'open_settings',
    target: 'audio',
    label: '语音与会议采集',
  });
  assert.equal(parseAppControlIntent('解释一下什么是热词纠偏原理'), null);
});

test('R28B-2 provider switch routes external pi & hermes without breaking builtin_pi', () => {
  for (const p of ['切换到外部 pi', '切换到外部pi', '切换到 Pi CLI', '改用 pi 代理']) {
    assert.deepEqual(parseAppControlIntent(p), { kind: 'provider_switch', backend: 'pi' }, `Prompt: ${p}`);
  }
  for (const p of ['切换到 hermes', '换成 Hermes Agent', '改用 hermes']) {
    assert.deepEqual(parseAppControlIntent(p), { kind: 'provider_switch', backend: 'hermes' }, `Prompt: ${p}`);
  }
  for (const p of ['切换到内置助手', '切换回内置对话助手', '切换到内置 pi', '改用内置pi']) {
    assert.deepEqual(parseAppControlIntent(p), { kind: 'provider_switch', backend: 'builtin_pi' }, `Prompt: ${p}`);
  }
  assert.deepEqual(parseAppControlIntent('切换到 Antigravity'), { kind: 'provider_switch', backend: 'agy' });
  assert.deepEqual(parseAppControlIntent('切换到 Codex'), { kind: 'provider_switch', backend: 'codex' });
  assert.equal(parseAppControlIntent('请使用 pi 计算圆周率近似值'), null);
  assert.equal(parseAppControlIntent('解释一下 Hermes 代理和外部 API 的区别'), null);
});

test('R31B meeting dual-track toggle routes cleanly without hijacking explanations', () => {
  assert.deepEqual(parseAppControlIntent('开启会议双轨收音'), { kind: 'perception_meeting_dual_track_toggle', enabled: true });
  assert.deepEqual(parseAppControlIntent('关闭会议双轨'), { kind: 'perception_meeting_dual_track_toggle', enabled: false });
  assert.equal(parseAppControlIntent('解释一下会议双轨收音的原理'), null);
});

import { appearancePalettes } from '../appearance/appearance';
import type { SettingsTarget } from '../settings/SettingsWorkspace';
import type { AppControlIntent } from './appControlTypes';

const PALETTE_NAMES = appearancePalettes.map(p => p.label);

function extractNumber(text: string): number | null {
  const m = text.match(/(\d{1,4})/);
  if (!m) return null;
  const n = Number(m[1]);
  return Number.isInteger(n) && n > 0 ? n : null;
}

function cleanQuoted(raw: string): string {
  return raw
    .trim()
    .replace(/^[“”‘’"'「」『』《》【】\s:：]+/, '')
    .replace(/[“”‘’"'「」『』《》【】\s。！!？?，,]+$/, '')
    .trim();
}

function extractAfter(text: string, markers: string[]): string | null {
  for (const marker of markers) {
    const idx = text.indexOf(marker);
    if (idx >= 0) {
      const tail = cleanQuoted(text.slice(idx + marker.length));
      if (tail) return tail;
    }
  }
  return null;
}

function parseHmToken(hRaw: string, mRaw?: string, half?: string): string | null {
  const h = Number(hRaw);
  const m = half ? 30 : mRaw ? Number(mRaw) : 0;
  if (!Number.isInteger(h) || !Number.isInteger(m) || h < 0 || h > 23 || m < 0 || m > 59) return null;
  return `${String(h).padStart(2, '0')}:${String(m).padStart(2, '0')}`;
}

function parseHotwordControlIntent(text: string): AppControlIntent | null {
  if (/热词(?:同音)?纠偏/.test(text) && /(开启|打开|启用|关闭|停用|禁用)/.test(text)) {
    const disable = /(关闭|停用|禁用)/.test(text);
    return { kind: 'perception_hotwords_toggle', enabled: !disable };
  }
  const addMatch = text.match(/^(?:帮我|请|帮忙)?(?:添加|新增|加入|增加)(?:一条|一个)?(?:热词(?:同音)?纠偏|热词映射|语音热词|热词)\s*[:：]?\s*(.+)$/);
  if (!addMatch || !addMatch[1]) return null;
  const tail = cleanQuoted(addMatch[1]);
  if (!tail) return null;
  const parts = tail.split(/[、,，;；]+/).map(s => cleanQuoted(s)).filter(Boolean);
  const entries: string[] = [];
  for (const part of parts) {
    const arrow = part.match(/^(.+?)\s*(?:=>|->|改为|改成|替换为|替换成|映射为|映射到|纠偏为|纠正为)\s*(.+)$/);
    if (arrow) {
      const wrong = cleanQuoted(arrow[1].replace(/^(?:把|将)\s*/, ''));
      const correct = cleanQuoted(arrow[2]);
      if (wrong && correct) entries.push(`${wrong}=>${correct}`);
    } else if (part.length <= 64) {
      entries.push(part);
    }
  }
  return entries.length ? { kind: 'perception_hotwords_add', entries } : null;
}

function parsePerceptionScheduleIntent(text: string): AppControlIntent | null {
  if (!/(主动感知|自动感知|感知时段|感知时间|仅音频感知|仅窗口感知)/.test(text)) return null;
  const colonRange = text.match(/(\d{1,2})(?::|：)(\d{2})\s*(?:到|至|-|—|–|~)\s*(\d{1,2})(?::|：)(\d{2})/);
  const dotRange = text.match(/(\d{1,2})\s*点\s*(?:(半)|(\d{1,2})\s*分?)?\s*(?:到|至|-|—|–|~)\s*(\d{1,2})\s*点\s*(?:(半)|(\d{1,2})\s*分?)?/);
  let startHm: string | null = null;
  let endHm: string | null = null;
  if (colonRange) {
    startHm = parseHmToken(colonRange[1], colonRange[2]);
    endHm = parseHmToken(colonRange[3], colonRange[4]);
  } else if (dotRange) {
    startHm = parseHmToken(dotRange[1], dotRange[3], dotRange[2]);
    endHm = parseHmToken(dotRange[4], dotRange[6], dotRange[5]);
  }
  if (!startHm || !endHm) return null;

  let daysOfWeek: number[] = [1, 2, 3, 4, 5, 6, 7];
  let label = '每天';
  if (/工作日/.test(text)) {
    daysOfWeek = [1, 2, 3, 4, 5];
    label = '工作日';
  } else if (/周末/.test(text)) {
    daysOfWeek = [6, 7];
    label = '周末';
  } else if (/(每天|每日|全天)/.test(text)) {
    daysOfWeek = [1, 2, 3, 4, 5, 6, 7];
    label = '每天';
  } else {
    const map: Record<string, number> = { 一: 1, 二: 2, 三: 3, 四: 4, 五: 5, 六: 6, 日: 7, 天: 7 };
    const found = new Set<number>();
    for (const m of text.matchAll(/(?:周|星期)([一二三四五六日天])/g)) {
      const d = map[m[1]];
      if (d) found.add(d);
    }
    if (found.size) {
      daysOfWeek = Array.from(found).sort((a, b) => a - b);
      label = '自定义时段';
    }
  }
  const scope: 'both' | 'audio' | 'screen' = /仅音频|只.*音频/.test(text)
    ? 'audio'
    : /仅窗口|只.*窗口/.test(text)
      ? 'screen'
      : 'both';
  return { kind: 'perception_schedule_set', label, daysOfWeek, startHm, endHm, scope };
}

function looksLikeGeneralWritingOrCode(text: string): boolean {
  const lower = text.toLowerCase();
  if (text.length > 140) return true;
  if (text.includes('```') || text.includes('\n')) return true;
  // Never intercept explanatory, informational, conceptual, or writing/coding questions
  if (
    /(写一段|生成一段|写个|帮我写|代码示例|对比表格|请直接用中文回复|设计规范|重构|解释|原理|什么是|为什么|为何|区别|对比|差异|介绍|如何实现|怎么实现|怎么工作|工作原理|概念|定义|教程|优缺点|分析一下|总结一下|用[一二两三四五六七八九十\d]+句话|不要执行任何命令|不要执行命令|不要调用工具|不要调用任何|伪代码)/.test(
      text,
    )
  ) {
    return true;
  }
  if (
    /(prefers-color-scheme|@media|media\s+query|\bcss\b|\bhtml\b|\bjavascript\b|\btypescript\b|\breact\b|\bvue\b|\bsqlite\b|\bhttp\/3\b|\bquic\b|\bpaxos\b|\braft\b|function |const |interface |class |tokio|\brust\b|\bpython\b|代码)/.test(
      lower,
    )
  ) {
    return true;
  }
  return false;
}

function parseFontSizeIntent(text: string): AppControlIntent | null {
  if (!/(字号|字体大小|文字大小|界面字体|字体)/.test(text)) return null;
  if (/(查看|检查|当前).*(字号|字体大小|文字大小)/.test(text) && !/(调|改|设|换|恢|重|放|缩|增|减|加|\d{2})/.test(text)) {
    return { kind: 'appearance_inspect' };
  }
  const pxMatch = text.match(/(?:到|为|成|调至|设为|改为|改成|恢复到|恢复至|恢复为|调到|设成|变成|改到)?\s*(\d{1,2})\s*(?:px|像素|号)?/i);
  if (pxMatch && /(调|改|设|换|恢|重|变|px|像素|\d{2})/i.test(text)) {
    const px = Number(pxMatch[1]);
    if (Number.isInteger(px) && px >= 10 && px <= 28) {
      return { kind: 'appearance_set_font_size', fontSizePx: px };
    }
  }
  if (/(恢复默认|默认字号|默认大小|重置字号|恢复原样|复原|还原)/.test(text)) {
    return { kind: 'appearance_set_font_size', resetDefault: true, fontSizePx: 14, presetLabel: '标准' };
  }
  const presetMap: Array<[RegExp, number, string]> = [
    [/紧凑/, 13, '紧凑'],
    [/标准/, 14, '标准'],
    [/舒适/, 16, '舒适'],
    [/超大/, 20, '超大'],
    [/大号/, 18, '大号'],
  ];
  for (const [re, px, presetLabel] of presetMap) {
    if (re.test(text) && /(调|改|设|换|切|用|选|成|为|到)/.test(text)) {
      return { kind: 'appearance_set_font_size', fontSizePx: px, presetLabel };
    }
  }
  if (/(调大|放大|改大|增大|加大|变大|大一点|大一些|大些|大一号|再大)/.test(text)) {
    return { kind: 'appearance_set_font_size', deltaPx: 2 };
  }
  if (/(调小|缩小|改小|减小|变小|小一点|小一些|小些|小一号|再小)/.test(text)) {
    return { kind: 'appearance_set_font_size', deltaPx: -2 };
  }
  return null;
}

export function parseAppControlIntent(raw: string): AppControlIntent | null {
  const text = raw.trim();
  if (!text) return null;
  const lower = text.toLowerCase();

  // 0. HIGHEST PRIORITY: Safety-critical Emergency Stop (NEVER falls through to shell/LLM!)
  if (
    /(紧急停止|立即停止全部采集|停止全部采集|急停全部采集|全部急停|紧急暂停全部)/.test(text) ||
    lower.includes('emergency stop')
  ) {
    return { kind: 'emergency_stop' };
  }

  // Avoid intercepting long multi-paragraph coding/writing prompts
  if (looksLikeGeneralWritingOrCode(text)) return null;

  // 1. Resume global work / pause / resume capture
  if (/(恢复后台|恢复新工作|解除紧急停止|恢复后台与新工作|解除急停)/.test(text)) {
    return { kind: 'resume_global_work' };
  }
  if (/(暂停全部采集|暂停所有采集|暂停采集|先暂停采集)/.test(text) && !text.includes('手机')) {
    return { kind: 'pause_capture' };
  }
  if (/(恢复采集|继续采集|恢复全部采集|恢复暂停的采集)/.test(text) && !text.includes('手机')) {
    return { kind: 'resume_capture' };
  }

  // 2. Appearance (font size, theme & accent palette)
  const fontSizeIntent = parseFontSizeIntent(text);
  if (fontSizeIntent) return fontSizeIntent;
  for (const name of PALETTE_NAMES) {
    if (text.includes(name) && /(主题|配色|颜色|色调|改成|换成|切换|设为)/.test(text)) {
      return { kind: 'appearance_set_accent', accentName: name };
    }
  }
  if (/(浅色模式|亮色模式|切换回浅色|切回浅色|切换到浅色|切到浅色|切换为浅色|切换浅色|改成浅色|改为浅色|开启浅色|换成浅色|设为浅色|白天模式)/.test(text)) {
    return { kind: 'appearance_set_mode', mode: 'light' };
  }
  if (/(深色模式|暗色模式|暗黑模式|夜间模式|切换回深色|切回深色|切换到深色|切到深色|切换为深色|切换深色|改成深色|改为深色|开启深色|换成深色|设为深色|切换到暗色|切到暗色|切换为暗色|改成暗色|改为暗色)/.test(text)) {
    return { kind: 'appearance_set_mode', mode: 'dark' };
  }
  if (/(跟随系统|自动主题|外观设置成跟随系统|主题跟随系统|系统主题)/.test(text) && /(外观|主题|模式|设置|切换|切到|改成|改为|设为)/.test(text)) {
    return { kind: 'appearance_set_mode', mode: 'system' };
  }
  if (/(查看|检查|当前).*(外观|主题|配色)/.test(text) || /^(当前主题|外观设置|主题设置)$/.test(text)) {
    return { kind: 'appearance_inspect' };
  }

  // 3. Profile, Todos, Notifications, Reminders, Onboarding
  if (/(称呼|昵称|名字)/.test(text) && /(改成|改为|设为|设置为|改名为|换成|叫)/.test(text)) {
    const name = extractAfter(text, ['设置为', '改成', '改为', '设为', '改名为', '换成', '叫做', '叫']);
    if (name && name.length <= 32) return { kind: 'owner_set', name };
  }
  if (/(查看|检查|当前).*(称呼|昵称)/.test(text)) {
    return { kind: 'owner_inspect' };
  }
  if (/(今天有哪些待办|今日待办|查看待办|我的待办|有哪些待办|今天有什么待办|待办清单|待办事项)/.test(text) && !/(汇总|周报|汇报)/.test(text)) {
    return { kind: 'todos_check' };
  }
  if (/(所有|全部)?未读通知.*(已读|清除|标记)|(标为已读|全部已读|清空通知)/.test(text)) {
    return { kind: 'notifications_mark_all_read' };
  }
  if (/(查看|看看|有哪些|检查).*(未读通知|系统通知|通知中心|通知)/.test(text)) {
    return { kind: 'notifications_list' };
  }
  if (/(到期与系统提醒|系统提醒|到期提醒)/.test(text) && /(开启|打开|启用|关闭|停用|禁用)/.test(text)) {
    const disable = /(关闭|停用|禁用)/.test(text);
    return { kind: 'reminders_toggle', enabled: !disable };
  }
  if (/(新手引导|使用引导|重新看一遍引导|再看一遍引导)/.test(text)) {
    return { kind: 'onboarding_replay' };
  }

  // 4. Memory, Local Models, Semantic Index, Retention, Document Import
  if (/(重建|刷新|更新).*(语义|检索|向量)?.*索引/.test(text)) {
    return { kind: 'semantic_rebuild' };
  }
  if (/(保留期限|保留天数|保留时间|保留策略)/.test(text)) {
    const days = extractNumber(text);
    if (days && /(改成|改为|设为|设置|调整|缩短|修改)/.test(text)) {
      if (/(音频|原音|录音)/.test(text)) return { kind: 'retention_set', audioDays: days };
      if (/(执行|工具)/.test(text)) return { kind: 'retention_set', executionDays: days };
      if (/(诊断|日志)/.test(text)) return { kind: 'retention_set', diagnosticDays: days };
      return { kind: 'retention_set', workDays: days };
    }
    return { kind: 'retention_inspect' };
  }
  if (/(工作文档|本地文档|电脑里的.*文档|导入.*记忆库|导入资料|导入文件|导入文件夹)/.test(text) && /(导入|添加|上传)/.test(text)) {
    return { kind: 'import_open' };
  }
  const asksLocalBundledModels =
    /(本机工作记忆|工作记忆|本地模型|本机模型|5\s*项本地模型|五项本地模型|识别能力|识别模型|语音模型|语音识别|声纹|语义模型|语义检索|向量模型|嵌入模型|\basr\b|\bocr\b|\bvad\b|\bembedding\b)/i.test(
      text,
    ) ||
    (/(语音|听写|转写)/.test(text) && /(模型|识别|状态|就绪)/.test(text));
  const asksChatLlmExplicitly =
    /(对话模型|外部代理|会话代理|\bllm\b|ollama|lm\s*studio|codex|antigravity|\bagy\b|hermes|\bpi\s*cli\b|外部\s*pi\b|内置助手|内置对话助手)/i.test(text);
  if (
    asksLocalBundledModels &&
    !asksChatLlmExplicitly &&
    /(查看|检查|看看|确认|状态|就绪|是否可用|有哪些|情况|正常)/.test(text) &&
    !/(开启|打开|启用|关闭|停用|停止|暂停|重建|刷新|更新|改成|改为|设为|导入)/.test(text)
  ) {
    return { kind: 'memory_inspect' };
  }
  if (/(本机工作记忆|工作记忆)/.test(text) && /(开启|打开|启用|关闭|停用)/.test(text) && !/(外部代理|允许外部代理)/.test(text)) {
    const disable = /(关闭|停用)/.test(text);
    return { kind: 'memory_toggle', enabled: !disable };
  }

  // 5. Capture, Perception Policy, Microphone, Proactive VAD, Window OCR
  const hotwordIntent = parseHotwordControlIntent(text);
  if (hotwordIntent) return hotwordIntent;
  if (/(会议双轨|双轨收音|双轨会议)/.test(text) && /(开启|打开|启用|关闭|停用|禁用)/.test(text)) {
    const disable = /(关闭|停用|禁用)/.test(text);
    return { kind: 'perception_meeting_dual_track_toggle', enabled: !disable };
  }
  if (/(今天|今日).*(暂停|停用|关闭).*(主动感知|感知)|(暂停|停用).*(主动感知|感知).*(今天|今日|到明天|至明天)/.test(text)) {
    return { kind: 'perception_snooze_today' };
  }
  if (/(恢复主动感知|恢复感知|取消今日暂停|取消今天暂停|解除今日暂停)/.test(text)) {
    return { kind: 'perception_snooze_clear' };
  }
  if (/(关闭|取消|停用|解除).*(时间段限制|时段限制|按时间段|感知时段|感知时间段)/.test(text)) {
    return { kind: 'perception_schedule_disable' };
  }
  const schedIntent = parsePerceptionScheduleIntent(text);
  if (schedIntent) return schedIntent;
  if (/窗口白名单/.test(text) && /(开启|打开|启用|关闭|停用|禁用)/.test(text)) {
    const disable = /(关闭|停用|禁用)/.test(text);
    return { kind: 'perception_watchlist_toggle', enabled: !disable };
  }
  const watchMatch = text.match(/(?:打开|切换到|使用)\s*(.+?)\s*(?:时|的时候|后)\s*(?:自动感知|主动感知|开启感知|自动记录)/);
  if (watchMatch && watchMatch[1]) {
    const appQueries = watchMatch[1]
      .split(/[、,，;；和与及/]+/)
      .map(s => cleanQuoted(s.replace(/(等|应用|软件|窗口)$/g, '')))
      .filter(Boolean);
    if (appQueries.length) return { kind: 'perception_watchlist_add', appQueries };
  }
  if (
    /(查看|检查|看看|列出|当前).*(主动感知规则|感知规则|感知策略|感知时段|窗口白名单|主动感知状态|感知状态)/.test(text) ||
    /^(主动感知规则|主动感知状态|感知策略状态|感知规则|感知状态)$/.test(text)
  ) {
    return { kind: 'perception_status_inspect' };
  }
  if (/(主动感知|自动收音|vad)/i.test(text) && /(开启|打开|启用|关闭|停用|停止)/.test(text)) {
    const disable = /(关闭|停用|停止)/.test(text);
    return { kind: 'proactive_vad_toggle', enabled: !disable };
  }
  if (/(停止|关闭).*(窗口感知|窗口采集|屏幕采集|窗口\s*ocr)/i.test(text)) {
    return { kind: 'window_capture_stop' };
  }
  if (/(开启|打开|开始|启用).*(窗口感知|窗口采集|窗口\s*ocr|对.*窗口的感知)/i.test(text)) {
    const m = text.match(/对(.+?)(?:窗口|的感知|进行)/);
    const query = cleanQuoted(m?.[1] ?? text.replace(/(开启|打开|开始|启用|窗口感知|窗口采集|对|的感知|窗口)/g, ''));
    return { kind: 'window_capture_start', query };
  }
  if (/(有哪些|查看|列出|检查).*(可采集|工作窗口|窗口列表|打开的窗口)/.test(text)) {
    return { kind: 'windows_list' };
  }
  if (/(采集状态|可用麦克风|麦克风列表|麦克风状态|录音设备|采集设备)/.test(text)) {
    return { kind: 'capture_inspect' };
  }

  // 6. Phone Sync & Companion LAN QR
  if (/(暂停|取消|停止|撤销).*(手机采集|手机收音|手机授权)/.test(text)) {
    return { kind: 'phone_pause_capture' };
  }
  if (/(授权|允许).*(手机采集|手机收音)/.test(text)) {
    const minutes = extractNumber(text) ?? 60;
    return { kind: 'phone_grant_capture', minutes: Math.max(5, Math.min(480, minutes)) };
  }
  if (/(关闭|停止).*(手机局域网|局域网监听|手机同步)/.test(text)) {
    return { kind: 'phone_stop' };
  }
  if (/(开启|打开|启动|生成).*(手机局域网|局域网监听|配对二维码|配对码|手机配对)/.test(text)) {
    return { kind: 'phone_start_qr' };
  }
  if (/(查看|检查).*(手机配对|手机同步|手机连接|手机状态)/.test(text)) {
    return { kind: 'phone_status' };
  }

  // 7. Model, External Harnesses, Consent, Connection Probe
  if (/(测试|检测|诊断|排查).*(当前模型|模型连接|模型服务|api\s*连接|连不上)/i.test(text) || /(连不上.*怎么修|模型连不上)/.test(text)) {
    return { kind: 'model_probe' };
  }
  if (/(允许外部代理|外部代理读取|外部代理访问).*(记忆|资料)/.test(text) && /(开启|打开|启用|允许|关闭|停用|禁止)/.test(text)) {
    const disable = /(关闭|停用|禁止)/.test(text);
    return { kind: 'external_memory_consent', enabled: !disable };
  }
  if (/(重新扫描|扫描|重新检测|检测本机).*(外部代理|代理)/.test(text)) {
    return { kind: 'harness_scan' };
  }
  if (
    /(切换|换成|改用|使用)/.test(text) &&
    /(codex|antigravity|\bagy\b|hermes|\bpi\s*cli\b|外部\s*pi\b|\bpi\s*代理|内置\s*pi\b|内置对话助手|内置助手)/i.test(text)
  ) {
    if (/(内置对话助手|内置助手|内置\s*pi\b)/i.test(text)) return { kind: 'provider_switch', backend: 'builtin_pi' };
    if (/(antigravity|\bagy\b)/i.test(text)) return { kind: 'provider_switch', backend: 'agy' };
    if (/hermes/i.test(text)) return { kind: 'provider_switch', backend: 'hermes' };
    if (/(\bpi\s*cli\b|外部\s*pi\b|\bpi\s*代理)/i.test(text)) return { kind: 'provider_switch', backend: 'pi' };
    if (/codex/i.test(text)) return { kind: 'provider_switch', backend: 'codex' };
  }
  if (
    /(查看|检查|看看|当前).*(使用什么模型|模型和外部代理|外部代理|模型状态|对话模型|llm\s*模型|当前代理|会话代理)/i.test(text) ||
    /^(当前对话模型|外部代理状态|当前外部代理|llm\s*模型状态?)$/i.test(text)
  ) {
    return { kind: 'model_inspect' };
  }

  // 8b. Knowledge Base Graph & Timeline CRUD / Smart Curation / Smart Archive / Merge
  const mergeMatch = text.match(/把(?:知识)?图谱(?:里|中)?的?[“"'‘「『]?([^“”"'‘’「」『』\s，,。]+)[”"'’」』]?\s*合并(?:到|入|至)[“"'‘「『]?([^“”"'‘’「」『』\s，,。]+)[”"'’」』]?/);
  if (mergeMatch && mergeMatch[1] && mergeMatch[2]) {
    return { kind: 'kb_merge_nodes', sourceName: cleanQuoted(mergeMatch[1]), targetName: cleanQuoted(mergeMatch[2]) };
  }
  if (/(智能梳理|自动梳理|梳理|整理).*(知识图谱|图谱|实体|去重|合并去重)/.test(text) || /^(智能梳理图谱|图谱智能梳理|合并去重)$/.test(text)) {
    return { kind: 'kb_curate_graph' };
  }
  if (/(智能梳理|自动梳理|梳理|整理).*(时间线|工作记录|今日记录)/.test(text) || /^(智能梳理时间线|时间线智能梳理)$/.test(text)) {
    return { kind: 'kb_curate_timeline' };
  }
  if (/(智能归档|自动归档|归档已完成|归档旧项目|归档项目)/.test(text)) {
    const quoted = text.match(/[“"'「『]([^“”"'「」『』]+)[”"'」』]/);
    return { kind: 'kb_smart_archive', targetName: quoted?.[1]?.trim() };
  }
  if (/(新建|创建|添加).*(图谱节点|项目节点|人物节点|主题节点|决策节点|笔记节点|知识节点)/.test(text)) {
    const nodeKind = text.includes('人物') ? 'person' : text.includes('主题') ? 'topic' : text.includes('决策') ? 'decision' : text.includes('笔记') ? 'note' : 'project';
    const title = extractAfter(text, ['：', ':', '节点', '项目', '人物', '主题', '决策', '笔记']);
    if (title) return { kind: 'kb_create_node', nodeKind, title };
  }
  if (/(时间线|今天|今日)?.*(新增|新建|补录|添加).*(工作记录|时间线记录|手记|备忘)/.test(text)) {
    const rawContent = extractAfter(text, ['：', ':', '工作记录', '时间线记录', '手记', '备忘']);
    if (rawContent) {
      const timeHit = rawContent.match(/^(\d{1,2}:\d{2})\s+(.+)$/);
      if (timeHit) {
        return { kind: 'kb_create_timeline', occurredTime: timeHit[1].padStart(5, '0'), title: cleanQuoted(timeHit[2]) };
      }
      return { kind: 'kb_create_timeline', title: rawContent };
    }
  }

  // 8. Workspace Navigation, Settings Shortcuts, Local Memory Search, Person Verify
  if (/(打开|前往|进入|跳转).*(设置)/.test(text)) {
    const map: [RegExp, SettingsTarget, string][] = [
      [/(模型|对话|代理|llm)/i, 'model', '模型与对话'],
      [/(记忆|数据|资料|保留|导入)/, 'memory', '记忆与资料'],
      [/(手机|配对|同步)/, 'phone', '手机配对与同步'],
      [/(麦克风|音频|收音|声纹|热词|双轨|vad)/i, 'audio', '语音与会议采集'],
      [/(窗口|屏幕|主动感知规则|感知时段|感知策略|感知规则|白名单|ocr)/i, 'screen', '工作窗口与规则'],
      [/(采集|设备)/, 'capture', '采集与设备'],
      [/(字号|文字大小|字体大小)/, 'font_size', '外观与字号'],
      [/(外观|主题|配色)/, 'appearance', '外观与字号'],
      [/(个人|称呼|提醒|通知|简报|快捷键)/, 'personal', '个人与偏好'],
      [/(mcp|用量|统计|工作方法|开发者)/i, 'dev_integrations', '开发者与外接集成'],
      [/(运行时|语义|迁移|数据库|维护)/, 'system_maintenance', '系统维护与迁移'],
    ];
    for (const [re, target, label] of map) {
      if (re.test(text)) return { kind: 'open_settings', target, label };
    }
    return { kind: 'open_settings', target: 'capture', label: '设置' };
  }
  if (/^(帮我)?(打开|进入|前往|切换到)(时间线|工作记录)$/.test(text) || /(打开时间线|前往时间线)/.test(text)) {
    return { kind: 'navigate', target: 'timeline' };
  }
  if (/^(帮我)?(打开|进入|前往|切换到)(知识图谱|图谱)$/.test(text) || /(打开知识图谱|打开图谱)/.test(text)) {
    return { kind: 'navigate', target: 'graph' };
  }
  if (/^(帮我)?(打开|进入|前往|查看)(人物档案|人物列表|人物目录)$/.test(text) || /(打开人物档案)/.test(text)) {
    return { kind: 'navigate', target: 'people' };
  }
  if (/(核对人物|查看人物|确认人物)/.test(text)) {
    const name = extractAfter(text, ['核对人物', '查看人物', '确认人物']);
    if (name) return { kind: 'person_verify', name };
  }
  if (/(搜索记忆|检索记忆|查一下记忆|搜索本机记忆|帮我搜索记忆|记忆里关于)/.test(text)) {
    const q = cleanQuoted(
      text
        .replace(/^(帮我|请|帮忙)?(搜索|检索|查一下|查找)?(本机|本地)?(工作)?记忆(里|中)?(关于)?/, '')
        .replace(/(的内容|的信息|的记录|相关内容|相关记录)$/, ''),
    );
    if (q) return { kind: 'memory_search', query: q };
  }

  return null;
}

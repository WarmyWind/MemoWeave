import type { ReactNode } from 'react';
import { Cpu, Database, Radio, SlidersHorizontal, User } from 'lucide-react';

export const settingsGroups = {
  capture: '采集与设备',
  memory: '记忆与资料',
  model: '模型与对话',
  personal: '个人与偏好',
  advanced: '进阶与开发者选项',
} as const;

export const settingsGroupIcons: Record<keyof typeof settingsGroups, ReactNode> = {
  capture: <Radio size={16} strokeWidth={1.65} aria-hidden="true" />,
  memory: <Database size={16} strokeWidth={1.65} aria-hidden="true" />,
  model: <Cpu size={16} strokeWidth={1.65} aria-hidden="true" />,
  personal: <User size={16} strokeWidth={1.65} aria-hidden="true" />,
  advanced: <SlidersHorizontal size={16} strokeWidth={1.65} aria-hidden="true" />,
};

export const settingsTargets = {
  capture: 'capture',
  audio: 'capture',
  microphone: 'capture',
  meeting_dual_track: 'capture',
  voice: 'capture',
  screen: 'capture',
  perception: 'capture',
  watchlist: 'capture',
  phone: 'capture',
  memory: 'memory',
  memory_switch: 'memory',
  import: 'memory',
  watched_folders: 'memory',
  retention: 'memory',
  backup: 'memory',
  model: 'model',
  external_agents: 'model',
  builtin_llm: 'model',
  personal: 'personal',
  owner: 'personal',
  reminders: 'personal',
  briefings: 'personal',
  ergonomics: 'personal',
  app_update: 'personal',
  appearance: 'personal',
  theme: 'personal',
  font_size: 'personal',
  onboarding: 'personal',
  advanced: 'advanced',
  dev_integrations: 'advanced',
  local_mcp: 'advanced',
  telemetry: 'advanced',
  methods: 'advanced',
  system_maintenance: 'advanced',
  runtime: 'advanced',
  semantic: 'advanced',
  migration: 'advanced',
} as const;

export type SettingsTarget = keyof typeof settingsTargets;
export type SettingsGroup = keyof typeof settingsGroups;

export interface SettingsSubItem {
  target: SettingsTarget;
  group: SettingsGroup;
  label: string;
  description: string;
  keywords: string[];
}

export const settingsSubItems: readonly SettingsSubItem[] = [
  // 1. capture (采集与设备 · 3 pages)
  {
    target: 'audio',
    group: 'capture',
    label: '语音与会议采集',
    description: '音频与人声自动收音、麦克风选择与测试、会议双轨热词、人物声纹及短噪音清理',
    keywords: [
      '音频', '语音', '麦克风', '录音', '主动感知', '自动收音', '测试麦克风', '收音环境',
      '会议', '双轨', '热词', '术语', '纠错', '腾讯会议', '飞书', '钉钉', 'teams', 'zoom',
      '声纹', '说话人', '短噪音', '噪音', '清理', 'audio', 'mic', 'voice', 'noise', 'meeting', 'dual', 'hotword',
    ],
  },
  {
    target: 'screen',
    group: 'capture',
    label: '工作窗口与规则',
    description: '工作窗口采集与视觉摘要、主动感知时段、关注应用白名单与自动归档规则',
    keywords: [
      '屏幕', '窗口', '截屏', '画面', '视觉', '感知', '时段', '规则', '白名单', '黑名单',
      '隐私', '自动归档', '归档', '热词', '热词库', 'screen', 'window', 'capture', 'ocr', 'vision', 'watchlist', 'schedule', 'perception',
    ],
  },
  {
    target: 'phone',
    group: 'capture',
    label: '手机配对与同步',
    description: '扫码或输入 6 位同步码连接手机版织记并持久同步',
    keywords: [
      '手机', '配对', '同步', '扫码', '二维码', '6位同步码', '同步码', '持久同步', '局域网',
      'android', 'phone', 'mobile', 'sync', 'qr', 'pair',
    ],
  },

  // 2. memory (记忆与资料 · 2 pages)
  {
    target: 'import',
    group: 'memory',
    label: '资料导入与工作目录',
    description: '智能整理本地文件夹、批量导入资料，以及注册常驻监控工作目录自动增量同步',
    keywords: [
      '导入', '资料', '文档', '文件夹', '批量', '重试', '批次',
      '监控目录', '增量同步', '文件夹监控', '监控工作目录', '监控', '常驻目录', '同步目录',
      'import', 'batch', 'folder', 'docx', 'pdf', 'watched', 'watched_folders', 'sync',
    ],
  },
  {
    target: 'retention',
    group: 'memory',
    label: '工作记忆与备份清理',
    description: '本机工作记忆开关、音频与文字保留期限、选择性清理及端到端加密备份恢复',
    keywords: [
      '工作记忆', '记忆', '开关', '隐私', '授权', '保留', '期限', '天数', '清理', '删除', '空间',
      '音频', '原音', '备份', '加密备份', '恢复', '加密', 'webdav', '数据库',
      'memory', 'toggle', 'retention', 'cleanup', 'delete', 'days', 'backup', 'recovery',
    ],
  },

  // 3. model (模型与对话 · 2 pages)
  {
    target: 'external_agents',
    group: 'model',
    label: '外部代理',
    description: 'Codex / Antigravity CLI / Pi CLI / Hermes Agent 连接、工作区与调用额度',
    keywords: [
      '外部代理', '代理', '调用额度', '额度', '预算', '工作区', '权限',
      'codex', 'agy', 'antigravity', 'pi', 'hermes', 'agent', 'budget', 'egress', 'harness',
    ],
  },
  {
    target: 'builtin_llm',
    group: 'model',
    label: '内置模型',
    description: 'OpenAI / Gemini / Anthropic / DeepSeek / 百度千帆与本机模型连接',
    keywords: [
      '内置模型', '内置助手', '模型', '连接', '千帆', '百度', 'openai', 'gemini', 'google',
      'vertex', 'claude', 'anthropic', 'deepseek', 'kimi', 'qwen', 'ollama', 'api', 'key', 'oauth', 'llm', 'qianfan',
    ],
  },

  // 4. personal (个人与偏好 · 3 pages)
  {
    target: 'owner',
    group: 'personal',
    label: '个人称呼与画像',
    description: '你的称呼、身份及系统记住的个人长期偏好画像',
    keywords: ['个人', '称呼', '姓名', '画像', '偏好', '身份', 'owner', 'profile', 'user', 'persona'],
  },
  {
    target: 'reminders',
    group: 'personal',
    label: '简报、提醒与快捷键',
    description: '每日工作简报、到期与系统提醒、开机自启、关闭到托盘、软件更新自动推送、体验反馈与全局快捷键',
    keywords: [
      '简报', '工作简报', '晨报', '晚报', '日报', '周报', '汇总',
      '提醒', '系统提醒', '通知', '待办', '到期',
      '开机', '自启', '快捷键', '热键', '托盘', '最小化', '最小化到托盘', '关闭窗口', '关闭主窗口', '关闭行为', '不再提示', '直接退出',
      '更新', '检查更新', '自动更新', '自动推送', '新版本', '升级', 'github', 'release', 'update',
      '加速节点', '国内加速', '中国大陆', '镜像', '测速', 'mirror', 'cdn',
      '反馈', '意见反馈', '用户体验', '建议', '问题反馈', 'bug', 'feedback', 'issue',
      'briefing', 'report', 'digest', 'reminder', 'notification', 'alert', 'autostart', 'shortcut', 'hotkey', 'tray', 'close_behavior',
    ],
  },
  {
    target: 'theme',
    group: 'personal',
    label: '外观与字号',
    description: '浅色/深色/跟随系统主题、界面文字大小（12–22px）、主题配色与使用引导',
    keywords: [
      '外观', '主题', '界面字号', '字号', '文字大小', '字体大小', '字体', '深色', '暗黑', '浅色', '夜间', '颜色', '配色',
      '引导', '使用引导', '新手', '向导',
      'theme', 'dark', 'light', 'appearance', 'font', 'font_size', 'onboarding',
    ],
  },

  // 5. advanced (进阶与开发者选项 · 2 pages — collapsed by default)
  {
    target: 'dev_integrations',
    group: 'advanced',
    label: '开发者与外接集成',
    description: '本地 MCP 控制服务、模型用量与延迟统计，以及可复用的结构化工作方法',
    keywords: [
      '本地 MCP', 'MCP', 'Claude Desktop', 'Antigravity', 'Cursor', '外部客户端', '控制服务', '回环', 'token', 'bridge',
      '用量', '延迟', '统计', '消耗', '耗时', 'telemetry', 'usage', 'latency', 'cost',
      '工作方法', '方法', '模板', '流程', 'sop', 'method', 'template', 'workflow', 'local_mcp', '开发者', '进阶',
    ],
  },
  {
    target: 'system_maintenance',
    group: 'advanced',
    label: '系统维护与迁移',
    description: '运行时组件与软件更新、SQLite 数据库健康巡检、语义检索索引重建与主设备迁移',
    keywords: [
      '运行时', '组件', '更新', '版本', '检查更新', '下载', 'runtime', 'update', 'updater', 'slim',
      '加速节点', '国内加速', '中国大陆', '镜像', '测速', 'mirror', 'cdn',
      '数据库', '健康', 'sqlite', 'wal', 'checkpoint', '完整性', '巡检', 'health', '备份',
      '语义', '检索', '向量', '索引', '重建', '搜索', 'semantic', 'vector', 'index', 'embedding',
      '迁移', '换机', '主设备', '导出', 'migration', 'transfer', 'device', '维护', '进阶',
    ],
  },
];

export function settingsGroupForTarget(target: SettingsTarget): SettingsGroup {
  return settingsTargets[target];
}

export function resolveSettingsSubTarget(target: SettingsTarget): SettingsTarget {
  switch (target) {
    case 'capture':
    case 'audio':
    case 'microphone':
    case 'meeting_dual_track':
    case 'voice':
      return 'audio';
    case 'screen':
    case 'perception':
    case 'watchlist':
      return 'screen';
    case 'phone':
      return 'phone';
    case 'import':
    case 'watched_folders':
      return 'import';
    case 'memory':
    case 'memory_switch':
    case 'retention':
    case 'backup':
      return 'retention';
    case 'model':
    case 'external_agents':
      return 'external_agents';
    case 'builtin_llm':
      return 'builtin_llm';
    case 'personal':
    case 'owner':
      return 'owner';
    case 'reminders':
    case 'briefings':
    case 'ergonomics':
    case 'app_update':
      return 'reminders';
    case 'appearance':
    case 'theme':
    case 'font_size':
    case 'onboarding':
      return 'theme';
    case 'advanced':
    case 'dev_integrations':
    case 'local_mcp':
    case 'telemetry':
    case 'methods':
      return 'dev_integrations';
    case 'system_maintenance':
    case 'runtime':
    case 'semantic':
    case 'migration':
      return 'system_maintenance';
    default:
      return target;
  }
}

export function settingsSubItemsForGroup(group: SettingsGroup): SettingsSubItem[] {
  return settingsSubItems.filter(item => item.group === group);
}

export function settingsSubItemForTarget(target: SettingsTarget): SettingsSubItem | undefined {
  const resolved = resolveSettingsSubTarget(target);
  return settingsSubItems.find(item => item.target === resolved);
}

export function searchSettingsItems(query: string): SettingsSubItem[] {
  const trimmed = query.trim().toLowerCase();
  if (!trimmed) return [...settingsSubItems];
  const tokens = trimmed.split(/\s+/).filter(Boolean);
  const scored: Array<{ item: SettingsSubItem; score: number; index: number }> = [];
  settingsSubItems.forEach((item, index) => {
    const groupTitle = settingsGroups[item.group].toLowerCase();
    const label = item.label.toLowerCase();
    const desc = item.description.toLowerCase();
    const kws = item.keywords.map(k => k.toLowerCase());
    const haystack = `${label} ${desc} ${groupTitle} ${kws.join(' ')}`;

    if (!tokens.every(tok => haystack.includes(tok))) return;

    let score = 0;
    for (const tok of tokens) {
      if (label === tok) score += 100;
      else if (label.startsWith(tok)) score += 60;
      else if (label.includes(tok)) score += 40;
      if (kws.some(k => k === tok)) score += 35;
      else if (kws.some(k => k.includes(tok))) score += 20;
      if (desc.includes(tok)) score += 10;
      if (groupTitle.includes(tok)) score += 5;
    }
    scored.push({ item, score, index });
  });
  return scored
    .sort((a, b) => b.score - a.score || a.index - b.index)
    .map(entry => entry.item);
}

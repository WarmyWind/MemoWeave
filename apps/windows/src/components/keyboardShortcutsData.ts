export interface ShortcutEntry {
  keys: string[];
  label: string;
  hint?: string;
}

export interface ShortcutGroup {
  id: 'global' | 'chat' | 'graph' | 'timeline';
  title: string;
  subtitle: string;
  items: ShortcutEntry[];
}

export const WORKBENCH_SHORTCUT_GROUPS: readonly ShortcutGroup[] = [
  {
    id: 'global',
    title: '全局工作台',
    subtitle: '任意页面随时响应',
    items: [
      { keys: ['Ctrl', 'K'], label: '全局命令面板与记忆搜索', hint: '搜记忆、历史对话、图谱实体与快捷指令' },
      { keys: ['Ctrl', 'N'], label: '新建干净对话', hint: '直接进入新会话并聚焦输入框' },
      { keys: ['Alt', '←'], label: '跨视图快速返回', hint: '一键回到原对话或上一视图（支持鼠标后退侧键）' },
      { keys: ['Ctrl', '/'], label: '打开 / 收起快捷键总览', hint: '非输入状态下也可直接按 ?' },
      { keys: ['Esc'], label: '逐层收起浮层或停止生成', hint: '优先关闭弹窗与抽屉，不误中断编辑' },
    ],
  },
  {
    id: 'chat',
    title: '对话与快捷输入',
    subtitle: '支持内置助手与外接代理',
    items: [
      { keys: ['/'], label: '唤出办公工作流模板', hint: '行首输入 / 选择今日复盘、决策对比等指令' },
      { keys: ['@'], label: '引用本地知识图谱实体', hint: '实时检索项目、人物、决策并锚定提问范围' },
      { keys: ['Enter'], label: '发送消息 / 确认补全', hint: 'Shift + Enter 插入换行' },
      { keys: ['↑'], label: '空输入框回填上一问', hint: '快速微调后重新发起查询' },
    ],
  },
  {
    id: 'graph',
    title: '记忆知识图谱',
    subtitle: '键盘漫游与聚焦展开',
    items: [
      { keys: ['双击'], label: '聚焦节点并展开关联', hint: '按需渐进探索，告别密集线团' },
      { keys: ['↑', '↓', '←', '→'], label: '在相邻节点间移动选中', hint: '配合 Enter 直接展开选中节点' },
      { keys: ['+', '-'], label: '放大 / 缩小图谱画布', hint: '按 0 或 F 一键居中适配视野' },
      { keys: ['Ctrl', 'Enter'], label: '保存节点详情编辑', hint: '右侧详情抽屉内快捷提交' },
    ],
  },
  {
    id: 'timeline',
    title: '时间线与速记',
    subtitle: '快速浏览与零延迟记录',
    items: [
      { keys: ['N'], label: '聚焦顶部速记输入框', hint: '支持 #标签 自动解析，回车即刻保存' },
      { keys: ['↑', '↓'], label: '上下切换工作记录', hint: '也支持 J / K 键盘单手浏览' },
      { keys: ['Enter'], label: '打开选中卡片详情', hint: '右侧阅读区同步展示完整内容' },
    ],
  },
];

export interface ShortcutKeyEventLike {
  key: string;
  code?: string;
  ctrlKey?: boolean;
  metaKey?: boolean;
  altKey?: boolean;
  shiftKey?: boolean;
  isComposing?: boolean;
  keyCode?: number;
  defaultPrevented?: boolean;
}

export interface EditableTargetLike {
  tagName?: string;
  isContentEditable?: boolean;
}

export function isEditableElement(el: EditableTargetLike | null | undefined): boolean {
  if (!el) return false;
  if (el.isContentEditable) return true;
  const tag = (el.tagName || '').toUpperCase();
  return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT';
}

/**
 * Pure shortcut trigger matcher for the Keyboard Shortcuts Overlay:
 * - `Ctrl+/` or `Cmd+/` toggles the overlay anywhere (respecting IME composition).
 * - `?` opens the overlay when focus is NOT in an editable field and no modal is open.
 */
export function resolveShortcutsOverlayAction(
  e: ShortcutKeyEventLike,
  activeTarget: EditableTargetLike | null | undefined,
  hasOpenModal: boolean,
): 'toggle' | 'open' | null {
  if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return null;

  if ((e.ctrlKey || e.metaKey) && !e.altKey) {
    if (e.key === '/' || e.code === 'Slash') {
      return 'toggle';
    }
    return null;
  }

  if (!e.ctrlKey && !e.metaKey && !e.altKey && (e.key === '?' || (e.key === '/' && e.shiftKey))) {
    if (hasOpenModal || isEditableElement(activeTarget)) return null;
    return 'open';
  }

  return null;
}

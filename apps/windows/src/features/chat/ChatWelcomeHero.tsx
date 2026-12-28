import { ArrowUpRight, CheckSquare, FileSpreadsheet, FolderKanban, Radio, Sparkles } from 'lucide-react';
import type { DynamicChatStarter } from './chatDynamicStarters';
import { WeaveLogo } from './WeaveLogo';

const STARTERS = [
  {
    q: '今天有哪些待办',
    desc: '核对个人待办与交办线索',
    icon: <CheckSquare size={15} strokeWidth={1.8} aria-hidden="true" />,
  },
  {
    q: '查看当前采集状态和有哪些可用麦克风',
    desc: '检查主动感知、窗口与手机同步',
    icon: <Radio size={15} strokeWidth={1.8} aria-hidden="true" />,
  },
  {
    q: '帮我做一份本周的工作汇报',
    desc: '汇总工作脉络并导出 Markdown 事实稿',
    icon: <FileSpreadsheet size={15} strokeWidth={1.8} aria-hidden="true" />,
  },
] as const;

function dynamicStarterIcon(kind: DynamicChatStarter['kind']) {
  switch (kind) {
    case 'todos':
      return <CheckSquare size={15} strokeWidth={1.8} aria-hidden="true" />;
    case 'project':
      return <FolderKanban size={15} strokeWidth={1.8} aria-hidden="true" />;
    default:
      return <Sparkles size={15} strokeWidth={1.8} aria-hidden="true" />;
  }
}

export function ChatWelcomeHero({
  title,
  subtitle,
}: {
  title: string;
  subtitle: string;
  onPickPrompt?: (prompt: string) => void;
}) {
  return (
    <div className="chat-welcome-hero">
      <div className="chat-start-badge" aria-hidden="true">
        <WeaveLogo size={24} />
      </div>
      <h2>{title}</h2>
      <p className="chat-start-sub">{subtitle}</p>
    </div>
  );
}

export function ChatStarterGrid({
  disabled = false,
  dynamicStarters,
  onPickPrompt,
  onStartFolderImport,
}: {
  disabled?: boolean;
  dynamicStarters?: readonly DynamicChatStarter[];
  onPickPrompt: (prompt: string) => void;
  onStartFolderImport?: () => void;
}) {
  const maxOtherSlots = onStartFolderImport ? 3 : 4;
  const dynamicSlice = (dynamicStarters ?? []).slice(0, maxOtherSlots);
  const hasDynamicTodos = dynamicSlice.some(s => s.kind === 'todos');
  const remainingSlots = Math.max(0, maxOtherSlots - dynamicSlice.length);
  const staticSlice = STARTERS
    .filter(item => !(hasDynamicTodos && item.q === '今天有哪些待办'))
    .slice(0, remainingSlots);

  return (
    <div className="chat-quick-prompts" role="group" aria-label="快捷指令">
      {onStartFolderImport && (
        <button
          type="button"
          disabled={disabled}
          data-testid="welcome-import-folder-btn"
          onClick={onStartFolderImport}
        >
          <span className="starter-card-head">
            <span className="starter-card-icon">
              <FolderKanban size={15} strokeWidth={1.8} aria-hidden="true" />
            </span>
            <strong>智能整理文件夹</strong>
            <ArrowUpRight size={13} strokeWidth={1.8} className="starter-card-arrow" aria-hidden="true" />
          </span>
          <span className="starter-card-desc">只读秒级体检目录，自动分层建图谱并归并跨目录项目</span>
        </button>
      )}
      {dynamicSlice.map(item => (
        <button
          type="button"
          key={item.id}
          disabled={disabled}
          data-testid={`welcome-dynamic-starter-${item.id}`}
          onClick={() => onPickPrompt(item.prompt)}
        >
          <span className="starter-card-head">
            <span className="starter-card-icon">{dynamicStarterIcon(item.kind)}</span>
            <strong>{item.title}</strong>
            <ArrowUpRight size={13} strokeWidth={1.8} className="starter-card-arrow" aria-hidden="true" />
          </span>
          <span className="starter-card-desc">{item.desc}</span>
        </button>
      ))}
      {staticSlice.map(item => (
        <button
          type="button"
          key={item.q}
          disabled={disabled}
          onClick={() => onPickPrompt(item.q)}
        >
          <span className="starter-card-head">
            <span className="starter-card-icon">{item.icon}</span>
            <strong>{item.q === '查看当前采集状态和有哪些可用麦克风' ? '查看采集状态' : item.q}</strong>
            <ArrowUpRight size={13} strokeWidth={1.8} className="starter-card-arrow" aria-hidden="true" />
          </span>
          <span className="starter-card-desc">{item.desc}</span>
        </button>
      ))}
      <div className="chat-welcome-shortcuts" aria-label="快捷操作提示">
        <span><kbd>Ctrl+K</kbd> 极速检索</span>
        <span><kbd>/</kbd> 办公模板</span>
        <span><kbd>@</kbd> 引用图谱实体</span>
        <span><kbd>Ctrl+/</kbd> 快捷键</span>
      </div>
    </div>
  );
}

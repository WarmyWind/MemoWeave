import { useState } from 'react';
import { Check, ChevronDown, Shield, ShieldAlert, ShieldCheck } from 'lucide-react';
import { toast } from 'sonner';
import type { BuiltinSession, CodexExecutionMode } from '../../bridge';
import { UiPopover } from '../../components/ui/Popover';

type AllMode = 'request_approval' | 'full_access' | 'read_only';

const modeMeta: Record<AllMode, { label: string; subtitle: string; danger?: boolean }> = {
  request_approval: {
    label: '逐次确认',
    subtitle: '写入文件或执行命令前先弹窗预览，经你批准后再执行',
  },
  full_access: {
    label: '完全访问',
    subtitle: '在授权工作目录内自动读写文件与执行命令，不再询问',
    danger: true,
  },
  read_only: {
    label: '仅只读问答',
    subtitle: '仅检索工作记忆并回答问题，不修改文件或运行命令',
  },
};

const builtinOrder: AllMode[] = ['request_approval', 'full_access'];
const codexOrder: AllMode[] = ['request_approval', 'full_access', 'read_only'];

export function ExecutionPermissions({
  mode,
  disabled,
  allowReadOnly,
  onChange,
}: {
  mode: BuiltinSession['mode'] | CodexExecutionMode | null;
  disabled?: boolean;
  allowReadOnly?: boolean;
  onChange?: (mode: AllMode) => void;
}) {
  const [open, setOpen] = useState(false);
  const unsupported = mode === null;
  const isDisabled = Boolean(disabled || unsupported);
  const legacy = mode === 'auto_approve';
  const order = allowReadOnly ? codexOrder : builtinOrder;
  const currentMeta = !unsupported && !legacy ? modeMeta[mode] : null;
  const currentLabel = unsupported
    ? '仅只读问答'
    : legacy
      ? '请选择权限'
      : currentMeta!.label;

  return (
    <div className="execution-permissions">
      <UiPopover
        open={!isDisabled && open}
        onOpenChange={next => {
          if (isDisabled) {
            if (next) {
              toast.info('未配置模型，本机指令可直接用；连接模型后可改权限');
            }
            setOpen(false);
            return;
          }
          setOpen(next);
        }}
        side="top"
        align="start"
        sideOffset={6}
        ariaLabel="会话执行权限"
        className="permission-menu-popover"
        trigger={
          <button
            type="button"
            className={`permission-trigger${currentMeta?.danger ? ' is-danger' : ''}`}
            aria-disabled={isDisabled}
            aria-label={`会话执行权限：${currentLabel}`}
            title={currentMeta?.subtitle || '控制代理读写文件和执行命令的权限'}
          >
            {currentMeta?.danger
              ? <ShieldAlert size={13} strokeWidth={1.8} aria-hidden="true" />
              : mode === 'read_only' || unsupported
                ? <Shield size={13} strokeWidth={1.8} aria-hidden="true" />
                : <ShieldCheck size={13} strokeWidth={1.8} aria-hidden="true" />}
            <span>{currentLabel}</span>
            <ChevronDown size={12} strokeWidth={1.8} aria-hidden="true" />
          </button>
        }
      >
        <div className="permission-menu-head">会话执行权限</div>
        <div className="permission-menu-list" role="menu">
          {order.map(value => {
            const item = modeMeta[value];
            const selected = mode === value;
            return (
              <button
                key={value}
                type="button"
                role="menuitemradio"
                aria-checked={selected}
                className={`permission-menu-item${selected ? ' is-selected' : ''}${item.danger ? ' is-danger' : ''}`}
                onClick={() => {
                  setOpen(false);
                  if (value !== mode) onChange?.(value);
                }}
              >
                <div className="permission-menu-text">
                  <strong>{item.label}</strong>
                  <small>{item.subtitle}</small>
                </div>
                {selected && <Check size={14} strokeWidth={2} className="permission-menu-check" aria-hidden="true" />}
              </button>
            );
          })}
        </div>
      </UiPopover>
    </div>
  );
}

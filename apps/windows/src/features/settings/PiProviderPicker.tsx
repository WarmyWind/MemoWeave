import { useMemo, useState } from 'react';
import { Check, ChevronDown, Eye, Search, Sparkles } from 'lucide-react';
import { UiPopover } from '../../components/ui/Popover';
import {
  formatContextWindow,
  groupProviders,
  providerAuthBadges,
  type PiModelEntry,
  type PiProviderEntry,
  type ProviderCredentialStatus,
} from './piContracts';

export function formatProviderPickerSubId(provider: PiProviderEntry | null): string {
  if (!provider) return '';
  // Never expose raw snake_case or custom internal slugs (e.g. openai_compatible, anthropic_messages)
  if (!provider.official || provider.id.includes('_')) return '';
  if (provider.id.trim().toLowerCase() === provider.name.trim().toLowerCase()) return '';
  return provider.id;
}

export function PiProviderPicker({
  providers,
  value,
  disabled,
  loading,
  credentials,
  onSelect,
}: {
  providers: PiProviderEntry[];
  value: string;
  disabled?: boolean;
  loading?: boolean;
  credentials?: Record<string, ProviderCredentialStatus>;
  onSelect: (provider: PiProviderEntry) => void;
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const current = useMemo(
    () => providers.find(p => p.id === value) ?? null,
    [providers, value]
  );
  const groups = useMemo(() => groupProviders(providers, query), [providers, query]);

  const hasSaved = (id: string) => {
    const c = credentials?.[id];
    return !!(c && (c.has_oauth_credentials || c.has_api_key || c.has_aws_access_key || c.has_aws_bearer_token));
  };

  return (
    <UiPopover
      open={open}
      onOpenChange={next => {
        setOpen(next);
        if (!next) setQuery('');
      }}
      ariaLabel="选择模型提供方"
      className="llm-picker-popover"
      trigger={
        <button
          type="button"
          className="llm-picker-trigger"
          aria-label="LLM提供方"
          disabled={disabled}
        >
          <span className="llm-picker-trigger-main">
            <strong>{current ? current.name : value || '选择提供方'}</strong>
            {(() => {
              const subId = formatProviderPickerSubId(current);
              if (subId) return <span className="llm-picker-id">{subId}</span>;
              if (!current && loading) return <span className="llm-picker-id">加载中…</span>;
              return null;
            })()}
          </span>
          <span className="llm-picker-trigger-right">
            {current && providerAuthBadges(current).map(b => (
              <span key={b} className="llm-badge" data-kind={b.toLowerCase()}>{b}</span>
            ))}
            <ChevronDown size={15} aria-hidden="true" />
          </span>
        </button>
      }
    >
      <div className="llm-picker-search">
        <Search size={14} aria-hidden="true" />
        <input
          autoFocus
          value={query}
          placeholder="搜索 46 个提供方（如 google、anthropic、deepseek）…"
          aria-label="搜索提供方"
          onChange={e => setQuery(e.target.value)}
        />
      </div>
      <div className="llm-picker-list" role="listbox" aria-label="模型提供方列表">
        {groups.length === 0 && (
          <div className="llm-picker-empty">未找到匹配的提供方</div>
        )}
        {groups.map(group => (
          <div key={group.key} className="llm-picker-group">
            <div className="llm-picker-group-label">{group.label}</div>
            {group.items.map(p => {
              const selected = p.id === value;
              const saved = hasSaved(p.id);
              return (
                <button
                  key={`${group.key}-${p.id}`}
                  type="button"
                  role="option"
                  aria-selected={selected}
                  className="llm-picker-item"
                  data-selected={selected ? 'true' : undefined}
                  onClick={() => {
                    onSelect(p);
                    setOpen(false);
                    setQuery('');
                  }}
                >
                  <span className="llm-picker-item-text">
                    <span className="llm-picker-item-name">
                      {p.name}
                      {saved && <span className="llm-dot-saved" title="已保存凭据" />}
                    </span>
                    {formatProviderPickerSubId(p) && (
                      <span className="llm-picker-id">{formatProviderPickerSubId(p)}</span>
                    )}
                  </span>
                  <span className="llm-picker-item-meta">
                    {providerAuthBadges(p).map(b => (
                      <span key={b} className="llm-badge" data-kind={b.toLowerCase()}>{b}</span>
                    ))}
                    {selected && <Check size={14} aria-hidden="true" />}
                  </span>
                </button>
              );
            })}
          </div>
        ))}
      </div>
    </UiPopover>
  );
}

export function PiModelPicker({
  models,
  value,
  disabled,
  placeholder,
  onChange,
}: {
  models: PiModelEntry[];
  value: string;
  disabled?: boolean;
  placeholder?: string;
  onChange: (modelId: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    const list = q
      ? models.filter(
          m => m.id.toLowerCase().includes(q) || m.name.toLowerCase().includes(q)
        )
      : models;
    return list.slice(0, 120);
  }, [models, query]);

  const current = useMemo(
    () => models.find(m => m.id === value || `chat:${m.id}` === value) ?? null,
    [models, value]
  );

  return (
    <div className="llm-model-field">
      <div className="llm-model-input-row">
        <input
          aria-label="LLM模型ID"
          value={value}
          disabled={disabled}
          placeholder={placeholder || '例如 gemini-4-neon、claude-sonnet-4-5、deepseek-chat'}
          spellCheck={false}
          autoComplete="off"
          onChange={e => onChange(e.target.value)}
        />
        {models.length > 0 && (
          <UiPopover
            open={open}
            onOpenChange={next => {
              setOpen(next);
              if (!next) setQuery('');
            }}
            align="end"
            ariaLabel="从目录选择模型"
            className="llm-picker-popover llm-model-popover"
            trigger={
              <button
                type="button"
                className="btn-secondary llm-model-browse-btn"
                disabled={disabled}
                aria-label="浏览模型目录"
              >
                目录 ({models.length})
                <ChevronDown size={14} aria-hidden="true" />
              </button>
            }
          >
            <div className="llm-picker-search">
              <Search size={14} aria-hidden="true" />
              <input
                autoFocus
                value={query}
                placeholder="搜索模型名称或 ID（支持手动输入任意 ID）…"
                aria-label="搜索模型"
                onChange={e => setQuery(e.target.value)}
              />
            </div>
            <div className="llm-picker-list" role="listbox" aria-label="模型列表">
              {filtered.length === 0 && (
                <div className="llm-picker-empty">未找到匹配模型，可直接在输入框填写 ID</div>
              )}
              {filtered.map(m => {
                const selected = m.id === value || `chat:${m.id}` === value;
                const ctx = formatContextWindow(m.contextWindow);
                const img = !!(m.supportsImage || m.input?.includes('image'));
                return (
                  <button
                    key={m.id}
                    type="button"
                    role="option"
                    aria-selected={selected}
                    className="llm-picker-item"
                    data-selected={selected ? 'true' : undefined}
                    onClick={() => {
                      onChange(m.id);
                      setOpen(false);
                      setQuery('');
                    }}
                  >
                    <span className="llm-picker-item-text">
                      <span className="llm-picker-item-name">{m.name || m.id}</span>
                      <span className="llm-picker-id">{m.id}</span>
                    </span>
                    <span className="llm-picker-item-meta">
                      {img && (
                        <span className="llm-badge" data-kind="vision" title="支持图像输入">
                          <Eye size={11} aria-hidden="true" />识图
                        </span>
                      )}
                      {m.reasoning && (
                        <span className="llm-badge" data-kind="reasoning" title="支持推理思考">
                          <Sparkles size={11} aria-hidden="true" />推理
                        </span>
                      )}
                      {ctx && <span className="llm-badge" data-kind="ctx">{ctx}</span>}
                      {selected && <Check size={14} aria-hidden="true" />}
                    </span>
                  </button>
                );
              })}
            </div>
          </UiPopover>
        )}
      </div>
      {current && (
        <div className="llm-model-caps">
          {(current.supportsImage || current.input?.includes('image')) ? (
            <span className="llm-badge" data-kind="vision"><Eye size={11} aria-hidden="true" />支持识图</span>
          ) : (
            <span className="llm-badge" data-kind="ctx">纯文本</span>
          )}
          {current.reasoning && <span className="llm-badge" data-kind="reasoning"><Sparkles size={11} aria-hidden="true" />推理模型</span>}
          {formatContextWindow(current.contextWindow) && (
            <span className="llm-badge" data-kind="ctx">上下文 {formatContextWindow(current.contextWindow)}</span>
          )}
          <span className="llm-model-api">{current.api}</span>
        </div>
      )}
    </div>
  );
}

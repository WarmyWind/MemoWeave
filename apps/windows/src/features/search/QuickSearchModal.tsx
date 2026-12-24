import { useEffect, useMemo, useRef, useState } from 'react';
import { X } from 'lucide-react';
import { request, type QuickSearchEvidence, type QuickSearchResults } from '../../bridge';
import {
  buildAskPromptForEntity,
  buildAskPromptForEvent,
  buildAskPromptForEvidence,
  buildAskPromptForFact,
  buildAskPromptForTask,
  countQuickSearchFilters,
  filterQuickSearchResults,
  QUICK_SEARCH_FILTERS,
  type QuickSearchSourceFilter,
} from './quickSearchHelpers';
import './search.css';

type Props = {
  open: boolean;
  memoryReady: boolean;
  onClose: () => void;
  onOpenMemorySettings: () => void;
  onOpenTask: (id: string) => void;
  onOpenEvent: (id: string) => void;
  onOpenGraph: () => void;
  onOpenGraphNode?: (nodeId: string) => void;
  onAskChat: (prompt: string) => void;
};

const entityKindLabels: Record<string, string> = {
  project: '项目',
  person: '人物',
  topic: '主题',
  decision: '决策',
  note: '笔记',
  event: '事件',
  task: '任务',
  document: '文档',
};

function cleanSnippet(raw: string): string {
  return raw
    .replace(/^#{1,6}\s+/gm, '')
    .replace(/^\s*[-*+]\s+\[[ xX]\]\s+/gm, '☐ ')
    .replace(/^\s*[-*+]\s+/gm, '• ')
    .replace(/\*\*(.*?)\*\*/g, '$1')
    .replace(/`([^`]+)`/g, '$1')
    .replace(/\n+/g, ' ')
    .replace(/\s{2,}/g, ' ')
    .replace(/^\d{1,3}-\d{2}-\d{2}\s*/, '')
    .replace(/^[·•\s—\-:：,，.。;；]+/, '')
    .trim();
}

function HighlightedText({ text, query }: { text: string; query: string }) {
  const cleaned = cleanSnippet(text);
  const trimmed = query.trim();
  if (!trimmed) return <>{cleaned}</>;
  const lower = cleaned.toLowerCase();
  const needle = trimmed.toLowerCase();
  const parts: Array<{ value: string; hit: boolean }> = [];
  let cursor = 0;
  while (cursor < cleaned.length) {
    const idx = lower.indexOf(needle, cursor);
    if (idx === -1) {
      parts.push({ value: cleaned.slice(cursor), hit: false });
      break;
    }
    if (idx > cursor) parts.push({ value: cleaned.slice(cursor, idx), hit: false });
    parts.push({ value: cleaned.slice(idx, idx + trimmed.length), hit: true });
    cursor = idx + trimmed.length;
  }
  return (
    <>
      {parts.map((part, index) =>
        part.hit ? <mark key={index}>{part.value}</mark> : <span key={index}>{part.value}</span>,
      )}
    </>
  );
}

export function QuickSearchModal({
  open,
  memoryReady,
  onClose,
  onOpenMemorySettings,
  onOpenTask,
  onOpenEvent,
  onOpenGraph,
  onOpenGraphNode,
  onAskChat,
}: Props) {
  const [query, setQuery] = useState('');
  const [sourceFilter, setSourceFilter] = useState<QuickSearchSourceFilter>('all');
  const [results, setResults] = useState<QuickSearchResults | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [activeIndex, setActiveIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const generation = useRef(0);
  const pointerPos = useRef<{ x: number; y: number } | null>(null);

  function activateByPointer(idx: number, clientX: number, clientY: number) {
    if (idx < 0) return;
    const prev = pointerPos.current;
    if (prev && Math.abs(prev.x - clientX) < 3 && Math.abs(prev.y - clientY) < 3) return;
    pointerPos.current = { x: clientX, y: clientY };
    setActiveIndex(idx);
  }

  function askPrompt(prompt: string) {
    onAskChat(prompt);
    onClose();
  }

  function askWithEvidence(item: QuickSearchEvidence) {
    askPrompt(buildAskPromptForEvidence(item));
  }

  const filtered = useMemo(
    () => filterQuickSearchResults(results, sourceFilter),
    [results, sourceFilter],
  );
  const filterCounts = useMemo(
    () => countQuickSearchFilters(results),
    [results],
  );

  const entries = useMemo(() => {
    if (!results) return [];
    const list: Array<{ key: string; activate: () => void; ask: () => void }> = [];
    filtered.entities.forEach(entity => {
      list.push({
        key: `entity:${entity.node_id}`,
        activate: () => {
          if (onOpenGraphNode) onOpenGraphNode(entity.node_id);
          else onOpenGraph();
          onClose();
        },
        ask: () => askPrompt(buildAskPromptForEntity(entity)),
      });
    });
    filtered.tasks.forEach(task => {
      list.push({
        key: `task:${task.id}`,
        activate: () => {
          onOpenTask(task.id);
          onClose();
        },
        ask: () => askPrompt(buildAskPromptForTask(task)),
      });
    });
    filtered.events.forEach(ev => {
      list.push({
        key: `event:${ev.id}`,
        activate: () => {
          onOpenEvent(ev.id);
          onClose();
        },
        ask: () => askPrompt(buildAskPromptForEvent(ev)),
      });
    });
    filtered.facts.forEach(fact => {
      list.push({
        key: `fact:${fact.id}`,
        activate: () => {
          onOpenGraph();
          onClose();
        },
        ask: () => askPrompt(buildAskPromptForFact(fact)),
      });
    });
    filtered.evidence.forEach((ev, index) => {
      list.push({
        key: `ev:${ev.source.stream_id}-${ev.source.sequence}-${index}`,
        activate: () => {
          if (ev.event_id) {
            onOpenEvent(ev.event_id);
            onClose();
          } else {
            askWithEvidence(ev);
          }
        },
        ask: () => askWithEvidence(ev),
      });
    });
    return list;
  }, [results, filtered, onOpenTask, onOpenEvent, onOpenGraph, onOpenGraphNode, onAskChat, onClose]);

  const entryIndex = useMemo(() => {
    const map = new Map<string, number>();
    entries.forEach((entry, idx) => map.set(entry.key, idx));
    return map;
  }, [entries]);

  useEffect(() => {
    setActiveIndex(0);
  }, [results, sourceFilter, open]);

  useEffect(() => {
    if (!open) {
      generation.current++;
      setQuery('');
      setSourceFilter('all');
      setResults(null);
      setError('');
      setLoading(false);
      setActiveIndex(0);
      return;
    }
    setError('');
    setQuery('');
    setSourceFilter('all');
    setResults(null);
    const id = requestAnimationFrame(() => {
      inputRef.current?.focus();
    });
    return () => cancelAnimationFrame(id);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    function onKey(event: KeyboardEvent) {
      if (event.key === 'Escape') {
        event.preventDefault();
        onClose();
        return;
      }
      if (!entries.length) return;
      if (event.key === 'ArrowDown') {
        event.preventDefault();
        setActiveIndex(i => {
          const next = (i + 1) % entries.length;
          bodyRef.current?.querySelector<HTMLElement>(`[data-search-index="${next}"]`)?.scrollIntoView({ block: 'nearest' });
          return next;
        });
      } else if (event.key === 'ArrowUp') {
        event.preventDefault();
        setActiveIndex(i => {
          const next = (i - 1 + entries.length) % entries.length;
          bodyRef.current?.querySelector<HTMLElement>(`[data-search-index="${next}"]`)?.scrollIntoView({ block: 'nearest' });
          return next;
        });
      } else if (event.key === 'Enter' && !event.isComposing && !loading) {
        const activeEl = document.activeElement;
        if (activeEl instanceof HTMLButtonElement) return;
        event.preventDefault();
        const item = entries[Math.min(activeIndex, entries.length - 1)];
        if (event.shiftKey && item?.ask) item.ask();
        else item?.activate();
      }
    }
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, onClose, entries, activeIndex, loading]);

  useEffect(() => {
    if (!open || !memoryReady) {
      setResults(null);
      setLoading(false);
      return;
    }
    const trimmed = query.trim();
    if (!trimmed) {
      generation.current++;
      setResults(null);
      setError('');
      setLoading(false);
      return;
    }
    const ticket = ++generation.current;
    setLoading(true);
    setError('');
    const timer = window.setTimeout(() => {
      void request({ kind: 'quick_search', query: trimmed, limit: 15 })
        .then(view => {
          if (ticket !== generation.current) return;
          if (view.kind !== 'quick_search_results') throw Error('搜索返回格式无法核对。');
          setResults(view.results);
          setError('');
        })
        .catch(failure => {
          if (ticket !== generation.current) return;
          setResults(null);
          setError((failure as Error).message);
        })
        .finally(() => {
          if (ticket === generation.current) setLoading(false);
        });
    }, 200);
    return () => {
      window.clearTimeout(timer);
    };
  }, [open, query, memoryReady]);

  if (!open) return null;

  const entities = filtered.entities;
  const totalHits = filterCounts.all;
  const shownHits = filtered.total;

  return (
    <div
      className="quick-search-backdrop"
      role="presentation"
      onMouseDown={event => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div className="quick-search-modal" role="dialog" aria-modal="true" aria-label="搜索本地工作记忆">
        <div className="quick-search-header">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
            <circle cx="11" cy="11" r="7" />
            <path d="m20 20-3.5-3.5" />
          </svg>
          <input
            ref={inputRef}
            type="search"
            aria-label="搜索关键词"
            placeholder={memoryReady ? '搜索记忆、人名、项目或文档…' : '开启工作记忆后可快速检索本地资料'}
            value={query}
            onChange={event => setQuery(event.target.value)}
            disabled={!memoryReady}
          />
          <button type="button" className="quick-search-close-btn" aria-label="关闭搜索" title="关闭 (Esc)" onClick={onClose}>
            <X size={15} strokeWidth={1.8} aria-hidden="true" />
          </button>
        </div>
        <div className="quick-search-meta">
          <span>
            {!memoryReady
              ? '长期工作记忆未开启'
              : loading
                ? `正在检索「${query.trim()}」…`
                : results
                  ? sourceFilter === 'all'
                    ? `${totalHits} 条结果`
                    : `当前筛选 ${shownHits} / ${totalHits} 条`
                  : '本地即时检索'}
          </span>
          <span className="quick-search-meta-actions">
            {memoryReady && results && !results.semantic_used && !results.semantic_available && (
              <button
                type="button"
                className="quick-search-meta-action"
                onClick={() => {
                  onClose();
                  onOpenMemorySettings();
                }}
              >
                开启语义检索
              </button>
            )}
          </span>
        </div>
        {memoryReady && (
          <div className="quick-search-filters" data-testid="quick-search-filter-chips" role="tablist" aria-label="检索来源类型筛选">
            {QUICK_SEARCH_FILTERS.map((f, idx) => {
              const count = results && !f.crossCutting ? filterCounts[f.id] : null;
              const active = sourceFilter === f.id;
              const prev = idx > 0 ? QUICK_SEARCH_FILTERS[idx - 1] : null;
              const showDivider = Boolean(f.crossCutting && prev && !prev.crossCutting);
              return (
                <span key={f.id} className="quick-search-filter-item">
                  {showDivider && <span className="quick-search-filter-divider" aria-hidden="true" />}
                  <button
                    type="button"
                    role="tab"
                    aria-selected={active}
                    aria-pressed={active}
                    className={`quick-search-filter-chip${active ? ' is-active' : ''}${f.crossCutting ? ' is-source-filter' : ''}`}
                    onClick={() => setSourceFilter(f.id)}
                  >
                    <span>{f.label}</span>
                    {count !== null && <span className="quick-search-filter-count">{count}</span>}
                  </button>
                </span>
              );
            })}
          </div>
        )}
        <div className="quick-search-body" ref={bodyRef}>
          {!memoryReady ? (
            <div className="quick-search-empty">
              <p>请先在「设置 → 记忆与资料」开启工作记忆，才能搜索已读取的工作资料与待办。</p>
              <button
                type="button"
                onClick={() => {
                  onClose();
                  onOpenMemorySettings();
                }}
              >
                前往记忆设置
              </button>
            </div>
          ) : error ? (
            <p className="error" role="alert">
              {error}
            </p>
          ) : !query.trim() ? (
            <div className="quick-search-empty">
              <p>直接输入文档关键词、报价金额、项目名称或待办关键词，秒级定位原话与记录。</p>
            </div>
          ) : loading && !results ? (
            <div className="quick-search-loading-bar" role="status" aria-label="正在检索">
              <div className="quick-search-skeleton" />
              <div className="quick-search-skeleton" />
            </div>
          ) : results && totalHits === 0 ? (
            <div className="quick-search-empty">
              <p>没有匹配结果 — 未找到与「{results.query}」相关的工作记录，可换用更简短的关键词或确认资料已导入。</p>
            </div>
          ) : results && shownHits === 0 ? (
            <div className="quick-search-empty">
              <p>当前来源筛选下暂无匹配项，可切回「全部」查看全部 {totalHits} 条结果。</p>
              <button type="button" onClick={() => setSourceFilter('all')}>查看全部结果</button>
            </div>
          ) : results ? (
            <>
              {!!entities.length && (
                <section className="quick-search-group" aria-label="知识图谱实体">
                  <h3>知识图谱实体 ({entities.length})</h3>
                  <ul>
                    {entities.map(entity => {
                      const idx = entryIndex.get(`entity:${entity.node_id}`) ?? -1;
                      const isActive = idx === activeIndex;
                      return (
                        <li key={entity.node_id}>
                          <button
                            type="button"
                            data-search-index={idx}
                            aria-selected={isActive}
                            className={`quick-search-item${isActive ? ' active' : ''}`}
                            onMouseMove={e => activateByPointer(idx, e.clientX, e.clientY)}
                            onClick={() => {
                              if (onOpenGraphNode) onOpenGraphNode(entity.node_id);
                              else onOpenGraph();
                              onClose();
                            }}
                          >
                            <div className="quick-search-item-head">
                              <strong>
                                <HighlightedText text={entity.label} query={results.query} />
                              </strong>
                              <span className="quick-search-badges">
                                <span className="quick-search-kind-pill" data-kind={entity.kind}>
                                  {entityKindLabels[entity.kind] || entity.kind}
                                </span>
                                {entity.archived && <span className="quick-search-badge">已归档</span>}
                              </span>
                            </div>
                            {(entity.summary || entity.aliases.length > 0 || entity.tags.length > 0) && (
                              <p className="quick-search-snippet">
                                <HighlightedText
                                  text={[
                                    entity.summary,
                                    entity.aliases.length ? `别名：${entity.aliases.join('、')}` : '',
                                    entity.tags.length ? entity.tags.map(t => `#${t}`).join(' ') : '',
                                  ]
                                    .filter(Boolean)
                                    .join(' · ')}
                                  query={results.query}
                                />
                              </p>
                            )}
                          </button>
                        </li>
                      );
                    })}
                  </ul>
                </section>
              )}
              {!!filtered.tasks.length && (
                <section className="quick-search-group" aria-label="相关待办">
                  <h3>相关待办 ({filtered.tasks.length})</h3>
                  <ul>
                    {filtered.tasks.map(task => {
                      const idx = entryIndex.get(`task:${task.id}`) ?? -1;
                      const isActive = idx === activeIndex;
                      return (
                        <li key={task.id}>
                          <button
                            type="button"
                            data-search-index={idx}
                            aria-selected={isActive}
                            className={`quick-search-item${isActive ? ' active' : ''}`}
                            onMouseMove={e => activateByPointer(idx, e.clientX, e.clientY)}
                            onClick={() => {
                              onOpenTask(task.id);
                              onClose();
                            }}
                          >
                            <div className="quick-search-item-head">
                              <strong><HighlightedText text={task.title} query={results.query} /></strong>
                              <span className="quick-search-badge">{task.state}</span>
                            </div>
                            {task.due_original && <span className="muted">期限：{task.due_original}</span>}
                          </button>
                        </li>
                      );
                    })}
                  </ul>
                </section>
              )}
              {!!filtered.events.length && (
                <section className="quick-search-group" aria-label="工作记录">
                  <h3>工作记录 ({filtered.events.length})</h3>
                  <ul>
                    {filtered.events.map(ev => {
                      const idx = entryIndex.get(`event:${ev.id}`) ?? -1;
                      const isActive = idx === activeIndex;
                      return (
                        <li key={ev.id}>
                          <button
                            type="button"
                            data-search-index={idx}
                            aria-selected={isActive}
                            className={`quick-search-item${isActive ? ' active' : ''}`}
                            onMouseMove={e => activateByPointer(idx, e.clientX, e.clientY)}
                            onClick={() => {
                              onOpenEvent(ev.id);
                              onClose();
                            }}
                          >
                            <div className="quick-search-item-head">
                              <strong><HighlightedText text={ev.title} query={results.query} /></strong>
                              {ev.occurred_at && (
                                <span className="muted">
                                  {new Date(ev.occurred_at).toLocaleString('zh-CN', { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' })}
                                </span>
                              )}
                            </div>
                            {ev.detail && <p className="quick-search-snippet"><HighlightedText text={ev.detail} query={results.query} /></p>}
                          </button>
                        </li>
                      );
                    })}
                  </ul>
                </section>
              )}
              {!!filtered.facts.length && (
                <section className="quick-search-group" aria-label="记忆事实">
                  <h3>记忆事实 ({filtered.facts.length})</h3>
                  <ul>
                    {filtered.facts.map(fact => {
                      const idx = entryIndex.get(`fact:${fact.id}`) ?? -1;
                      const isActive = idx === activeIndex;
                      return (
                        <li key={fact.id}>
                          <button
                            type="button"
                            data-search-index={idx}
                            aria-selected={isActive}
                            className={`quick-search-item${isActive ? ' active' : ''}`}
                            onMouseMove={e => activateByPointer(idx, e.clientX, e.clientY)}
                            onClick={() => {
                              onOpenGraph();
                              onClose();
                            }}
                          >
                            <div className="quick-search-item-head">
                              <strong>{fact.predicate}</strong>
                              <span className="quick-search-badge">
                                {fact.state === 'user_confirmed' ? '已核对' : fact.state === 'conflict' ? '有冲突' : '候选'}
                              </span>
                            </div>
                            {fact.summary && <p className="quick-search-snippet">{fact.summary}</p>}
                          </button>
                        </li>
                      );
                    })}
                  </ul>
                </section>
              )}
              {!!filtered.evidence.length && (
                <section className="quick-search-group" aria-label="原文证据">
                  <h3>原文证据 ({filtered.evidence.length})</h3>
                  <ul>
                    {filtered.evidence.map((ev, index) => {
                      const key = `ev:${ev.source.stream_id}-${ev.source.sequence}-${index}`;
                      const idx = entryIndex.get(key) ?? -1;
                      const isActive = idx === activeIndex;
                      return (
                        <li
                          key={`${ev.source.stream_id}-${ev.source.sequence}-${index}`}
                          data-search-index={idx}
                          aria-selected={isActive}
                          className={`quick-search-item${isActive ? ' active' : ''}`}
                          onMouseMove={e => activateByPointer(idx, e.clientX, e.clientY)}
                        >
                          <div className="quick-search-item-head">
                            <strong><HighlightedText text={ev.source_label} query={results.query} /></strong>
                          </div>
                          <p className="quick-search-snippet">
                            <HighlightedText text={ev.exact_text} query={results.query} />
                          </p>
                          <div className="quick-search-item-actions">
                            {ev.event_id && (
                              <button
                                type="button"
                                onClick={() => {
                                  onOpenEvent(ev.event_id!);
                                  onClose();
                                }}
                              >
                                定位到时间线
                              </button>
                            )}
                            <button type="button" onClick={() => askWithEvidence(ev)}>
                              带着这段去对话
                            </button>
                          </div>
                        </li>
                      );
                    })}
                  </ul>
                </section>
              )}
            </>
          ) : null}
        </div>
        <div className="quick-search-footer" aria-hidden="true">
          <span>↑↓ 选择</span>
          <span>↵ 打开</span>
          <span>Shift+↵ 带入对话</span>
          <span>Esc 关闭</span>
        </div>
      </div>
    </div>
  );
}

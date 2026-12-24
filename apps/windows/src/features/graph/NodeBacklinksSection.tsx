import { useCallback, useEffect, useState } from 'react';
import { ArrowUpRight, ChevronDown, ChevronRight, Link2, Sparkles } from 'lucide-react';
import { toast } from 'sonner';
import {
  kbGetNodeBacklinks,
  kbLinkMention,
  type KbBacklinkItem,
  type KbUnlinkedMentionItem,
} from '../../bridge';

export interface NodeBacklinksData {
  backlinks: KbBacklinkItem[];
  unlinked_mentions: KbUnlinkedMentionItem[];
}

export interface NodeBacklinksSectionProps {
  nodeId: string;
  epochKey: string;
  excludePeerIds?: ReadonlySet<string>;
  onSelectPeer: (nodeId: string) => void;
  onEvent: (eventId: string) => void;
  onMutated: () => void;
  initialData?: NodeBacklinksData | null;
}

export function NodeBacklinksSection({
  nodeId,
  epochKey,
  excludePeerIds,
  onSelectPeer,
  onEvent,
  onMutated,
  initialData = null,
}: NodeBacklinksSectionProps) {
  const [backlinks, setBacklinks] = useState<KbBacklinkItem[]>(initialData?.backlinks ?? []);
  const [unlinked, setUnlinked] = useState<KbUnlinkedMentionItem[]>(initialData?.unlinked_mentions ?? []);
  const [loading, setLoading] = useState(!initialData);
  const [linkingKey, setLinkingKey] = useState<string | null>(null);
  const [backlinksOpen, setBacklinksOpen] = useState(true);
  const [unlinkedOpen, setUnlinkedOpen] = useState(true);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const res = await kbGetNodeBacklinks(nodeId);
      setBacklinks(res.backlinks);
      setUnlinked(res.unlinked_mentions);
    } catch {
      // Non-fatal: keep previous data or empty gracefully
    } finally {
      setLoading(false);
    }
  }, [nodeId]);

  useEffect(() => {
    if (initialData) {
      setBacklinks(initialData.backlinks);
      setUnlinked(initialData.unlinked_mentions);
      setLoading(false);
      return;
    }
    let alive = true;
    setLoading(true);
    kbGetNodeBacklinks(nodeId)
      .then(res => {
        if (!alive) return;
        setBacklinks(res.backlinks);
        setUnlinked(res.unlinked_mentions);
      })
      .catch(() => {
        if (!alive) return;
        setBacklinks([]);
        setUnlinked([]);
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [nodeId, epochKey, initialData]);

  async function handleLinkMention(item: KbUnlinkedMentionItem) {
    const key = `${item.target_kind}:${item.target_id}`;
    if (linkingKey) return;
    setLinkingKey(key);
    try {
      await kbLinkMention({
        node_id: nodeId,
        target_kind: item.target_kind,
        target_id: item.target_id,
        relation: 'mentioned_in',
      });
      toast.success('已建立关联，可按 Ctrl+Z 撤销');
      onMutated();
      await load();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '建立关联失败');
    } finally {
      setLinkingKey(null);
    }
  }

  const dedupedBacklinks = excludePeerIds?.size
    ? backlinks.filter(item => item.source_kind === 'timeline' || !excludePeerIds.has(item.id))
    : backlinks;
  const hideRedundantBacklinks = Boolean(excludePeerIds?.size && backlinks.length > 0 && dedupedBacklinks.length === 0);

  return (
    <div className="kb-backlinks-wrap" data-testid="node-backlinks-container">
      {!hideRedundantBacklinks && (
        <section className="kb-backlinks-section" data-testid="node-backlinks-section">
          <button
            type="button"
            className="kb-backlinks-toggle"
            aria-expanded={backlinksOpen}
            onClick={() => setBacklinksOpen(v => !v)}
          >
            <span className="kb-backlinks-toggle-left">
              {backlinksOpen ? <ChevronDown size={13} aria-hidden="true" /> : <ChevronRight size={13} aria-hidden="true" />}
              <span>反向引用 ({dedupedBacklinks.length})</span>
            </span>
            {loading && <span className="kb-backlinks-hint">扫描中…</span>}
          </button>

          {backlinksOpen && (
            dedupedBacklinks.length === 0 ? (
              <p className="muted kb-backlinks-empty">暂无其他节点或时间线记录反向引用此节点。</p>
            ) : (
              <ul className="kb-backlinks-list">
                {dedupedBacklinks.map(item => (
                  <li key={`${item.source_kind}:${item.id}:${item.relation_label}`} className="kb-backlink-card">
                    <button
                      type="button"
                      className="kb-backlink-jump"
                      onClick={() => {
                        if (item.source_kind === 'timeline') onEvent(item.id);
                        else onSelectPeer(item.id);
                      }}
                    >
                      <div className="kb-backlink-head">
                        <strong title={item.title}>{item.title}</strong>
                        <ArrowUpRight size={12} strokeWidth={1.9} aria-hidden="true" />
                      </div>
                      <div className="kb-backlink-meta">
                        <span className="kb-backlink-pill">
                          {item.source_kind === 'timeline' ? '时间线' : '图谱节点'}
                        </span>
                        {item.relation_label && (
                          <span className="kb-backlink-pill is-rel">{item.relation_label}</span>
                        )}
                        {item.date_hint && <span className="kb-backlink-date">{item.date_hint}</span>}
                      </div>
                      {item.excerpt && <p className="kb-backlink-excerpt">{item.excerpt}</p>}
                    </button>
                  </li>
                ))}
              </ul>
            )
          )}
        </section>
      )}

      <section className="kb-backlinks-section" data-testid="node-unlinked-mentions-section">
        <button
          type="button"
          className="kb-backlinks-toggle"
          aria-expanded={unlinkedOpen}
          onClick={() => setUnlinkedOpen(v => !v)}
        >
          <span className="kb-backlinks-toggle-left">
            {unlinkedOpen ? <ChevronDown size={13} aria-hidden="true" /> : <ChevronRight size={13} aria-hidden="true" />}
            <Sparkles size={12} strokeWidth={1.9} aria-hidden="true" />
            <span>潜在未链接提及 ({unlinked.length})</span>
          </span>
        </button>

        {unlinkedOpen && (
          unlinked.length === 0 ? (
            <p className="muted kb-backlinks-empty">暂未发现尚未建立关联的文本或语音提及。</p>
          ) : (
            <ul className="kb-backlinks-list">
              {unlinked.map(item => {
                const key = `${item.target_kind}:${item.target_id}`;
                const busy = linkingKey === key;
                return (
                  <li key={key} className="kb-backlink-card is-unlinked">
                    <div className="kb-unlinked-card">
                      <button
                        type="button"
                        className="kb-unlinked-main"
                        onClick={() => {
                          if (item.target_kind === 'timeline') onEvent(item.target_id);
                          else onSelectPeer(item.target_id);
                        }}
                      >
                        <strong className="kb-unlinked-title" title={item.title}>{item.title}</strong>
                        {item.excerpt && <p className="kb-backlink-excerpt">{item.excerpt}</p>}
                      </button>
                      <div className="kb-unlinked-footer">
                        <div className="kb-backlink-meta">
                          <span className="kb-backlink-pill is-match">提及：{item.matched_term}</span>
                          {item.date_hint && <span className="kb-backlink-date">{item.date_hint}</span>}
                        </div>
                        <button
                          type="button"
                          className="kb-link-mention-btn"
                          data-testid="kb-link-mention-btn"
                          disabled={Boolean(linkingKey)}
                          onClick={() => void handleLinkMention(item)}
                        >
                          <Link2 size={12} strokeWidth={2} aria-hidden="true" />
                          <span>{busy ? '关联中…' : '一键关联'}</span>
                        </button>
                      </div>
                    </div>
                  </li>
                );
              })}
            </ul>
          )
        )}
      </section>
    </div>
  );
}

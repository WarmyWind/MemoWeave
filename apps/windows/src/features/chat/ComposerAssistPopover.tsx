import { useEffect, useMemo, useRef, useState } from 'react';
import {
  AtSign,
  CheckSquare,
  FileText,
  FolderKanban,
  GitCompare,
  Scale,
  Sparkles,
  User,
  Users,
  Wand2,
} from 'lucide-react';
import { kbListGraph, type KbGraphNode } from '../../bridge';
import { subscribeStateChange } from '../../lib/useEventSync';
import {
  filterMentionEntities,
  filterSlashWorkflows,
  type ComposerMentionCandidate,
  type ComposerSlashWorkflow,
  type ComposerTriggerMatch,
} from './composerAssistHelpers';

let cachedNodes: KbGraphNode[] | null = null;
let cachedAtMs = 0;
let inflightNodes: Promise<KbGraphNode[]> | null = null;
const CACHE_TTL_MS = 60_000;

export function invalidateComposerEntityCache(): void {
  cachedNodes = null;
  cachedAtMs = 0;
}

async function loadActiveGraphNodes(): Promise<KbGraphNode[]> {
  if (cachedNodes && Date.now() - cachedAtMs < CACHE_TTL_MS) {
    return cachedNodes;
  }
  if (!inflightNodes) {
    inflightNodes = kbListGraph({ archive_mode: 'active' })
      .then(snap => {
        cachedNodes = snap.nodes || [];
        cachedAtMs = Date.now();
        return cachedNodes;
      })
      .catch(() => cachedNodes ?? [])
      .finally(() => {
        inflightNodes = null;
      });
  }
  return inflightNodes;
}

function SlashIcon({ id }: { id: string }) {
  const p = { size: 13.5, strokeWidth: 1.85, 'aria-hidden': true as const };
  switch (id) {
    case 'daily_review': return <Sparkles {...p} />;
    case 'recent_progress': return <FolderKanban {...p} />;
    case 'commitments_todos': return <CheckSquare {...p} />;
    case 'decision_evolution': return <Scale {...p} />;
    case 'cross_modal_compare': return <GitCompare {...p} />;
    case 'meeting_minutes': return <Users {...p} />;
    default: return <Wand2 {...p} />;
  }
}

function EntityIcon({ kind }: { kind: string }) {
  const p = { size: 13.5, strokeWidth: 1.85, 'aria-hidden': true as const };
  switch (kind) {
    case 'project': return <FolderKanban {...p} />;
    case 'person': return <User {...p} />;
    case 'decision': return <Scale {...p} />;
    case 'document': return <FileText {...p} />;
    default: return <AtSign {...p} />;
  }
}

export interface ComposerAssistPopoverProps {
  trigger: ComposerTriggerMatch;
  memoryReady: boolean;
  activeIndex: number;
  onActiveIndexChange: (next: number) => void;
  onPickSlash: (workflow: ComposerSlashWorkflow) => void;
  onPickMention: (entity: ComposerMentionCandidate) => void;
  onDismiss: () => void;
  onItemCountChange?: (count: number) => void;
  onItemsSync?: (
    items: Array<
      | { kind: 'slash'; workflow: ComposerSlashWorkflow }
      | { kind: 'mention'; entity: ComposerMentionCandidate }
    >,
  ) => void;
}

export function ComposerAssistPopover({
  trigger,
  memoryReady,
  activeIndex,
  onActiveIndexChange,
  onPickSlash,
  onPickMention,
  onDismiss,
  onItemCountChange,
  onItemsSync,
}: ComposerAssistPopoverProps) {
  const [nodes, setNodes] = useState<KbGraphNode[]>(() => cachedNodes ?? []);
  const [loading, setLoading] = useState(false);
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const unsub = subscribeStateChange(['data'], () => {
      invalidateComposerEntityCache();
    });
    return unsub;
  }, []);

  useEffect(() => {
    if (trigger.kind !== 'mention' || !memoryReady) return;
    let alive = true;
    const hasFresh = Boolean(cachedNodes && Date.now() - cachedAtMs < CACHE_TTL_MS);
    if (!hasFresh) setLoading(true);
    void loadActiveGraphNodes().then(list => {
      if (!alive) return;
      setNodes(list);
      setLoading(false);
    });
    return () => {
      alive = false;
    };
  }, [trigger.kind, memoryReady]);

  const slashItems = useMemo(
    () => (trigger.kind === 'slash' ? filterSlashWorkflows(trigger.query) : []),
    [trigger.kind, trigger.query],
  );

  const mentionItems = useMemo(
    () => (trigger.kind === 'mention' && memoryReady ? filterMentionEntities(nodes, trigger.query, 8) : []),
    [trigger.kind, trigger.query, memoryReady, nodes],
  );

  const unified = useMemo(
    () =>
      trigger.kind === 'slash'
        ? slashItems.map(workflow => ({ kind: 'slash' as const, workflow }))
        : mentionItems.map(entity => ({ kind: 'mention' as const, entity })),
    [trigger.kind, slashItems, mentionItems],
  );

  useEffect(() => {
    onItemCountChange?.(unified.length);
    onItemsSync?.(unified);
  }, [unified, onItemCountChange, onItemsSync]);

  // Keep active row smoothly scrolled into view
  useEffect(() => {
    const host = listRef.current;
    if (!host) return;
    const activeEl = host.querySelector<HTMLElement>('[aria-selected="true"]');
    activeEl?.scrollIntoView({ block: 'nearest' });
  }, [activeIndex, unified.length]);

  const safeIdx = unified.length > 0 ? Math.min(activeIndex, unified.length - 1) : -1;

  return (
    <div
      className="composer-assist-popover"
      data-kind={trigger.kind}
      data-testid="composer-assist-popover"
      role="region"
      aria-label={trigger.kind === 'slash' ? '快捷工作流模板' : '引用本地知识图谱实体'}
      onMouseDown={e => e.preventDefault()}
    >
      <div className="composer-assist-head">
        <span className="composer-assist-title">
          {trigger.kind === 'slash' ? (
            <>
              <Wand2 size={12.5} strokeWidth={1.9} aria-hidden="true" />
              <span>工作流快捷模板</span>
            </>
          ) : (
            <>
              <AtSign size={12.5} strokeWidth={1.9} aria-hidden="true" />
              <span>引用知识图谱实体</span>
            </>
          )}
        </span>
        <span className="composer-assist-kbd-hint">
          <span>↑↓ 选择</span>
          <span>↵ / Tab 插入</span>
          <button
            type="button"
            className="composer-assist-esc-btn"
            onMouseDown={e => e.preventDefault()}
            onClick={onDismiss}
          >
            Esc
          </button>
        </span>
      </div>

      <div
        ref={listRef}
        className="composer-assist-list"
        role="listbox"
        aria-label={trigger.kind === 'slash' ? '工作流列表' : '实体列表'}
      >
        {trigger.kind === 'mention' && !memoryReady ? (
          <div className="composer-assist-empty">
            开启本机工作记忆后，即可通过 <code>@</code> 快速引用项目、人物与关键决策节点。
          </div>
        ) : loading && unified.length === 0 ? (
          <div className="composer-assist-empty" role="status">正在检索本地知识图谱实体…</div>
        ) : unified.length === 0 ? (
          <div className="composer-assist-empty">
            {trigger.kind === 'slash'
              ? `未找到匹配「/${trigger.query}」的工作流模板，可继续输入自定义问题。`
              : trigger.query
                ? `未找到匹配「@${trigger.query}」的知识图谱实体。`
                : '本地知识图谱暂无活跃实体，导入资料或记录工作后即可 @ 引用。'}
          </div>
        ) : (
          unified.map((item, idx) => {
            const selected = idx === safeIdx;
            if (item.kind === 'slash') {
              const wf = item.workflow;
              return (
                <button
                  key={wf.id}
                  type="button"
                  role="option"
                  aria-selected={selected}
                  className={`composer-assist-item${selected ? ' is-active' : ''}`}
                  data-assist-id={wf.id}
                  onMouseEnter={() => onActiveIndexChange(idx)}
                  onMouseDown={e => e.preventDefault()}
                  onClick={() => onPickSlash(wf)}
                >
                  <span className="composer-assist-icon is-slash">
                    <SlashIcon id={wf.id} />
                  </span>
                  <span className="composer-assist-body">
                    <span className="composer-assist-row-top">
                      <strong>{wf.label}</strong>
                      <code className="composer-assist-cmd">{wf.command}</code>
                    </span>
                    <small>{wf.description}</small>
                  </span>
                  <span className="composer-assist-badge">{wf.badge}</span>
                </button>
              );
            }
            const ent = item.entity;
            const showAliasSub = Boolean(ent.aliases[0]?.trim()) && !ent.summary?.includes(ent.aliases[0].trim());
            return (
              <button
                key={ent.id}
                type="button"
                role="option"
                aria-selected={selected}
                className={`composer-assist-item${selected ? ' is-active' : ''}`}
                data-assist-id={ent.id}
                onMouseEnter={() => onActiveIndexChange(idx)}
                onMouseDown={e => e.preventDefault()}
                onClick={() => onPickMention(ent)}
              >
                <span className={`composer-assist-icon is-entity is-kind-${ent.kind}`}>
                  <EntityIcon kind={ent.kind} />
                </span>
                <span className="composer-assist-body">
                  <span className="composer-assist-row-top">
                    <strong>{ent.label}</strong>
                  </span>
                  {showAliasSub && (
                    <span className="composer-assist-alias-sub" title={ent.aliases[0]}>
                      又称 {ent.aliases[0]}
                    </span>
                  )}
                  {ent.summary && <small>{ent.summary}</small>}
                </span>
                <span className="composer-assist-badge" data-entity-kind={ent.kind}>
                  {ent.kindLabel}
                </span>
              </button>
            );
          })
        )}
      </div>
    </div>
  );
}

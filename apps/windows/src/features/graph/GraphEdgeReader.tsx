import { useCallback, useEffect, useRef, useState } from 'react';
import { request, type GraphEdge, type GraphEdgeDetail, type GraphFocus } from '../../bridge';
import { SourceDrawer } from '../evidence/SourceDrawer';
import { resolveActiveSourceAfterRefresh, selectionFromSource, stableSourceKey, type ActiveSourceSelection } from '../evidence/sourceSelectionHelpers';
import { graphRelation } from './presentation';

const origins: Record<string, string> = {
  work_record: '工作事件记录', import_receipt: '资料接收回执', observation: '原始观察',
  text_rule: '原文中的姓名或角色', shared_observation: '同一次观察中的已核对发言',
  shared_source: '记录与事实引用了同一来源', user_review: '用户核对',
  model_suggestion: '模型从资料中提取', user_statement: '用户陈述', tool_observation: '工具观察',
};
const statuses: Record<string, string> = {
  user_confirmed: '已核对', unconfirmed: '待核对', candidate_scope: '待核对',
  conflict: '冲突待核对', owner_verified: '已登记', observed: '已记录观察',
  source_supported: '有来源支持', native_import_receipt: '已记录接收',
};

interface Props {
  id: string;
  edge: GraphEdge;
  eventId: string | null;
  after: string | null;
  focus: GraphFocus | null;
  onReceipt?: () => void;
}

export function GraphEdgeReader({ id, edge, eventId, after, focus, onReceipt }: Props) {
  const [detail, setDetail] = useState<GraphEdgeDetail | null>(null);
  const [error, setError] = useState('');
  const [activeSource, setActiveSource] = useState<ActiveSourceSelection | null>(null);
  const trigger = useRef<HTMLButtonElement | null>(null);
  const refreshRef = useRef<(() => Promise<void>) | null>(null);
  const closeSource = useCallback(() => {
    setActiveSource(null);
    queueMicrotask(() => trigger.current?.focus());
  }, []);
  const { from, to, relation, evidence_key, status } = edge;
  const focusNode = focus?.node;
  const hops = focus?.hops;
  useEffect(() => {
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    setDetail(null);
    setError('');
    setActiveSource(null);
    async function read() {
      try {
        const view = await request({ kind: 'read_graph_edge', event: eventId, after,
          focus: focusNode && hops ? { node: focusNode, hops } : null,
          edge: { from, to, relation, evidence_key, status } });
        if (!active) return;
        if (view.kind !== 'graph_edge_detail') throw new Error('关系依据暂时不可用。');
        setDetail(view.detail);
        setActiveSource(current => {
          if (!current) return null;
          const matched = resolveActiveSourceAfterRefresh(view.detail.sources, current.id, current.sourceKey, current.revision);
          return matched ? selectionFromSource(matched) : null;
        });
        setError('');
      } catch (failure) {
        if (!active) return;
        setDetail(null);
        setActiveSource(null);
        setError(failure instanceof Error ? failure.message : '关系依据暂时不可用。');
      } finally {
        if (active) timer = setTimeout(read, 2000);
      }
    }
    refreshRef.current = async () => { clearTimeout(timer); await read(); };
    void read();
    return () => { active = false; refreshRef.current = null; clearTimeout(timer); };
  }, [after, eventId, evidence_key, focusNode, from, hops, relation, status, to]);
  const source = detail && activeSource ? resolveActiveSourceAfterRefresh(detail.sources, activeSource.id, activeSource.sourceKey, activeSource.revision) : null;
  return <section id={id} className="graph-edge-evidence" aria-label={`${graphRelation(relation)}的依据`}>
    {error ? <p role="alert">{error}</p> : !detail ? <p role="status">正在核对关系依据……</p> : <>
      <p>{detail.from_label} → {detail.to_label}</p>
      <p>{origins[detail.origin] ?? '当前记录'} · {statuses[detail.edge.status] ?? '按来源核对'}</p>
      <div className="graph-edge-sources">
        {detail.origin === 'import_receipt' && onReceipt && <button onClick={onReceipt}>打开接收记录</button>}
        {detail.sources.map(item => <button key={item.id} onClick={event => {
          trigger.current = event.currentTarget;
          setActiveSource(selectionFromSource(item));
        }}>{item.label}</button>)}
      </div>
      {detail.sources_truncated && <p className="muted">当前显示部分依据。</p>}
    </>}
    {source && <SourceDrawer key={stableSourceKey(source)} source={source} readAction="read_graph_source_media" onClose={closeSource} onSpeakerClaimed={async () => { await refreshRef.current?.(); }}/>}
  </section>;
}

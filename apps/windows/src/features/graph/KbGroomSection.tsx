import { useCallback, useEffect, useState } from 'react';
import { Layers, Loader2, RefreshCw, ShieldAlert } from 'lucide-react';
import { toast } from 'sonner';
import {
  listKbGroomProposals,
  resolveKbGroomProposal,
  runKbGrooming,
  type KbGroomProposal,
  type KbGroomResolveAction,
  type KbGroomSnapshot,
} from '../../bridge';
import { KbGroomProposalCard } from './KbGroomProposalCard';
import { describeDeepGroomModelHint } from './groomHelpers';

interface RunBanner {
  summary: string;
  deepNote?: string;
}

export function KbGroomSection({
  initialSnapshot = null,
  onResolved,
  onSnapshotChange,
}: {
  initialSnapshot?: KbGroomSnapshot | null;
  onResolved: () => void;
  onSnapshotChange?: (snapshot: KbGroomSnapshot) => void;
}) {
  const [snapshot, setSnapshot] = useState<KbGroomSnapshot | null>(initialSnapshot);
  const [loading, setLoading] = useState(!initialSnapshot);
  const [runningMode, setRunningMode] = useState<null | 'incremental' | 'deep'>(null);
  const [confirmDeep, setConfirmDeep] = useState(false);
  const [resolvingIds, setResolvingIds] = useState<Record<string, boolean>>({});
  const [banner, setBanner] = useState<RunBanner | null>(null);
  const [error, setError] = useState('');

  const refresh = useCallback(async () => {
    try {
      const next = await listKbGroomProposals(false);
      setSnapshot(next);
      onSnapshotChange?.(next);
      setError('');
    } catch (e) {
      setError(e instanceof Error ? e.message : '读取知识治理候选失败。');
    } finally {
      setLoading(false);
    }
  }, [onSnapshotChange]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  async function triggerRun(deep: boolean) {
    if (runningMode) return;
    setConfirmDeep(false);
    setRunningMode(deep ? 'deep' : 'incremental');
    setError('');
    try {
      const res = await runKbGrooming({ deep, force: true });
      setBanner({ summary: res.summary, deepNote: res.deep_note });
      await refresh();
      onResolved();
    } catch (e) {
      setError(e instanceof Error ? e.message : '执行知识梳理失败。');
    } finally {
      setRunningMode(null);
    }
  }

  async function handleResolve(id: string, action: KbGroomResolveAction, successMsg: string) {
    if (resolvingIds[id]) return;
    setResolvingIds(prev => ({ ...prev, [id]: true }));
    setError('');
    try {
      const res = await resolveKbGroomProposal(id, action);
      setSnapshot(prev => {
        if (!prev) return prev;
        const proposals = prev.proposals.filter(p => p.id !== id);
        const next: KbGroomSnapshot = { ...prev, pending_count: res.pending_count, proposals };
        onSnapshotChange?.(next);
        return next;
      });
      setBanner(prev => {
        if (res.pending_count === 0) return null;
        if (!prev) return null;
        return {
          ...prev,
          summary: `${successMsg}，当前剩余 ${res.pending_count} 条待确认。`,
        };
      });
      toast.success(successMsg);
      onResolved();
      void refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : '处理候选失败。');
    } finally {
      setResolvingIds(prev => {
        const copy = { ...prev };
        delete copy[id];
        return copy;
      });
    }
  }

  const pending: KbGroomProposal[] = (snapshot?.proposals ?? []).filter(p => p.status === 'pending');
  const deepHint = describeDeepGroomModelHint(snapshot?.deep_model_hint);

  function handleDeepClick() {
    if (runningMode) return;
    if (deepHint.hasModel) {
      setConfirmDeep(prev => !prev);
      return;
    }
    void triggerRun(true);
  }

  return (
    <section className="kb-groom-section" aria-label="知识治理与冲突候选">
      <div className="kb-groom-head">
        <div className="kb-groom-title">
          <ShieldAlert size={14} strokeWidth={1.9} aria-hidden="true" />
          <h3>知识治理与冲突候选</h3>
          <span className={`kb-chip${pending.length > 0 ? ' is-warn' : ''}`}>
            {pending.length > 0 ? `待确认 ${pending.length} 项` : '0 项待确认'}
          </span>
        </div>
        <div className="kb-groom-toolbar">
          <button
            type="button"
            className="btn-secondary kb-groom-run-btn"
            disabled={Boolean(runningMode)}
            title="基于本地确定性规则快速检测冲突、重复实体与过期决策"
            onClick={() => void triggerRun(false)}
          >
            {runningMode === 'incremental'
              ? <Loader2 size={13} className="spin" aria-hidden="true" />
              : <RefreshCw size={13} strokeWidth={1.85} aria-hidden="true" />}
            <span>{runningMode === 'incremental' ? '梳理中…' : '立即增量梳理'}</span>
          </button>
          <button
            type="button"
            className="btn-secondary kb-groom-run-btn"
            disabled={Boolean(runningMode)}
            aria-expanded={deepHint.hasModel ? confirmDeep : undefined}
            title={deepHint.hintText}
            onClick={handleDeepClick}
          >
            {runningMode === 'deep'
              ? <Loader2 size={13} className="spin" aria-hidden="true" />
              : <Layers size={13} strokeWidth={1.85} aria-hidden="true" />}
            <span>{runningMode === 'deep' ? '深度梳理中…' : '深度梳理'}</span>
          </button>
        </div>
      </div>
      <p className="kb-groom-hint">
        <span>本地快速梳理；</span>
        <span className={`kb-groom-model-hint${deepHint.hasModel ? ' is-ready' : ''}`}>
          {deepHint.hintText}
        </span>
      </p>
      {confirmDeep && deepHint.confirmText && (
        <div className="kb-groom-confirm-pill" role="region" aria-label="深度梳理执行确认">
          <span>{deepHint.confirmText}</span>
          <div className="kb-groom-confirm-actions">
            <button
              type="button"
              className="btn-primary kb-groom-run-btn"
              disabled={Boolean(runningMode)}
              onClick={() => void triggerRun(true)}
            >
              确认执行
            </button>
            <button
              type="button"
              className="btn-secondary kb-groom-run-btn"
              disabled={Boolean(runningMode)}
              onClick={() => setConfirmDeep(false)}
            >
              取消
            </button>
          </div>
        </div>
      )}
      {error && <div className="detail-error" role="alert">{error}</div>}
      {banner && (
        <div className="kb-groom-banner" role="status">
          <span>{banner.summary}</span>
          {banner.deepNote && <small>{banner.deepNote}</small>}
        </div>
      )}
      {loading ? (
        <p className="muted kb-groom-empty" role="status">正在读取知识治理候选…</p>
      ) : pending.length === 0 ? (
        <p className="muted kb-groom-empty">暂无待确认的知识冲突或重复实体</p>
      ) : (
        <div className="kb-groom-list">
          {pending.map(proposal => (
            <KbGroomProposalCard
              key={proposal.id}
              proposal={proposal}
              busy={Boolean(resolvingIds[proposal.id])}
              onResolve={(id, action, msg) => void handleResolve(id, action, msg)}
            />
          ))}
        </div>
      )}
    </section>
  );
}

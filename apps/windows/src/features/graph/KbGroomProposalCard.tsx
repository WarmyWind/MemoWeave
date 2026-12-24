import type { KbGroomProposal, KbGroomResolveAction } from '../../bridge';

function strField(payload: Record<string, unknown>, key: string): string {
  const v = payload[key];
  return typeof v === 'string' ? v.trim() : '';
}

function strArray(payload: Record<string, unknown>, key: string): string[] {
  const v = payload[key];
  if (!Array.isArray(v)) return [];
  return v.filter((item): item is string => typeof item === 'string' && item.trim().length > 0).map(s => s.trim());
}

export function KbGroomProposalCard({
  proposal,
  busy,
  onResolve,
}: {
  proposal: KbGroomProposal;
  busy: boolean;
  onResolve: (id: string, action: KbGroomResolveAction, successToast: string) => void;
}) {
  const p = proposal.payload ?? {};

  if (proposal.kind === 'value_conflict') {
    const subject = strField(p, 'subject');
    const fieldLabel = strField(p, 'field_label') || strField(p, 'field');
    const oldVal = strField(p, 'old_value');
    const newVal = strField(p, 'new_value');
    const oldDate = strField(p, 'old_date');
    const newDate = strField(p, 'new_date');
    const oldEx = strField(p, 'old_excerpt');
    const newEx = strField(p, 'new_excerpt');
    const heading = subject && fieldLabel ? `${subject} · ${fieldLabel}` : proposal.title;

    return (
      <article className="kb-groom-card" data-kind="value_conflict">
        <div className="kb-groom-card-head">
          <span className="kb-groom-pill is-conflict">数值/负责人冲突</span>
          <strong>{heading}</strong>
        </div>
        {(oldVal || newVal) && (
          <div className="kb-groom-diff">
            <span className="kb-groom-val is-old">
              <span>{oldVal || '原值'}</span>
              {oldDate && <small>{oldDate}</small>}
            </span>
            <span className="kb-groom-arrow" aria-hidden="true">→</span>
            <span className="kb-groom-val is-new">
              <span>{newVal || '新值'}</span>
              {newDate && <small>{newDate}</small>}
            </span>
          </div>
        )}
        {(oldEx || newEx) && (
          <div className="kb-groom-excerpts">
            {oldEx && <p className="kb-groom-excerpt" title={oldEx}><span>旧</span>{oldEx}</p>}
            {newEx && <p className="kb-groom-excerpt" title={newEx}><span>新</span>{newEx}</p>}
          </div>
        )}
        <div className="kb-groom-actions">
          <button type="button" className="btn-primary" disabled={busy} onClick={() => onResolve(proposal.id, 'accept', '已采纳最新值并同步节点')}>
            {busy ? '处理中…' : '采纳最新'}
          </button>
          <button type="button" className="btn-secondary" disabled={busy} onClick={() => onResolve(proposal.id, 'dismiss', '已忽略该冲突候选')}>
            忽略
          </button>
        </div>
      </article>
    );
  }

  return <KbGroomSecondaryCard proposal={proposal} busy={busy} onResolve={onResolve} />;
}

function KbGroomSecondaryCard({
  proposal,
  busy,
  onResolve,
}: {
  proposal: KbGroomProposal;
  busy: boolean;
  onResolve: (id: string, action: KbGroomResolveAction, successToast: string) => void;
}) {
  const p = proposal.payload ?? {};

  if (proposal.kind === 'entity_duplicate') {
    const keepLabel = strField(p, 'keep_label');
    const mergeLabels = strArray(p, 'merge_labels');
    const matchReason = strField(p, 'match_reason') || proposal.summary;
    const heading = keepLabel && mergeLabels.length > 0
      ? `${keepLabel} ← ${mergeLabels.join('、')}`
      : proposal.title;

    return (
      <article className="kb-groom-card" data-kind="entity_duplicate">
        <div className="kb-groom-card-head">
          <span className="kb-groom-pill is-duplicate">疑似重复实体</span>
          <strong>{heading}</strong>
        </div>
        {matchReason && <p className="kb-groom-reason">{matchReason}</p>}
        <div className="kb-groom-actions">
          <button type="button" className="btn-primary" disabled={busy} onClick={() => onResolve(proposal.id, 'merge', '已合并重复实体并保留关联')}>
            {busy ? '处理中…' : '合并节点'}
          </button>
          <button type="button" className="btn-secondary" disabled={busy} onClick={() => onResolve(proposal.id, 'dismiss', '已保留为独立实体')}>
            保留区分
          </button>
        </div>
      </article>
    );
  }

  const olderTitle = strField(p, 'older_title');
  const olderDate = strField(p, 'older_date');
  const newerTitle = strField(p, 'newer_title');
  const newerDate = strField(p, 'newer_date');
  const reason = strField(p, 'reason') || proposal.summary;

  return (
    <article className="kb-groom-card" data-kind="outdated_decision">
      <div className="kb-groom-card-head">
        <span className="kb-groom-pill is-outdated">疑似已过期决策</span>
        <strong>{proposal.title}</strong>
      </div>
      {(olderTitle || newerTitle) && (
        <div className="kb-groom-compare">
          <div className="kb-groom-compare-item is-old">
            <span className="kb-groom-tag">旧</span>
            <span>{olderTitle || '早期决策'}</span>
            {olderDate && <small>{olderDate}</small>}
          </div>
          <div className="kb-groom-compare-item is-new">
            <span className="kb-groom-tag">新</span>
            <span>{newerTitle || '最新决策'}</span>
            {newerDate && <small>{newerDate}</small>}
          </div>
        </div>
      )}
      {reason && <p className="kb-groom-reason">{reason}</p>}
      <div className="kb-groom-actions">
        <button type="button" className="btn-primary" disabled={busy} onClick={() => onResolve(proposal.id, 'supersede', '已将旧决策标记为已过期')}>
          {busy ? '处理中…' : '标记已过期'}
        </button>
        <button type="button" className="btn-secondary" disabled={busy} onClick={() => onResolve(proposal.id, 'dismiss', '已保留该决策为活跃状态')}>
          保留活跃
        </button>
      </div>
    </article>
  );
}

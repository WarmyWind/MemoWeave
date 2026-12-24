import { useId, useMemo, useState, type FormEvent } from 'react';
import { toast } from 'sonner';
import { claimAudioSpeaker, type AudioSpeakerClaimResult } from '../../bridge';

export interface KnownPersonOption {
  id: string;
  name: string;
}

export function SpeakerClaimInline({
  sourceKey,
  unitIndex,
  clusterId,
  initialName = '',
  knownPeople,
  onCancel,
  onClaimed,
}: {
  sourceKey: string;
  unitIndex: number;
  clusterId?: string;
  initialName?: string;
  knownPeople: KnownPersonOption[];
  onCancel: () => void;
  onClaimed: (result: AudioSpeakerClaimResult) => Promise<void> | void;
}) {
  const [name, setName] = useState(initialName);
  const [enroll, setEnroll] = useState(true);
  const [submitting, setSubmitting] = useState(false);
  const [err, setErr] = useState('');
  const listId = useId();

  const quickPicks = useMemo(() => {
    const q = name.trim().toLowerCase();
    const filtered = q
      ? knownPeople.filter(p => p.name.toLowerCase().includes(q) && p.name !== name.trim())
      : knownPeople;
    return filtered.slice(0, 6);
  }, [knownPeople, name]);

  async function handleSubmit(e: FormEvent) {
    e.preventDefault();
    const trimmed = name.trim();
    if (!trimmed || submitting) return;
    setSubmitting(true);
    setErr('');
    try {
      const matched = knownPeople.find(p => p.name.toLowerCase() === trimmed.toLowerCase());
      const res = await claimAudioSpeaker({
        source_id: sourceKey,
        unit_index: unitIndex,
        speaker_cluster_id: clusterId || undefined,
        person_name: trimmed,
        person_id: matched?.id,
        enroll_voiceprint: enroll,
      });
      const vpNote = res.enrolled_voiceprint
        ? '，声纹已同步录入'
        : enroll
          ? '，暂未满足声纹录入条件'
          : '';
      toast.success(`已认领为「${res.speaker_label}」（更新 ${res.updated_units} 个片段${vpNote}）`);
      await onClaimed(res);
    } catch (e) {
      const msg = (e as Error).message || '认领说话人失败，请稍后重试。';
      setErr(msg);
      toast.error(msg);
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <form
      className="speaker-claim-form"
      onSubmit={e => void handleSubmit(e)}
      onKeyDown={e => { if (e.key === 'Escape') { e.stopPropagation(); onCancel(); } }}
    >
      <div className="speaker-claim-input-row">
        <input
          type="text"
          className="speaker-claim-input"
          list={listId}
          autoFocus
          disabled={submitting}
          placeholder="输入说话人姓名（如 林知微）"
          aria-label="说话人姓名"
          value={name}
          onChange={e => { setName(e.target.value); setErr(''); }}
        />
        <datalist id={listId}>
          {knownPeople.map(p => <option key={p.id} value={p.name} />)}
        </datalist>
      </div>
      {quickPicks.length > 0 && (
        <div className="speaker-claim-picks" aria-label="快速选择图谱人物">
          {quickPicks.map(p => (
            <button
              key={p.id}
              type="button"
              className="speaker-claim-pick"
              disabled={submitting}
              onClick={() => { setName(p.name); setErr(''); }}
            >
              {p.name}
            </button>
          ))}
        </div>
      )}
      <label className="speaker-claim-check">
        <input
          type="checkbox"
          checked={enroll}
          disabled={submitting}
          onChange={e => setEnroll(e.target.checked)}
        />
        <span>同时录入声纹以便后续自动识别</span>
      </label>
      {err && <p className="speaker-claim-err" role="alert">{err}</p>}
      <div className="speaker-claim-actions">
        <button type="submit" className="btn-primary speaker-claim-submit" disabled={submitting || !name.trim()}>
          {submitting ? '认领中…' : '确认认领'}
        </button>
        <button type="button" className="btn-ghost speaker-claim-cancel" disabled={submitting} onClick={onCancel}>
          取消
        </button>
      </div>
    </form>
  );
}

import {useEffect, useRef, useState} from 'react';
import {request, type DetailContext, type DetailPerson, type SpeakerPreview} from '../../bridge';

type Props = {
  context: DetailContext;
  recordId: string;
  version: string;
  segmentKey: string;
  label: string;
  voiceAvailable?: boolean;
  initialName?: string;
  onClose: () => void;
  onApplied: (needsReview: boolean) => void;
};

export function SpeakerReview({context, recordId, version, segmentKey, label, voiceAvailable, initialName='', onClose, onApplied}: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const nameInput = useRef<HTMLInputElement>(null);
  const confirmation = useRef<HTMLButtonElement>(null);
  const generation = useRef(0);
  const committing = useRef(false);
  const seenVersion = useRef(version);
  const [name, setName] = useState(initialName);
  const [people, setPeople] = useState<DetailPerson[] | null>(null);
  const [person, setPerson] = useState<string | null>(null);
  const [preview, setPreview] = useState<SpeakerPreview | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [reviewedVoice, setReviewedVoice] = useState(false);
  const [voiceNotice, setVoiceNotice] = useState('');

  useEffect(() => {
    const node = dialog.current;
    const previousFocus = document.activeElement;
    node?.showModal();
    nameInput.current?.focus();
    return () => {
      generation.current++;
      node?.close();
      if (previousFocus instanceof HTMLElement && previousFocus.isConnected) previousFocus.focus();
    };
  }, []);

  useEffect(() => {
    if (version === seenVersion.current) return;
    seenVersion.current = version;
    if (committing.current) return;
    generation.current++;
    setPreview(null);
    setBusy(false);
    setReviewedVoice(false);
    setVoiceNotice('');
    setError('记录已更新，请重新核对发言人。');
  }, [version]);

  useEffect(() => {
    if (preview && !busy) confirmation.current?.focus();
  }, [preview, busy]);

  async function run(action: (token: number) => Promise<void>) {
    if (busy) return;
    const token = ++generation.current;
    setBusy(true);
    setError('');
    try {
      await action(token);
    } catch (cause) {
      if (token === generation.current) setError(cause instanceof Error ? cause.message : '当前结果待核对。');
    } finally {
      if (token === generation.current) setBusy(false);
    }
  }

  const search = () => run(async token => {
    setVoiceNotice('');
    const result = await request({kind: 'search_speaker_people', name: name.trim()});
    if (token !== generation.current) return;
    if (result.kind !== 'speaker_people') throw new Error('人物列表暂不可读。');
    setPeople(result.options);
    setPerson(null);
  });

  const compareVoice = () => run(async token => {
    if (!reviewedVoice) return;
    setVoiceNotice('正在用本机声纹核对。');
    try {
      const result = await request({kind:'suggest_voice_person', context, record_id:recordId,
        version, segment_key:segmentKey, single_speaker_reviewed:reviewedVoice});
      if (token !== generation.current) return;
      if (result.kind !== 'voice_person_suggestion' || result.record_id !== recordId) throw Error('声纹核对结果暂不可读。');
      const candidate = result.candidate;
      setPerson(null);
      setPeople(candidate ? [candidate] : null);
      setVoiceNotice(candidate ? '找到可能的发言人，请核对后选择。' : '没有足够接近的已登记声纹。');
    } catch (error) {
      if (token === generation.current) setVoiceNotice('');
      throw error;
    }
  });

  const create = () => run(async token => {
    if (!name.trim() || people?.length !== 0) return;
    const result = await request({kind:'create_speaker_person', context, record_id:recordId,
      version, segment_key:segmentKey, name:name.trim()});
    if (token !== generation.current) return;
    if (result.kind !== 'speaker_people' || result.options.length !== 1) throw Error('人物添加结果待核对。');
    setPeople(result.options);
    setPerson(result.options[0].id);
  });

  const prepare = () => run(async token => {
    if (!person) return;
    const result = await request({kind: 'preview_speaker_review', context, record_id: recordId, version, segment_key: segmentKey, person});
    if (token !== generation.current) return;
    if (result.kind !== 'speaker_review_preview' || result.record_id !== recordId) throw new Error('无法预览这段语音的修改。');
    setPreview(result);
  });

  const apply = () => run(async token => {
    if (!preview) return;
    committing.current = true;
    try {
      const result = await request({kind: 'apply_speaker_review', token: preview.token});
      if (token !== generation.current) return;
      if (result.kind !== 'speaker_review_applied' || result.record_id !== recordId) throw new Error('保存结果待核对，请刷新记录。');
      onApplied(result.requires_reassessment);
    } catch (cause) {
      if (token === generation.current) setPreview(null);
      throw cause;
    } finally {
      committing.current = false;
    }
  });

  return <dialog ref={dialog} className="project-correction speaker-review" aria-labelledby="speaker-review-title"
    onCancel={event => {event.preventDefault(); if (!busy) onClose();}}>
    <header><h3 id="speaker-review-title">核对发言人</h3><button disabled={busy} onClick={onClose} aria-label="关闭发言人核对">×</button></header>
    <p className="muted">本次确认适用于{label}。请核对原话后选择人物。</p>
    {error && <p className="detail-error" role="alert">{error}</p>}
    {preview ? <>
      <dl className="event-facts"><dt>当前发言人</dt><dd>{preview.before}</dd><dt>确认发言人</dt><dd>{preview.after}</dd></dl>
      {preview.impacts.length > 0 && <ul>{preview.impacts.map((impact, index) => <li key={index}>{impact}</li>)}</ul>}
      <footer><button disabled={busy} onClick={() => setPreview(null)}>返回选择</button>
        <button ref={confirmation} className="evidence-action" disabled={busy} onClick={() => void apply()}>{busy ? '正在保存' : '保存发言人'}</button></footer>
    </> : <>
      {voiceAvailable && <details>
        <summary>从声音查找人物</summary>
        <label><input type="checkbox" checked={reviewedVoice} disabled={busy}
          onChange={event=>setReviewedVoice(event.target.checked)} /> 我已回听，这段录音只有一位发言人。</label>
        <button className="evidence-action" disabled={busy || !reviewedVoice} onClick={()=>void compareVoice()}>查找已登记声纹</button>
      </details>}
      {voiceNotice && <p role="status">{voiceNotice}</p>}
      <form onSubmit={event => {event.preventDefault(); if (name.trim()) void search();}}>
        <label htmlFor="speaker-person-search">人物称呼</label>
        <div className="project-search"><input ref={nameInput} id="speaker-person-search" maxLength={80} value={name} disabled={busy}
          onChange={event => {setName(event.target.value); setPerson(null); setPeople(null); setVoiceNotice('');}} />
          <button className="evidence-action" type="submit" disabled={busy || !name.trim()}>查找人物</button></div>
      </form>
      {people?.length === 0 && <>
        <p className="muted" role="status">当前人物资料中没有找到这个称呼。</p>
        <button className="evidence-action" disabled={busy} onClick={()=>void create()}>新增这位人物</button>
      </>}
      <div className="project-options">{people?.map(candidate => <label key={candidate.id}>
        <input type="radio" name="selected-speaker" disabled={busy} checked={person === candidate.id} onChange={() => setPerson(candidate.id)} />
        <span>{candidate.name}</span></label>)}</div>
      <footer><button disabled={busy} onClick={onClose}>取消</button>
        <button className="evidence-action" disabled={busy || !person} onClick={() => void prepare()}>预览修改</button></footer>
    </>}
  </dialog>;
}

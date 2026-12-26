import {useEffect, useRef, useState} from 'react';
import {request, type DetailContext, type VoiceEnrolled, type VoiceEnrollmentPreview} from '../../bridge';

export type VoiceContext = {context: DetailContext; recordId: string; version: string};

export function VoiceEnrollment({selection, segmentKey, onClose}: {
  selection: VoiceContext; segmentKey: string; onClose: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const generation = useRef(0);
  const [preview, setPreview] = useState<VoiceEnrollmentPreview | null>(null);
  const [receipt, setReceipt] = useState<VoiceEnrolled | null>(null);
  const [authorized, setAuthorized] = useState(false);
  const [busy, setBusy] = useState(true);
  const [failure, setFailure] = useState('');
  const {context, recordId, version} = selection;

  useEffect(() => {
    const node = dialog.current;
    const trigger = document.activeElement;
    node?.showModal();
    return () => {
      node?.close();
      if (trigger instanceof HTMLElement && trigger.isConnected) trigger.focus();
    };
  }, []);

  useEffect(() => {
    const operation = ++generation.current;
    void request({kind:'preview_voice_enrollment', context, record_id:recordId, version, segment_key:segmentKey})
      .then(result => {
        if (operation !== generation.current) return;
        if (result.kind !== 'voice_enrollment_preview' || result.record_id !== recordId) throw Error('声音登记范围暂不可核对。');
        setPreview(result);
      })
      .catch(error => { if (operation === generation.current) setFailure(error.message); })
      .finally(() => { if (operation === generation.current) setBusy(false); });
    return () => { generation.current++; };
  }, [context, recordId, version, segmentKey]);

  async function apply() {
    if (busy || !preview || !authorized) return;
    const operation = ++generation.current;
    setBusy(true);
    setFailure('');
    try {
      const result = await request({kind:'apply_voice_enrollment', token:preview.token, authorized_single_speaker:authorized});
      if (operation !== generation.current) return;
      if (result.kind !== 'voice_enrolled' || result.record_id !== recordId) throw Error('声音登记回执暂不可核对。');
      setReceipt(result);
    } catch (error) {
      if (operation === generation.current) {
        setPreview(null);
        setFailure(error instanceof Error ? error.message : '暂时无法登记这段声音。');
      }
    } finally {
      if (operation === generation.current) setBusy(false);
    }
  }

  return <dialog ref={dialog} className="project-correction" aria-labelledby="voice-enrollment-title"
    onCancel={event=>{event.preventDefault(); if (!busy) onClose();}}>
    <header><h3 id="voice-enrollment-title">登记这段声音</h3><button aria-label="关闭声音登记" disabled={busy} onClick={onClose}>×</button></header>
    {failure && <p className="detail-error" role="alert">{failure}</p>}
    {receipt ? <>
      <p role="status">已登记。已存 {receipt.sample_count} 段样本，来自 {receipt.independent_recordings} 次独立录音。</p>
      <p className="muted">可在「设置 → 采集与设备 → 语音与会议采集」中的「人物声纹」撤销授权。</p>
    </> : preview ? <>
      <p>{preview.person} · {(preview.duration_ms / 1000).toFixed(1)} 秒</p>
      <p>声纹特征加密保存在本机，用于识别后续发言。原录音按原有期限保留。</p>
      <label><input type="checkbox" checked={authorized} disabled={busy}
        onChange={event=>setAuthorized(event.target.checked)}/> 我已获准登记，且这段录音只有这位发言人。</label>
    </> : busy && <p role="status">正在核对片段与本地组件。</p>}
    <footer>
      <button disabled={busy} onClick={onClose}>{receipt || failure ? '关闭' : '取消'}</button>
      {preview && !receipt && <button className="evidence-action" disabled={!authorized || busy} onClick={()=>void apply()}>{busy ? '正在本机登记' : '确认登记声音'}</button>}
    </footer>
  </dialog>;
}

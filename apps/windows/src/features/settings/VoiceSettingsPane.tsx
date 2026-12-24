import {useEffect, useRef, useState} from 'react';
import {request, type VoiceProfile} from '../../bridge';
import {InlineAlert} from '../../components/ui/InlineAlert';

export function VoiceSettingsPane({connected}: {connected:boolean}) {
  const [items, setItems] = useState<VoiceProfile[]>([]);
  const [next, setNext] = useState<string | null>(null);
  const [review, setReview] = useState<VoiceProfile | null>(null);
  const [status, setStatus] = useState('');
  const [failure, setFailure] = useState('');
  const [busy, setBusy] = useState(false);
  const generation = useRef(0);

  async function load(after: string | null, token: number) {
    const result = await request({kind:'get_voice_profiles', after});
    if (token !== generation.current) return;
    if (result.kind !== 'voice_profiles') throw Error('人物声纹暂不可核对。');
    setItems(current=>after ? [...current, ...result.items] : result.items);
    setNext(result.next);
  }

  async function run(action: (token:number)=>Promise<void>) {
    const token = ++generation.current;
    setBusy(true);
    setFailure('');
    try { await action(token); }
    catch (error) { if (token === generation.current) setFailure(error instanceof Error ? error.message : '人物声纹暂不可核对。'); }
    finally { if (token === generation.current) setBusy(false); }
  }

  useEffect(()=>{
    setItems([]);
    setNext(null);
    setReview(null);
    setStatus('');
    setFailure('');
    setBusy(false);
    if (connected) void run(token=>load(null, token));
    return ()=>{ generation.current++; };
  }, [connected]);

  function revoke(item: VoiceProfile) {
    return run(async token=>{
      const result = await request({kind:'revoke_voice_profile', expected_revision:item.revision});
      if (token !== generation.current) return;
      if (result.kind !== 'voice_profile_revoked' || result.profile !== item.revision.entity_id) throw Error('声纹撤销回执暂不可核对。');
      setReview(null);
      setItems(current=>current.filter(profile=>profile.revision.entity_id !== result.profile));
      setStatus(`已撤销 ${item.person} 的声纹授权。`);
      await load(null, token);
    });
  }

  return <section className="data-settings" aria-labelledby="voice-settings-title">
    <div className="settings-card-head">
      <div>
        <h2 id="voice-settings-title">人物声纹</h2>
        <p>用于自动识别音频中的已登记说话人。</p>
      </div>
      <span className="settings-pill">{items.length} 位已登记</span>
    </div>
    {status && <p className="muted" role="status">{status}</p>}
    {failure && <div style={{marginTop:8}}><InlineAlert message={failure} onDismiss={() => setFailure('')}/></div>}
    {items.length > 0 ? <div className="settings-group-card">{items.map(item=><div className="setting-row-block" key={item.revision.entity_id}>
      <div><strong>{item.person}</strong><small>已登记本机声纹特征，可用于自动识别说话人</small></div>
      <button type="button" className="btn-secondary" disabled={busy || !!review} onClick={()=>{setStatus('');setReview(item);}}>撤销授权</button>
    </div>)}</div>
      : (!busy && !failure && <div className="settings-group-card"><div className="settings-empty-row">{!connected ? '开启工作记忆后可管理人物声纹。' : '尚未登记人物声纹，可在时间线录音详情中确认发言人后登记。'}</div></div>)}
    {next && !review && <div className="import-actions"><button type="button" className="btn-secondary" disabled={busy} onClick={()=>void run(token=>load(next,token))}>查看更多人物声纹</button></div>}
    {review && <div className="data-impact" aria-label="核对声纹撤销">
      <p>撤销 {review.person} 的声纹授权将移除用于匹配的声音特征。</p>
      <div className="data-impact-actions"><button type="button" className="btn-secondary" disabled={busy} onClick={()=>setReview(null)}>取消</button>
        <button type="button" className="btn-primary" disabled={busy} onClick={()=>void revoke(review)}>确认撤销声纹</button></div>
    </div>}
  </section>;
}

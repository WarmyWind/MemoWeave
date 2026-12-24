import {useState} from 'react';
import {request,type BuiltinSession} from '../../bridge';
export function BuiltinVersionChoice({session,onUpdated,onError}:{session:BuiltinSession;onUpdated:(s:BuiltinSession)=>void;onError:(s:string)=>void}){
 const [selected,setSelected]=useState<Record<number,number>>({}),[busy,setBusy]=useState(false);
 const pending=session.version_choice;if(!pending)return null;
 async function choose(compare:boolean){
  if(!pending||busy)return;setBusy(true);
  try{const sources=compare?[]:pending.groups.map((g,i)=>g[selected[i]].member.source);const v=await request({kind:'choose_builtin_versions',session:session.id,ticket:pending.ticket,snapshot_sha256:pending.snapshot_sha256,sources,compare_separately:compare});if(v.kind==='builtin_session')onUpdated(v.session)}catch(e){onError((e as Error).message)}finally{setBusy(false)}
 }
 return <section className="builtin-version-choice" aria-label="核对本次使用的版本"><h2>核对本次使用的版本</h2><p>检索到这些内容不同的候选版本。请选择本次使用哪份，或让织记分别比较；文件名和修改时间不能证明最终采用。</p>{!pending.complete&&<p className="muted">本次版本线索不完整，请结合现有资料核对。</p>}
  {pending.groups.map((group,i)=><fieldset key={i}><legend>候选组 {i+1}</legend>{group.map((item,n)=><label key={item.member.source.stream_id} className="builtin-version-option"><input type="radio" name={`version-${pending.ticket}-${i}`} checked={selected[i]===n} onChange={()=>setSelected(s=>({...s,[i]:n}))}/><span><strong>{item.member.name}</strong><span className="muted">修改时间：{item.member.modified_at?new Date(item.member.modified_at.utc).toLocaleString():'未知'} · 包内历史未知</span><span className="builtin-version-preview">{item.preview}{item.preview_truncated?'…':''}</span></span></label>)}</fieldset>)}
  <p className="muted">选择只用于本次工作，不确认历史采用情况。可以随时停止回答。</p><div className="import-actions"><button disabled={busy||pending.groups.some((_,i)=>selected[i]===undefined)} onClick={()=>void choose(false)}>按所选版本继续</button><button disabled={busy} onClick={()=>void choose(true)}>分别比较这些版本</button></div>
 </section>;
}

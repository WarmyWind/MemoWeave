import {useState} from 'react';
import {request,type BuiltinSession} from '../../bridge';
import './BuiltinProcessing.css';
const labels:Record<string,string>={queued:'排队中',running:'处理中',completed:'已完成',partial:'部分内容尚未就绪',failed:'处理失败',cancelled:'已取消',missing_input:'需要重新提供文件',waiting_model:'等待模型就绪',waiting_permission:'等待资料授权',unavailable:'当前不可读取'};
export function BuiltinProcessing({session,onUpdated,onError}:{session:BuiltinSession;onUpdated:(s:BuiltinSession)=>void;onError:(s:string)=>void}){
 const [choosing,setChoosing]=useState(false);const current=session.related_processing;if(!current)return null;
 async function choose(decision:'wait'|'continue_current'|'cancel_request'){
  if(!current||choosing)return;setChoosing(true);
  try{const v=await request({kind:'choose_related_processing',session:session.id,ticket:current.ticket,decision});if(v.kind==='builtin_session')onUpdated(v.session)}catch(e){onError((e as Error).message)}finally{setChoosing(false)}
 }
 const deciding=['choose','blocked'].includes(current.phase),waiting=current.phase==='waiting';
 return <section className="builtin-processing" aria-label="相关资料处理" data-phase={current.phase}><h3>{waiting?'正在等待相关资料':deciding?'相关资料尚未就绪':current.phase==='ready'?'相关资料已就绪':'按当前资料继续'}</h3>
  {deciding&&<p>{current.relation_uncertain?'尚未确认关联性，请核对这些正在处理的资料。':'这些资料可能影响本次回答。可以等处理完成，也可以先用现有资料继续。'}</p>}
  {waiting&&<p role="status">资料就绪后会继续本次请求。你也可以先继续，或取消本次请求。</p>}
  {current.phase==='continuing'&&<p>本次回答基于当前可用资料生成，处理中的内容完成后可再补充核对。</p>}
  {!!current.gaps?.length&&<ul className="builtin-processing-gaps">{[...new Set(current.gaps)].map(g=><li key={g}>{g}</li>)}</ul>}
  <ul>{current.items.map(item=><li key={item.id}><strong>{item.label}</strong><span>{item.phase==='memory'?'记忆整理':'资料读取'} · {labels[item.state]||'状态需要核对'}</span></li>)}</ul>
  {current.incomplete&&<p className="muted">本次只核对了部分后台资料，仍可能需要补充。</p>}
  {(deciding||waiting)&&<div className="builtin-processing-actions">{deciding&&<button type="button" disabled={choosing||!current.items.some(i=>i.pending&&i.can_wait)} onClick={()=>void choose('wait')}>等待处理完成</button>}<button type="button" disabled={choosing} onClick={()=>void choose('continue_current')}>先用现有资料继续</button><button type="button" disabled={choosing} onClick={()=>void choose('cancel_request')}>取消本次请求</button></div>}
 </section>
}

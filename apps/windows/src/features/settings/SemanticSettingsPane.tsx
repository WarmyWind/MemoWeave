import {useEffect,useRef,useState} from 'react';
import {request,type SemanticStatus,type SemanticReceipt} from '../../bridge';
export function SemanticSettingsPane({connected,refreshRevision=0}:{connected:boolean;refreshRevision?:number}){
 const [status,setStatus]=useState<SemanticStatus|null>(null),[busy,setBusy]=useState(false),[error,setError]=useState(''),[receipt,setReceipt]=useState<SemanticReceipt|null>(null),generation=useRef(0);
 useEffect(()=>{const current=++generation.current;setStatus(null);setReceipt(null);setError('');setBusy(false);let timer:ReturnType<typeof setTimeout>;
  async function read(){try{const v=await request({kind:'get_semantic_status'});if(current!==generation.current)return;if(v.kind==='semantic_status'){setStatus(v);if(v.model_state==='checking'||v.building)timer=setTimeout(read,1000)}}catch(e){if(current===generation.current)setError((e as Error).message)}}
  if(connected)void read();return()=>{generation.current++;clearTimeout(timer)};
 },[connected,refreshRevision]);
 async function rebuild(){if(busy||!status?.can_rebuild)return;const current=generation.current;setBusy(true);setError('');setReceipt(null);try{
  const settings=await request({kind:'get_memory_settings'});if(settings.kind!=='memory_settings')throw Error('请刷新工作记忆设置。');
  const view=await request({kind:'rebuild_semantic_index',expected_policy:settings.settings.policy_revision});if(current!==generation.current)return;
  if(view.kind!=='semantic_rebuilt')throw Error('未能核对语义索引回执。');setReceipt(view.receipt);
 }catch(e){if(current===generation.current)setError((e as Error).message)}finally{if(current===generation.current){setBusy(false);const v=await request({kind:'get_semantic_status'}).catch(()=>null);if(current===generation.current&&v?.kind==='semantic_status')setStatus(v)}}}
 async function stop(){const current=generation.current;try{const v=await request({kind:'cancel_semantic_rebuild'});if(current===generation.current&&v.kind==='semantic_rebuild_cancelled'&&v.cleanup_pending)setError('正在等待本机处理退出。')}catch(e){if(current===generation.current)setError((e as Error).message)}}
 const labels:Record<string,string>={not_configured:'本机语义检索组件尚未配置',checking:'正在校验本机语义检索组件',failed:'本机语义检索组件未能就绪',ready:status?.indexed?'已有可用语义索引':'本机语义检索组件已就绪'};
 const tone=status?.model_state==='ready'?'positive':'warning';
 return <section className="semantic-settings" aria-labelledby="semantic-settings-title">
  <div className="settings-card-head">
   <div><h2 id="semantic-settings-title">本机语义检索</h2><p>在本机为获准保存的文字建立向量索引，加速问答召回。</p></div>
   <div className="setting-row-right">
    <span className="settings-pill" data-tone={tone} role="status">{!connected?'工作服务尚未连接':busy?'正在建立索引':status?labels[status.model_state]??'请刷新组件状态':'读取中'}</span>
    <button type="button" className="btn-secondary" disabled={!connected||!status?.can_rebuild||busy} onClick={rebuild}>{busy?'正在建立':'建立或更新'}</button>
    {busy&&<button type="button" className="btn-ghost" onClick={stop}>停止</button>}
   </div>
  </div>
  {receipt&&<p className="semantic-result muted" role="status">已为 {receipt.sources} 份资料建立 {receipt.vectors} 个检索片段。{receipt.pending_sources>0&&`另有 ${receipt.pending_sources} 份资料暂无可读文字。`}{receipt.partial_sources>0&&`其中 ${receipt.partial_sources} 份资料仍有内容缺口。`}</p>}
  <details className="settings-disclosure"><summary>索引范围说明</summary><div className="settings-disclosure-body"><p>索引仅覆盖获准保存的本机文字，不会自动确认资料中的事实，也不会开启采集或 Agent 的资料访问权限。</p></div></details>
  {error&&<p className="settings-error" role="alert">{error}</p>}
 </section>;
}

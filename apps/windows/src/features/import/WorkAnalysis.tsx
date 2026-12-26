import {useEffect,useRef,useState} from 'react';
import {request,type WorkSource,type WorkCandidatePreview,type WorkProcessingReceipt,type WorkUnderstandingStatus} from '../../bridge';
export function WorkAnalysis({input,connected,refreshRevision=0}:{input:WorkSource;connected:boolean;refreshRevision?:number}){
 const [status,setStatus]=useState<WorkUnderstandingStatus|null>(null),[busy,setBusy]=useState(false),[receipt,setReceipt]=useState<WorkProcessingReceipt|null>(null),[candidates,setCandidates]=useState<WorkCandidatePreview[]>([]),[error,setError]=useState('');
 const generation=useRef(0);
 useEffect(()=>{const ticket=++generation.current;setBusy(false);setReceipt(null);setCandidates([]);setError('');setStatus(null);async function load(){try{const v=await request({kind:'get_work_understanding_status'});if(ticket===generation.current&&v.kind==='work_understanding_status')setStatus(v)}catch(e){if(ticket===generation.current)setError((e as Error).message)}}if(connected)void load();return()=>{generation.current++}},[connected,refreshRevision,input.id,input.revision.revision_id]);
 useEffect(()=>{if(status?.model_state!=='checking'&&!(status?.model_state==='ready'&&status.owner_ready&&!status.can_process))return;const ticket=generation.current;const timer=setInterval(()=>{void request({kind:'get_work_understanding_status'}).then(v=>{if(ticket===generation.current&&v.kind==='work_understanding_status')setStatus(v)}).catch(()=>{})},1000);return()=>clearInterval(timer)},[status?.model_state,status?.owner_ready,status?.can_process]);
 async function analyze(){if(busy||!status?.can_process)return;const ticket=generation.current;setBusy(true);setError('');try{const policy=await request({kind:'get_memory_settings'});if(ticket!==generation.current)return;if(policy.kind!=='memory_settings')throw Error('未能核对本机记忆授权。');const v=await request({kind:'process_work_source',source:input.source,expected_revision:input.revision,expected_policy:policy.settings.policy_revision});if(ticket!==generation.current)return;if(v.kind!=='work_processed')throw Error('工作分析回执无法核对。');setReceipt(v.receipt);setCandidates(v.candidates)}catch(e){if(ticket===generation.current)setError((e as Error).message)}finally{if(ticket===generation.current)setBusy(false)}}
 async function stop(){try{const v=await request({kind:'cancel_work_source_analysis',source:input.source,expected_revision:input.revision});if(v.kind!=='work_cancelled')throw Error('停止回执无法核对。');if(v.cleanup_pending)setError('正在等待本机分析进程退出。')}catch(e){setError((e as Error).message)}}
 const modelMessages: Record<string,string> = {
  checking: '正在准备交办分析组件。',
  failed: '交办分析模型暂不可用，请核对模型设置和登录状态。',
  needs_permission: '请在「设置 → 模型与对话」允许当前模型使用相关长期记忆。',
  agent_unavailable: '当前代理未提供交办分析入口。',
  not_configured: '请在「设置 → 模型与对话」配置交办分析使用的模型。',
 };
 return <section className="work-analysis" aria-label="这份资料的交办分析"><h3>交办线索</h3>
  {status?.model && <p className="muted">{status.external ? `分析时会将获准的资料文字发送给 ${status.model}。` : `分析模型为 ${status.model}。`}</p>}
  <div className="import-actions"><button disabled={!connected||!status?.can_process||busy||!input.units} onClick={()=>void analyze()}>{busy?'正在分析交办':'分析这份资料的交办'}</button>{busy&&<button onClick={()=>void stop()}>停止交办分析</button>}</div>
  {status&&!status.owner_ready&&<p className="muted">{status.memory_enabled?'请先在「设置 → 个人与偏好 → 个人称呼与画像」填写你的称呼。':'请先开启工作记忆并填写你的称呼。'}</p>}{status?.model_state&&modelMessages[status.model_state]&&<p className="muted">{modelMessages[status.model_state]}</p>}
  {receipt&&<div className="work-analysis-result"><p role="status">本轮已分析 {receipt.processed_units} 个片段，另有 {receipt.skipped_units} 个片段尚未分析。{receipt.complete?'本轮交办分析完成。':'这份资料仍有未读取或未分析内容。'}</p><p>{candidates.length?`有 ${candidates.length} 项交办候选，需要核对是否属于当前工作。`:receipt.candidates>0?'已生成的候选已完成核对，可在待办中查看。':'本轮未形成交办候选。'}</p><ul>{candidates.map(c=><li key={c.id}><p>{c.goal}</p>{c.due_original&&<p className="muted">原话时间：{c.due_original}；日期含义待核对。</p>}<span className="muted">待核对交办背景、人物与时间</span></li>)}</ul></div>}
  {error&&<p className="settings-error" role="alert">{error}</p>}
 </section>
}

import {useEffect,useRef,useState} from 'react';
import {request,type CandidatePreview,type QueueView,type WorkTask,type TaskControl} from '../../bridge';
import './tasks.css';
import {TaskDeadlineEditor} from './TaskDeadlineEditor';
const states:Record<string,string>={awaiting_clarification:'待澄清',pending:'待处理',in_progress:'进行中',waiting_others:'等待他人',blocked:'受阻',awaiting_acceptance:'待验收',completed:'已完成',cancelled:'已取消'};
const accepted:Record<string,string>={unknown:'是否接受尚未确认',accepted:'已明确接受',declined:'已明确拒绝'};
export function TaskQueuePane({connected,refreshRevision=0,onChanged,focusTask=null}:{connected:boolean;refreshRevision?:number;onChanged:()=>Promise<void>;focusTask?:string|null}){
 const [queue,setQueue]=useState<QueueView|null>(null),[preview,setPreview]=useState<CandidatePreview|null>(null),[busy,setBusy]=useState(false),[error,setError]=useState(''),[confirmation,setConfirmation]=useState<{task:WorkTask;control:TaskControl}|null>(null),generation=useRef(0);
 const focusedRow=useRef<HTMLLIElement>(null);
 const focused=queue?.tasks.find(task=>task.id===focusTask)?.id;
 useEffect(()=>{if(focused)focusedRow.current?.focus()},[focused]);
 async function read(current:number,more=false){const v=await request({kind:'get_work_queue',task_after:more?queue?.next_task??null:null,candidate_after:more?queue?.next_candidate??null:null});if(current!==generation.current)return;if(v.kind!=='work_queue')throw Error('待办读取回执无法核对。');if(focusTask){const focused=await request({kind:'get_work_task',id:focusTask});if(current!==generation.current)return;if(focused.kind==='work_task')v.tasks=[focused.task,...v.tasks.filter(t=>t.id!==focused.task.id)]}setQueue(old=>more&&old?{...v,tasks:old.next_task?[...new Map([...old.tasks,...v.tasks].map(t=>[t.id,t])).values()]:old.tasks,candidates:old.next_candidate?[...new Map([...old.candidates,...v.candidates].map(c=>[c.id,c])).values()]:old.candidates,next_task:old.next_task?v.next_task:null,next_candidate:old.next_candidate?v.next_candidate:null}:v)}
 useEffect(()=>{const current=++generation.current;setQueue(null);setPreview(null);setConfirmation(null);setError('');setBusy(false);if(connected)void read(current).catch(e=>current===generation.current&&setError((e as Error).message));return()=>{generation.current++}},[connected,refreshRevision,focusTask]);
 async function run(work:(current:number)=>Promise<void>){if(busy)return;const current=generation.current;setBusy(true);setError('');try{await work(current)}catch(e){if(current===generation.current)setError((e as Error).message)}finally{if(current===generation.current)setBusy(false)}}
 function candidate(id:string,decision:'confirm'|'dismiss'){void run(async current=>{const v=await request({kind:'preview_task_candidate',candidate:id,decision});if(current!==generation.current)return;if(v.kind!=='task_candidate_preview')throw Error('交办核对预览无法核对。');setConfirmation(null);setPreview(v)})}
 function apply(){if(!preview)return;void run(async current=>{const v=await request({kind:'apply_task_candidate',token:preview.token});if(current!==generation.current)return;if(v.kind!=='task_candidate_applied')throw Error('交办核对保存回执无法核对。');setPreview(null);await read(current);await onChanged()})}
 function control(){if(!confirmation||!queue)return;void run(async current=>{const v=await request({kind:'control_work_task',task:confirmation.task.revision,control:confirmation.control,expected_policy:queue.policy_revision});if(current!==generation.current)return;if(v.kind!=='work_task_changed')throw Error('待办状态保存回执无法核对。');setConfirmation(null);await read(current);await onChanged()})}
 function choose(task:WorkTask,control:TaskControl){setPreview(null);setConfirmation({task,control})}
 const labels:Record<TaskControl,string>={snooze15_minutes:'15\u5206\u949f\u540e\u518d\u63d0\u9192',start:'开始处理',complete:'我确认已完成',cancel:'取消这项任务',reopen:'重新打开',accept:'确认已接受',decline:'确认已拒绝'};
 return <section className="task-queue" aria-labelledby="task-queue-title"><div className="task-heading"><h2 id="task-queue-title">待办与交办核对</h2><button disabled={!connected||busy} onClick={()=>void run(current=>read(current))}>刷新待办</button></div><p>任务状态与是否接受分别记录。资料中的交办线索先核对，再决定是否加入当前待办。</p>
  {error&&<p role="alert" className="settings-error">{error}</p>}
  {!connected&&<p className="muted">请先开启工作记忆并设置你的称呼。</p>}{connected&&!queue&&!error&&<p role="status">正在读取本机待办。</p>}
  {preview&&<div className="task-review-preview" role="region" aria-label="交办核对预览"><h3>{preview.decision==='confirm'?'确认当前工作':'忽略这条候选'}</h3><p>{preview.title}</p><blockquote>{preview.quote}</blockquote><p className="muted">依据：{preview.source_label}</p><ul>{preview.impacts.map((s,i)=><li key={i}>{s}</li>)}</ul><button disabled={busy} onClick={apply}>{preview.decision==='confirm'?'确认加入我的待办':'确认忽略'}</button><button disabled={busy} onClick={()=>setPreview(null)}>返回核对</button></div>}
  {confirmation&&<div className="task-control-preview" role="region" aria-label="待办状态核对"><h3>{labels[confirmation.control]}</h3><p>{confirmation.task.title}</p><p>{confirmation.control==='complete'?'这会记录你明确确认完成；不代表系统取得了交付或验收回执。':'这会保存你的明确状态选择，原话依据继续保留。'}</p><button disabled={busy} onClick={control}>确认保存状态</button><button disabled={busy} onClick={()=>setConfirmation(null)}>返回待办</button></div>}
  <h3>待核对交办</h3>{queue&&!queue.candidates.length&&<p className="muted">当前已读取范围内没有待核对候选。</p>}<ul className="candidate-list">{queue?.candidates.map(c=><li key={c.id}><h4>{c.title}</h4><p className="muted">{c.source_label}{c.due_original?` · 原话时间：${c.due_original}，日期含义待核对`:''}</p><button disabled={busy||!c.can_confirm} onClick={()=>candidate(c.id,'confirm')}>核对为当前工作</button><button disabled={busy} onClick={()=>candidate(c.id,'dismiss')}>忽略这条候选</button>{!c.can_confirm&&<p className="muted">涉及已有任务、人物或项目歧义，暂不能直接新建。</p>}</li>)}</ul>
  <h3>我的待办</h3>
  {queue&&!queue.tasks.length&&<p className="muted">当前已读取范围内没有待办。</p>}
  <ul className="work-task-list">{queue?.tasks.map(task=>(
   <li key={task.id} ref={task.id===focused?focusedRow:undefined} tabIndex={task.id===focused?-1:undefined} data-task-id={task.id}>
    <h4>{task.title}</h4>
    <p>{states[task.state]??'状态待核对'} · {accepted[task.acceptance]??'接受情况待核对'}</p>
    {task.read_only&&<p className="muted">迁移待办，原归属待核对。</p>}
    {task.due_original&&<p>{task.due_confirmed?'已核对期限':'来源中的期限'}：{task.due_original} · {task.due_display}</p>}
    {task.snoozed_until&&<p className="muted">稍后提醒：{new Date(task.snoozed_until.utc).toLocaleString('zh-CN')}，原截止日期不变。</p>}
    {!task.read_only&&<TaskDeadlineEditor task={task} disabled={!connected||busy} onSaved={onChanged}/>}
    <details><summary>原始要求</summary>{task.requirements.map((requirement,index)=><p key={index}>{requirement}</p>)}</details>
    {!task.read_only&&<div className="task-actions">
     {task.acceptance==='unknown'&&<><button disabled={busy} onClick={()=>choose(task,'accept')}>确认已接受</button><button disabled={busy} onClick={()=>choose(task,'decline')}>确认已拒绝</button></>}
     {['pending','awaiting_clarification'].includes(task.state)&&<button disabled={busy} onClick={()=>choose(task,'start')}>开始处理</button>}
     {!['completed','cancelled'].includes(task.state)&&<><button disabled={busy} onClick={()=>choose(task,'complete')}>我确认已完成</button><button disabled={busy} onClick={()=>choose(task,'snooze15_minutes')}>15分钟后再提醒</button><button disabled={busy} onClick={()=>choose(task,'cancel')}>取消这项任务</button></>}
     {['completed','cancelled'].includes(task.state)&&<button disabled={busy} onClick={()=>choose(task,'reopen')}>重新打开</button>}
    </div>}
   </li>
  ))}</ul>
  {queue&&(queue.next_task||queue.next_candidate)&&<button disabled={busy} onClick={()=>void run(current=>read(current,true))}>读取更多待办与候选</button>}
 </section>
}

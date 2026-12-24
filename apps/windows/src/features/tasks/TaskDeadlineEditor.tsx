import {useEffect,useRef,useState} from 'react';
import {request,type WorkTask} from '../../bridge';
function parts(value:string){
 if(/^\d{4}-\d{2}-\d{2}$/.test(value))return{date:value,time:''};
 const at=new Date(value);if(!Number.isFinite(at.getTime()))return{date:'',time:''};
 const values=Object.fromEntries(new Intl.DateTimeFormat('sv-SE',{timeZone:'Asia/Shanghai',year:'numeric',month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit',hourCycle:'h23'}).formatToParts(at).map(p=>[p.type,p.value]));
 return{date:`${values.year}-${values.month}-${values.day}`,time:`${values.hour}:${values.minute}`};
}
export function TaskDeadlineEditor({task,disabled,onSaved}:{task:WorkTask;disabled:boolean;onSaved:()=>Promise<void>}){
 const [editing,setEditing]=useState(false),[date,setDate]=useState(''),[time,setTime]=useState(''),[busy,setBusy]=useState(false),[error,setError]=useState(''),generation=useRef(0);
 useEffect(()=>{generation.current++;setEditing(false);setBusy(false);setError('');const value=parts(task.due_display);setDate(value.date);setTime(value.time);return()=>{generation.current++}},[task.revision.revision_id]);
 async function save(){if(busy||disabled||!date)return;const current=generation.current;setBusy(true);setError('');try{const p=await request({kind:'get_memory_settings'});if(current!==generation.current)return;if(p.kind!=='memory_settings')throw Error('期限授权尚未核对。');const result=await request({kind:'set_work_task_deadline',task:task.revision,date,time:time||null,expected_policy:p.settings.policy_revision});if(current!==generation.current)return;if(result.kind!=='work_task_changed')throw Error('期限修改回执尚未核对。');await onSaved()}catch(e){if(current===generation.current)setError((e as Error).message)}finally{if(current===generation.current)setBusy(false)}}
 return <div className="task-deadline-editor">{!editing?<button disabled={disabled||busy} onClick={()=>setEditing(true)}>{task.due_confirmed?'修改已核对期限':'核对或修改期限'}</button>:<form aria-label="核对任务期限" onSubmit={e=>{e.preventDefault();void save()}}><p>请按实际交办核对日期和钟点，时间按北京时间记录。留空钟点时只记录日期。</p><label>截止日期<input aria-label="截止日期" type="date" min="1900-01-01" max="9999-12-31" required value={date} disabled={disabled||busy} onChange={e=>setDate(e.target.value)}/></label><label>截止钟点（可选）<input aria-label="截止钟点（可选）" type="time" value={time} disabled={disabled||busy} onChange={e=>setTime(e.target.value)}/></label><p className="muted">明确保存的期限由你确认，后续识别和模型提案不会自动覆盖。</p><button type="submit" disabled={disabled||busy||!date}>{busy?'正在保存期限':'保存核对后的期限'}</button><button type="button" disabled={busy} onClick={()=>setEditing(false)}>返回待办</button></form>}{error&&<p role="alert">{error}</p>}</div>
}

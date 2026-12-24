import {createPortal} from 'react-dom';
import {useEffect,useRef,useState} from 'react';
import {request,type SystemReminderView} from '../../bridge';
import {subscribeStateChange} from '../../lib/useEventSync';
const delivery:Record<string,string>={pending:'正在发送',accepted_by_system:'系统已接收请求',blocked:'系统通知被禁用，提醒保留在这里',unavailable:'系统通知未能发出，提醒保留在这里',unknown:'系统展示结果未确认，未自动重发'};
export function SystemRemindersFeed({connected,open,memoryReady,refreshRevision,onTask,onSettings,onShow,onUnread,container}:{connected:boolean;open:boolean;memoryReady:boolean;refreshRevision:number;onTask:(id:string)=>void;onSettings:()=>void;onShow:()=>void;onUnread:(count:number)=>void;container:()=>HTMLElement|null}){
 const [value,setValue]=useState<SystemReminderView|null>(null),[error,setError]=useState(''),[busy,setBusy]=useState<string|null>(null);
 const generation=useRef(0),actions=useRef({onTask,onSettings,onShow});actions.current={onTask,onSettings,onShow};
 useEffect(()=>onUnread(connected?value?.status.unread??0:0),[connected,value?.status.unread,onUnread]);
 async function activate(token:string,g:number){
  try{const v=await request({kind:'open_system_reminder',token});if(g!==generation.current)return;if(v.kind!=='work_task')throw Error('提醒目标回执无法核对。');setError('');actions.current.onTask(v.task.id)}
  catch(e){if(g===generation.current){actions.current.onShow();setError((e as Error).message)}}
 }
 useEffect(()=>{
  const g=++generation.current;let timer:ReturnType<typeof setTimeout>|undefined;setValue(null);setError('');setBusy(null);
  async function read(){try{const v=await request({kind:'get_system_reminders',list:open});if(g!==generation.current)return;
   if(v.kind==='system_reminders')setValue(v);const target=await request({kind:'take_system_notification_activation'});if(g!==generation.current)return;if(target.kind==='system_reminder_activation'&&target.token){if(target.open_settings)actions.current.onSettings();else await activate(target.token,g)}
  }catch(e){if(g===generation.current)setError((e as Error).message)}finally{if(g===generation.current){const fast=open;timer=setTimeout(()=>{if(!document.hidden||fast)void read();else timer=setTimeout(()=>void read(),8000)},fast?1000:8000)}}}
  const unsub=connected?subscribeStateChange(['notifications','data'],()=>{clearTimeout(timer);void read()}):()=>{};
  if(connected)void read();return()=>{generation.current++;clearTimeout(timer);unsub()};
 },[connected,open,memoryReady,refreshRevision]);
 async function dismiss(token:string){if(busy)return;const g=generation.current;setBusy(token);try{const v=await request({kind:'dismiss_system_reminder',token});if(g===generation.current&&v.kind==='system_reminders')setValue(v)}catch(e){if(g===generation.current)setError((e as Error).message)}finally{if(g===generation.current)setBusy(null)}}
 if(!open||!connected)return null;
 const target=container();if(!target)return null;
 return createPortal(<section aria-label="到期与系统提醒列表" className="system-reminders-feed"><h3>到期与系统提醒</h3>
  {error&&<p role="alert">{error}</p>}
  {value&&!value.status.enabled&&<p className="muted">尚未开启到期与系统提醒，可在设置中开启。</p>}
  {!!value?.status.omitted&&<p role="status">另有 {value.status.omitted} 条提醒未列出，请在当前待办中核对。</p>}
  <ul>{value?.items.map(row=>{const readable=row.action==='open_settings'||memoryReady;return <li key={row.token} data-reminder-id={row.token}>
   <strong>{readable?row.title??'提醒所指记录已不可读取':'工作记忆已关闭'}</strong><p>{delivery[row.state]??'提醒状态待核对'}</p>
   {readable&&row.scheduled_at&&<p className="muted">{new Date(row.scheduled_at.utc).toLocaleString('zh-CN')}{row.date_only?' · 今日到期，未指定具体截止钟点':''}{row.outcome_unknown?' · 完成结果尚未确认':''}</p>}
   <div className="notice-actions">{row.action==='open_task'&&memoryReady&&<button disabled={!!busy} onClick={()=>void activate(row.token,generation.current)}>打开当前待办</button>}{row.action==='open_settings'&&<button onClick={()=>actions.current.onSettings()}>检查设置</button>}<button disabled={!!busy} onClick={()=>void dismiss(row.token)}>关闭这条提醒</button></div>
  </li>})}</ul>
 </section>,target);
}

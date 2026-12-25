import {useEffect,useMemo,useRef,useState} from 'react';
import {createPortal} from 'react-dom';
import {Bell,CheckCheck,X} from 'lucide-react';
import {request,type Notice,type NoticeSnapshot} from '../../bridge';
import {subscribeStateChange} from '../../lib/useEventSync';
import './notifications.css';
import {SystemRemindersFeed} from './SystemRemindersFeed';

const titles:Record<string,string>={
 import_processing:'资料读取',
 transcribing:'语音转录',
 organizing_memory:'记忆整理',
 analyzing_imports:'资料交办分析',
 agent_working:'正在处理你的工作',
 model_unavailable:'组件或模型需要检查',
 capture_failed:'采集需要检查',
 task_due:'任务到期',
};
const states:Record<string,string>={
 queued:'排队中',
 running:'处理中',
 waiting_input:'等待配置或补充资料',
 waiting_approval:'等待批准',
 cancelling:'正在停止',
 completed:'已完成',
 partial_failure:'部分已完成',
 failed:'未能完成',
 cancelled:'已取消',
};

type GroupedNotice = {
 lead: Notice;
 duplicates: Notice[];
 unreadCount: number;
};

export function NotificationCenter({connected,onAction,onOpenChange,systemConnected=false,memoryReady=false,refreshRevision=0,onTask=()=>{}}:{
 connected:boolean;
 onAction:(action:string)=>void;
 onOpenChange:(open:boolean)=>void;
 systemConnected?:boolean;
 memoryReady?:boolean;
 refreshRevision?:number;
 onTask?:(id:string)=>void;
}){
 const [snapshot,setSnapshot]=useState<NoticeSnapshot|null>(null),[open,setOpen]=useState(false),[error,setError]=useState('');
 const [reminderUnread,setReminderUnread]=useState(0);
 const [markingAll,setMarkingAll]=useState(false);
 const button=useRef<HTMLButtonElement>(null),region=useRef<HTMLDivElement>(null),closeButton=useRef<HTMLButtonElement>(null),generation=useRef(0);

 useEffect(()=>{
  const ticket=++generation.current;let timer:ReturnType<typeof setTimeout>|undefined;
  let hasActive=false;
  setSnapshot(null);setError('');setOpen(false);
  async function read(){
   try{
    const v=await request({kind:'get_notifications'});
    if(ticket!==generation.current)return;
    if(v.kind==='notifications'){
     hasActive=v.snapshot.items.some(n=>['queued','running','cancelling','waiting_approval'].includes(n.state));
     setSnapshot(old=>old&&old.revision>v.snapshot.revision?old:v.snapshot);
     setError('');
    }
   }catch(e){if(ticket===generation.current)setError((e as Error).message)}
   finally{
    if(ticket===generation.current){
     const fast=open||hasActive;
     timer=setTimeout(()=>{if(!document.hidden||fast)void read();else timer=setTimeout(()=>void read(),8000)},fast?1000:8000);
    }
   }
  }
  const unsub=connected?subscribeStateChange(['notifications','control','data'],()=>{clearTimeout(timer);void read()}):()=>{};
  if(connected)void read();
  return()=>{generation.current++;clearTimeout(timer);unsub()};
 },[connected]);

 useEffect(()=>{onOpenChange(open);if(open)closeButton.current?.focus()},[open,onOpenChange]);
 useEffect(()=>{
  if(!open)return;
  function key(e:KeyboardEvent){
   if(e.defaultPrevented||e.isComposing||e.keyCode===229)return;
   if(e.key==='Escape'){
    if(document.querySelector('dialog[open], [aria-modal="true"]'))return;
    e.preventDefault();
    e.stopPropagation();
    setOpen(false);
    requestAnimationFrame(()=>{button.current?.focus({preventScroll:true})});
   }
  }
  function outside(e:MouseEvent){
   if(button.current?.contains(e.target as Node))return;
   if(region.current&&!region.current.contains(e.target as Node))setOpen(false);
  }
  window.addEventListener('keydown',key,true);
  const t=setTimeout(()=>document.addEventListener('mousedown',outside),0);
  return()=>{clearTimeout(t);window.removeEventListener('keydown',key,true);document.removeEventListener('mousedown',outside)};
 },[open]);

 const grouped=useMemo<GroupedNotice[]>(()=>{
  if(!snapshot?.items.length)return [];
  const groups:GroupedNotice[]=[];
  const map=new Map<string,GroupedNotice>();
  for(const item of snapshot.items){
   const key=`${item.title}|${item.state}|${item.action??''}|${item.detail??''}|${item.total??''}|${item.completed??''}`;
   const existing=map.get(key);
   if(existing){
    existing.duplicates.push(item);
    if(!item.read)existing.unreadCount++;
   }else{
    const g:GroupedNotice={lead:item,duplicates:[item],unreadCount:item.read?0:1};
    map.set(key,g);
    groups.push(g);
   }
  }
  return groups;
 },[snapshot]);

 async function acknowledgeGroup(group:GroupedNotice,dismiss:boolean){
  const ticket=generation.current;
  try{
   let latestSnap:NoticeSnapshot|null=null;
   for(const n of group.duplicates){
    const v=await request({kind:'acknowledge_notification',id:n.id,dismiss});
    if(v.kind==='notifications')latestSnap=v.snapshot;
   }
   if(ticket===generation.current&&latestSnap){
    setSnapshot(old=>old&&old.revision>latestSnap!.revision?old:latestSnap);
    setError('');
   }
  }catch(e){if(ticket===generation.current)setError((e as Error).message)}
 }

 async function markAllRead(){
  if(!snapshot||markingAll)return;
  const unreadItems=snapshot.items.filter(n=>!n.read);
  if(!unreadItems.length)return;
  setMarkingAll(true);
  const ticket=generation.current;
  try{
   let latestSnap:NoticeSnapshot|null=null;
   for(const n of unreadItems){
    const v=await request({kind:'acknowledge_notification',id:n.id,dismiss:false});
    if(v.kind==='notifications')latestSnap=v.snapshot;
   }
   if(ticket===generation.current&&latestSnap){
    setSnapshot(old=>old&&old.revision>latestSnap!.revision?old:latestSnap);
    setError('');
   }
  }catch(e){if(ticket===generation.current)setError((e as Error).message)}
  finally{if(ticket===generation.current)setMarkingAll(false)}
 }

 const latest=grouped[0]?.lead;
 const dedupedUnread=grouped.filter(g=>g.unreadCount>0).length;
 const unread=dedupedUnread+reminderUnread;

 const panel=open?<div ref={region} id="notification-center" className="notification-center" role="region" aria-label="通知中心">
   <div className="notification-heading">
    <h2>通知{unread>0&&<span className="notification-heading-count">{unread}</span>}</h2>
    <div className="notification-heading-actions">
     {dedupedUnread>0&&<button type="button" className="notification-mark-all" disabled={markingAll} onClick={()=>void markAllRead()}><CheckCheck size={13} strokeWidth={1.8} aria-hidden="true"/><span>全部已读</span></button>}
     <button ref={closeButton} type="button" className="notification-close-btn" aria-label="关闭通知中心" onClick={()=>{setOpen(false);button.current?.focus()}}><X size={15} strokeWidth={1.8} aria-hidden="true"/></button>
    </div>
   </div>
   {error&&<p role="alert" className="settings-error">{error}</p>}
   {!connected&&<p className="muted">通知服务尚未连接。</p>}
   {snapshot&&!grouped.length&&!reminderUnread&&(
    <div className="notification-empty" role="status">
     <Bell size={18} strokeWidth={1.65} className="notification-empty-icon" aria-hidden="true"/>
     <strong>暂时没有通知</strong>
     <span>所有后台整理进度与提醒都会汇总在这里</span>
    </div>
   )}
   {!!snapshot?.omitted&&<p role="status" className="muted">另有 {snapshot.omitted} 次通知因容量限制未显示，请在对应任务中核对。</p>}
   <ul role="list" aria-label="工作通知列表">{grouped.map(group=>{
    const n=group.lead;
    const isUnread=group.unreadCount>0;
    const aggTotal=n.total!==null?group.duplicates.reduce((acc,d)=>acc+(d.total??0),0):null;
    const aggCompleted=n.total!==null?group.duplicates.reduce((acc,d)=>acc+(d.completed??0),0):0;
    return <li role="listitem" key={n.id} data-notice-id={n.id} aria-labelledby={`notice-title-${n.id} notice-state-${n.id}`} className={isUnread?'unread':'read'}>
     <div className="notice-top">
      <div className="notice-title-wrap">
       {isUnread&&<span className="notice-unread-dot" aria-hidden="true"/>}
       <strong id={`notice-title-${n.id}`}>{titles[n.title]||'工作通知'}{group.duplicates.length>1?` (${group.duplicates.length})`:''}</strong>
      </div>
      <span id={`notice-state-${n.id}`} className={`notice-state ${n.state}`}>{states[n.state]||n.state}{n.attempt>1?` · 第${n.attempt}次`:''}</span>
     </div>
     {n.detail&&<p className="notice-detail">{n.detail}</p>}
     {aggTotal!==null&&<p className="notice-progress" aria-label={`已处理 ${aggCompleted}，共 ${aggTotal}`}>{aggCompleted} / {aggTotal}</p>}
     <div className="notice-actions">
      {n.action&&<button type="button" className="notice-chip-primary" onClick={()=>{void acknowledgeGroup(group,false);onAction(n.action!);setOpen(false)}}>{n.action==='open_settings'?'检查设置':n.action==='open_imports'?'查看资料处理':n.action==='open_tasks'?'查看待办':'回到对话'}</button>}
      {isUnread&&<button type="button" className="notice-chip" onClick={()=>void acknowledgeGroup(group,false)}>已读</button>}
      <button type="button" className="notice-dismiss-btn" title="清除通知" aria-label={`关闭${titles[n.title]||'工作'}通知`} onClick={()=>void acknowledgeGroup(group,true)}><X size={13} strokeWidth={1.8} aria-hidden="true"/></button>
     </div>
    </li>;
   })}</ul>
  </div>:null;

 return <div className="notification-anchor">
  <SystemRemindersFeed connected={systemConnected} open={open} memoryReady={memoryReady} refreshRevision={refreshRevision} onUnread={setReminderUnread} container={()=>region.current} onTask={id=>{onTask(id);setOpen(false)}} onSettings={()=>{onAction('open_settings');setOpen(false)}} onShow={()=>setOpen(true)}/>
  <button ref={button} type="button" className="notification-bell" title={latest ? `${titles[latest.title]||'工作通知'} · ${latest.detail||states[latest.state]||latest.state}` : '通知中心'} aria-label={`通知${unread?`，${unread} 条未读`:''}`} aria-haspopup="dialog" aria-expanded={open} aria-controls="notification-center" onClick={()=>setOpen(v=>!v)}>
   <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="M6 16.5h12l-1.5-2.7V9.5a4.5 4.5 0 0 0-9 0v4.3L6 16.5Zm4 2.7a2.2 2.2 0 0 0 4 0"/></svg>
   {!!unread&&<span className="notification-count" aria-hidden="true">{unread>99?'99+':unread}</span>}
  </button>
  {panel&&(typeof document!=='undefined'?createPortal(panel,document.body):panel)}
 </div>;
}

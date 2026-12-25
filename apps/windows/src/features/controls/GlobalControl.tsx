import {useEffect,useRef,useState} from 'react';
import {request,type GlobalControlStatus} from '../../bridge';
import {subscribeStateChange} from '../../lib/useEventSync';
import './controls.css';
const labels:Record<string,string>={'pc-microphone':'麦克风','pc-computer-audio':'电脑音频','pc-screen':'工作窗口','phone-capture':'手机同步','local-processing':'后台处理','agent-execution':'助手执行'};
export function GlobalControl({connected,hasActiveCapture=true,refreshRevision=0,onChange}:{connected:boolean;hasActiveCapture?:boolean;refreshRevision?:number;onChange:()=>void}){
 const [state,setState]=useState<GlobalControlStatus|null>(null),[open,setOpen]=useState(false),[busy,setBusy]=useState(false),[error,setError]=useState('');
 const generation=useRef(0),latest=useRef(-1),changed=useRef(onChange),fastPoll=useRef(false);changed.current=onChange;
 const observed=useRef('');
 const accept=(value:GlobalControlStatus)=>{if(value.snapshot_revision<latest.current)return;latest.current=value.snapshot_revision;fastPoll.current=value.requested&&(!value.local_confirmed||value.persistence==='saving'||(value.blocked&&Boolean(value.phone_paired)&&value.endpoints.some(e=>e.id==='phone-capture'&&!e.confirmed)));setState(value);if(value.blocked)setOpen(true);else if(value.persistence==='saved')setOpen(false)};
 useEffect(()=>{const g=++generation.current;let timer:ReturnType<typeof setTimeout>|undefined;latest.current=-1;fastPoll.current=false;setError('');setBusy(false);
  async function poll(){try{const v=await request({kind:'get_global_control'});if(g!==generation.current)return;if(v.kind==='global_control')accept(v.control)}catch(e){if(g===generation.current)setError((e as Error).message)}finally{if(g===generation.current)timer=setTimeout(()=>{if(!document.hidden||fastPoll.current)void poll();else timer=setTimeout(()=>void poll(),10000)},fastPoll.current?500:10000)}}
  const unsub=connected?subscribeStateChange(['control'],()=>{clearTimeout(timer);void poll()}):()=>{};
  if(connected)void poll();else setState(null);
  return()=>{generation.current++;clearTimeout(timer);unsub()};
 },[connected,refreshRevision]);
 useEffect(()=>{if(!state)return;const key=JSON.stringify([state.version,state.blocked,state.persistence,state.endpoints.map(e=>[e.confirmed,e.capture_stopped])]);if(key!==observed.current){observed.current=key;changed.current()}},[state]);
 async function command(resume=false){if(!connected||busy||!state)return;const g=generation.current;setBusy(true);setOpen(true);setError('');try{const v=await request(resume?{kind:'resume_global_work',expected_version:state.version}:{kind:'emergency_stop'});if(g!==generation.current)return;if(v.kind!=='global_control')throw Error('停止回执尚未确认。');let latestControl=v.control;accept(latestControl);if(resume&&(latestControl.blocked||latestControl.persistence==='saving')){const deadline=Date.now()+3000;while(Date.now()<deadline&&g===generation.current){await new Promise(resolve=>setTimeout(resolve,60));const polled=await request({kind:'get_global_control'});if(g!==generation.current)return;if(polled.kind==='global_control'){latestControl=polled.control;accept(latestControl);if(!latestControl.blocked&&latestControl.persistence==='saved')break}}}if(resume&&!latestControl.blocked)setOpen(false);changed.current()}catch(e){if(g===generation.current)setError((e as Error).message)}finally{if(g===generation.current)setBusy(false)}}
 const title=state?.blocked?(state.local_confirmed?'本机已确认停止':'停止请求已发出，正在核对各端'):'上次停止请求';
 const idleStopDisabled=!state?.blocked&&!hasActiveCapture;
 const stopDisabled=!connected||!state||busy||state.blocked||idleStopDisabled;
 const visibleEndpoints=(state?.endpoints??[]).filter(e=>e.id!=='phone-capture'||Boolean(state?.phone_paired));
 return <div className="global-control">
  <button type="button" className="global-stop" aria-label="停止全部" title={state?.blocked?'已处于全部急停状态，请点击下方恢复后台与新工作':idleStopDisabled?'当前没有运行中的采集任务':'停止采集、后台处理与对话助手执行'} disabled={stopDisabled} onClick={()=>void command()}><svg className="control-glyph" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true"><rect x="3.5" y="3.5" width="9" height="9" rx="1.8"/></svg><span>停止全部</span></button>
  {(state?.requested||error)&&<button type="button" className="global-control-details" aria-expanded={open} onClick={()=>setOpen(!open)}>{state?.blocked?'查看停止状态':'上次停止状态'}</button>}
  {open&&<section className="global-control-panel global-stop-panel" aria-label="停止全部状态"><div className="global-control-heading"><strong>{title}</strong><button type="button" aria-label="收起停止状态" onClick={()=>setOpen(false)}>×</button></div>
   {state?.blocked&&<p className="global-stop-summary">新采集、新处理与助手请求已暂停。</p>}
   <ul className="global-control-receipt-grid">{visibleEndpoints.map(e=><li key={e.id} data-confirmed={e.confirmed?'true':'false'}><span>{labels[e.id]??'组件'}</span><span>{e.id==='phone-capture'
    ? (e.confirmed ? '已停采' : '待手机确认')
    : (e.confirmed?'已确认退出':e.capture_stopped?'收尾待确认':'等待回执')}</span></li>)}</ul>
   {state?.persistence==='saving'&&<p role="status">正在保存控制状态…</p>}
   {state?.persistence==='failed'&&<p role="alert">{state.recovery_required?'当前停止控制记录需要恢复，新工作保持暂停。':'控制状态保存失败，新工作保持暂停。可再次请求停止并核对。'}</p>}
   {state?.blocked&&<><button type="button" className="global-resume" disabled={busy||!state.local_confirmed||state.persistence!=='saved'} onClick={()=>void command(true)}>恢复后台与新工作</button><p className="muted global-stop-hint">{state.phone_paired?'采集来源可在设置中重新开启；手机停止仍需设备确认。':'采集来源可在设置中重新开启。'}</p></>}
   {error&&<p role="alert">{error}</p>}
  </section>}
 </div>
}

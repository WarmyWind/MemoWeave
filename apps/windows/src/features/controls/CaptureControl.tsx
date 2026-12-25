import {useEffect,useRef,useState} from 'react';
import {request,type CaptureControlStatus} from '../../bridge';
import {subscribeStateChange} from '../../lib/useEventSync';
import './controls.css';
const labels:Record<string,string>={'pc-microphone':'麦克风','pc-computer-audio':'电脑音频','pc-screen':'工作窗口','phone-capture':'手机同步'};
export function CaptureControl({connected,hasActiveCapture=true,emergencyStopped=false,refreshRevision=0,onChange}:{connected:boolean;hasActiveCapture?:boolean;emergencyStopped?:boolean;refreshRevision?:number;onChange:()=>void}){
 const [state,setState]=useState<CaptureControlStatus|null>(null),[open,setOpen]=useState(false),[busy,setBusy]=useState(false),[error,setError]=useState(''),[available,setAvailable]=useState(false);
 const generation=useRef(0),latest=useRef(-1),changed=useRef(onChange),observed=useRef(''),fastPoll=useRef(false);changed.current=onChange;
 const accept=(v:CaptureControlStatus)=>{if(v.snapshot_revision<latest.current)return;latest.current=v.snapshot_revision;fastPoll.current=v.paused&&!v.local_confirmed;setState(v);setAvailable(true);if(v.blocked_by_emergency||(!v.paused&&!v.endpoints.some(e=>e.included||e.error))){setOpen(false);setError('')}};
 useEffect(()=>{if(emergencyStopped){setOpen(false);setError('')}},[emergencyStopped]);
 useEffect(()=>{const g=++generation.current;let timer:ReturnType<typeof setTimeout>|undefined;latest.current=-1;fastPoll.current=false;setBusy(false);setError('');
  async function poll(){try{const v=await request({kind:'get_capture_control'});if(g!==generation.current)return;if(v.kind!=='capture_control')throw Error('采集状态尚未核对。');accept(v.control)}catch(e){if(g===generation.current){setAvailable(false);setError((e as Error).message)}}finally{if(g===generation.current)timer=setTimeout(()=>{if(!document.hidden||fastPoll.current)void poll();else timer=setTimeout(()=>void poll(),10000)},fastPoll.current?500:10000)}}
  const unsub=connected?subscribeStateChange(['control'],()=>{clearTimeout(timer);void poll()}):()=>{};
  if(connected)void poll();else{setState(null);setAvailable(false)}
  return()=>{generation.current++;clearTimeout(timer);unsub()};
 },[connected,emergencyStopped,refreshRevision]);
 useEffect(()=>{if(!state)return;const key=JSON.stringify([state.version,state.paused,state.blocked_by_emergency,state.endpoints.map(e=>[e.input_stopped,e.cleanup_finished,e.error])]);if(key!==observed.current){observed.current=key;changed.current()}},[state]);
 async function command(){if(!connected||!available||busy||!state)return;const g=generation.current;setBusy(true);setOpen(true);setError('');try{const v=await request(state.paused?{kind:'resume_paused_capture',expected_version:state.version}:{kind:'pause_all_capture'});if(g!==generation.current)return;if(v.kind!=='capture_control')throw Error('采集回执尚未核对。');accept(v.control);changed.current()}catch(e){if(g===generation.current)setError((e as Error).message)}finally{if(g===generation.current)setBusy(false)}}
 const isEmergency=emergencyStopped||Boolean(state?.blocked_by_emergency);
 const waiting=state?.paused&&!state.local_confirmed;
 const idleDisabled=!state?.paused&&!hasActiveCapture;
 const visibleEndpoints=(state?.endpoints??[]).filter(e=>e.id!=='phone-capture'||Boolean(state?.phone_paired));
 const showDetails=!isEmergency&&(state?.paused||state?.endpoints.some(e=>e.error)||Boolean(error));
 return <div className="capture-control">
  <button type="button" className="capture-command" aria-label={state?.paused?'恢复已暂停采集':'统一暂停采集'} title={isEmergency?'当前已急停，请先恢复后台与新工作':idleDisabled?'当前没有运行中的采集任务':state?.paused?'只恢复此次统一暂停前运行的来源':'暂停采集，保留已缓存内容的处理'} disabled={!connected||!available||!state||busy||waiting||isEmergency||idleDisabled} onClick={()=>void command()}>{state?.paused?<svg className="control-glyph" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true"><path d="M5 3.4c0-.5.6-.8 1-.5l7 4.6c.4.2.4.8 0 1l-7 4.6c-.4.3-1 0-1-.5V3.4Z"/></svg>:<svg className="control-glyph" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true"><rect x="4" y="3.2" width="2.8" height="9.6" rx="1"/><rect x="9.2" y="3.2" width="2.8" height="9.6" rx="1"/></svg>}{state?.paused?'恢复采集':'暂停采集'}</button>
  {showDetails&&<button type="button" className="capture-details" aria-label="查看采集控制状态" aria-expanded={open} onClick={()=>setOpen(!open)}>状态</button>}
  {open&&!isEmergency&&<section className="global-control-panel capture-control-panel" aria-label="统一采集控制状态"><div className="global-control-heading"><strong>{state?.paused?(waiting?'暂停请求已发出，正在核对':'本机采集已暂停'):'采集控制结果'}</strong><button type="button" aria-label="收起采集控制状态" onClick={()=>setOpen(false)}>×</button></div>
   <p>统一恢复只尝试恢复此次暂停前运行的本机来源，逐一核对原权限。已缓存内容可以继续在本机处理。</p>
   <ul>{visibleEndpoints.map(e=><li key={e.id}><span>{labels[e.id]??'来源'}</span><span>{e.id==='phone-capture'
    ? (e.error ?? (!state?.paused ? '当前无统一暂停请求' : !e.included ? '未纳入本次暂停' : e.input_stopped ? '已确认停采' : '等待手机停采回执'))
    : (e.error ?? (!e.included?'未纳入此次恢复':state?.paused?(e.cleanup_finished?'已停采并完成收尾':e.input_stopped?'已停采，收尾中':'等待实际停采回执'):'恢复请求已处理，请核对来源状态'))}
    {e.included&&state?.paused&&e.audio_stop_receipt&&<> · <time dateTime={e.audio_stop_receipt.stopped_at}>{new Date(e.audio_stop_receipt.stopped_at).toLocaleString('zh-CN',{hour12:false})}</time>{e.audio_stop_receipt.last_captured_sequence>0&&<> · <span className="capture-seq-chip">分片 {e.audio_stop_receipt.last_captured_sequence}</span></>}</>}
   </span></li>)}</ul>
   {waiting&&<p role="status">本机来源实际停采和收尾确认后可恢复。</p>}
   {error&&<p role="alert">{error}</p>}
  </section>}
 </div>
}

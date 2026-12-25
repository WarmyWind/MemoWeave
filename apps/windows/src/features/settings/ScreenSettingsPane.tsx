import {useEffect,useRef,useState} from 'react';
import {RefreshCw} from 'lucide-react';
import {request,type ScreenStatus,type ScreenWindowOption} from '../../bridge';
import {InlineAlert} from '../../components/ui/InlineAlert';
import {UiSelect} from '../../components/ui/Select';
import {getScreenPickerCache,setScreenPickerCache} from '../../lib/settingsCache';

export function ScreenSettingsPane({connected,refreshRevision=0,onChanged,onResumeGlobalWork,onOpenPerception}:{connected:boolean;refreshRevision?:number;onChanged:()=>Promise<void>;onResumeGlobalWork?:()=>Promise<void>;onOpenPerception?:()=>void}){
 const cached=getScreenPickerCache();
 const [status,setStatus]=useState<ScreenStatus|null>(null);
 const [choices,setChoices]=useState<ScreenWindowOption[]>(cached.options);
 const [selected,setSelected]=useState(cached.selected);
 const [policy,setPolicy]=useState<number|null>(cached.policy);
 const [busy,setBusy]=useState(false),[error,setError]=useState(''),generation=useRef(0);

 useEffect(()=>{
  setScreenPickerCache({options:choices,policy,selected});
 },[choices,policy,selected]);

 useEffect(()=>{
  const current=++generation.current;
  setBusy(false);setError('');
  let timer:ReturnType<typeof setTimeout>;
  async function read(){
   try{
    const v=await request({kind:'get_screen_capture_status'});
    if(current!==generation.current)return;
    if(v.kind==='screen_capture_status'){
     setStatus(v);
     if(v.model_state==='checking'||(v.input&&!v.input.input_stopped))timer=setTimeout(read,1000);
    }
   }catch(e){if(current===generation.current)setError((e as Error).message)}
  }
  async function syncWindowsSilently(){
   try{
    const v=await request({kind:'list_screen_windows'});
    if(current!==generation.current||v.kind!=='screen_windows')return;
    const prevCache=getScreenPickerCache();
    const prevOption=prevCache.options.find(o=>o.id===prevCache.selected);
    setChoices(v.options);
    setPolicy(v.policy_revision);
    setSelected(prev=>{
     if(!prev)return '';
     if(v.options.some(o=>o.id===prev))return prev;
     if(prevOption){
      const matched=v.options.find(o=>o.label===prevOption.label);
      if(matched)return matched.id;
     }
     return '';
    });
   }catch{
    // user can click refresh manually
   }
  }
  if(connected){
   void read();
   void syncWindowsSilently();
  }
  return()=>{generation.current++;clearTimeout(timer)};
 },[connected,refreshRevision]);

 async function refresh(){
  if(busy)return;
  const current=generation.current;setBusy(true);setError('');
  try{
   const v=await request({kind:'list_screen_windows'});
   if(current!==generation.current)return;
   if(v.kind!=='screen_windows')throw Error('窗口列表尚未核对。');
   setChoices(v.options);setPolicy(v.policy_revision);
   setSelected(prev=>v.options.some(o=>o.id===prev)?prev:'');
  }catch(e){if(current===generation.current)setError((e as Error).message)}
  finally{if(current===generation.current)setBusy(false)}
 }
 async function change(stop=false){
  if(busy||(!stop&&!selected))return;
  const current=generation.current;setBusy(true);setError('');
  try{
   if(stop){
    const v=await request({kind:'stop_screen_capture'});
    if(current!==generation.current)return;
    if(v.kind!=='screen_capture_status')throw Error('窗口控制回执尚未核对。');
    setStatus(v);await onChanged();
    return;
   }
   let selectionId=selected;
   let expectedPolicy=policy;
   const chosenMeta=choices.find(c=>c.id===selected);
   if(!expectedPolicy){
    const fresh=await request({kind:'list_screen_windows'});
    if(current!==generation.current)return;
    if(fresh.kind!=='screen_windows')throw Error('窗口列表尚未核对。');
    setChoices(fresh.options);setPolicy(fresh.policy_revision);
    expectedPolicy=fresh.policy_revision;
    if(!fresh.options.some(o=>o.id===selectionId)&&chosenMeta){
     const remapped=fresh.options.find(o=>o.label===chosenMeta.label);
     if(remapped){selectionId=remapped.id;setSelected(remapped.id)}
    }
   }
   let v;
   try{
    v=await request({kind:'start_screen_window',selection:selectionId,expected_policy:expectedPolicy});
   }catch(firstError){
    const code=(firstError as{code?:string}).code??'';
    const msg=(firstError as Error).message??'';
    const staleSelection=code==='screen_window_unavailable'||code==='settings_changed'||code==='policy_changed'||code==='stale_policy'||msg.includes('重新选择')||msg.includes('变化')||msg.includes('失效');
    if(!staleSelection||!chosenMeta)throw firstError;
    const fresh=await request({kind:'list_screen_windows'});
    if(current!==generation.current)return;
    if(fresh.kind!=='screen_windows')throw firstError;
    setChoices(fresh.options);setPolicy(fresh.policy_revision);
    const remapped=fresh.options.find(o=>o.id===selectionId)??fresh.options.find(o=>o.label===chosenMeta.label);
    if(!remapped)throw firstError;
    setSelected(remapped.id);
    v=await request({kind:'start_screen_window',selection:remapped.id,expected_policy:fresh.policy_revision});
   }
   if(current!==generation.current)return;
   if(v.kind!=='screen_capture_status')throw Error('窗口控制回执尚未核对。');
   setStatus(v);await onChanged();
  }catch(e){if(current===generation.current)setError((e as Error).message)}
  finally{if(current===generation.current)setBusy(false)}
 }
 async function pause(resume=false){
  if(busy)return;
  const current=generation.current;setBusy(true);setError('');
  try{
   const memory=resume?await request({kind:'get_memory_settings'}):null;
   if(current!==generation.current)return;
   if(resume&&memory?.kind!=='memory_settings')throw Error('当前窗口权限尚未核对。');
   const policyRevision=memory?.kind==='memory_settings'?memory.settings.policy_revision:0;
   const v=await request(resume?{kind:'resume_screen_capture',expected_policy:policyRevision}:{kind:'pause_screen_capture'});
   if(current!==generation.current)return;
   if(v.kind!=='screen_capture_status')throw Error('窗口控制回执尚未核对。');
   setStatus(v);await onChanged();
  }catch(e){if(current===generation.current)setError((e as Error).message)}
  finally{if(current===generation.current)setBusy(false)}
 }
 async function resumeGlobalWork(){
  if(onResumeGlobalWork){setError('');await onResumeGlobalWork();return}
  if(busy)return;
  const current=generation.current;setBusy(true);setError('');
  try{
   const g=await request({kind:'get_global_control'});
   if(current!==generation.current||g.kind!=='global_control')throw Error('无法核对当前停止状态。');
   if(g.control.blocked){
    const resumed=await request({kind:'resume_global_work',expected_version:g.control.version});
    if(current!==generation.current)return;
    if(resumed.kind==='global_control'&&(resumed.control.blocked||resumed.control.persistence==='saving')){
     const deadline=Date.now()+3000;
     while(Date.now()<deadline&&current===generation.current){
      await new Promise(resolve=>setTimeout(resolve,60));
      const polled=await request({kind:'get_global_control'});
      if(polled.kind==='global_control'&&!polled.control.blocked&&polled.control.persistence==='saved')break;
     }
    }
   }
   await onChanged();
  }catch(e){if(current===generation.current)setError((e as Error).message)}
  finally{if(current===generation.current)setBusy(false)}
 }
 const labels:Record<string,string>={paused:'窗口采集已暂停',pausing:'暂停请求已发出，正在等待输入及处理退出',waiting_window:'等待所选窗口在前台完整可见',observing:'正在观察可见内容',processing:'正在本机识别文字',stopped:'窗口输入已停止',storage_blocked:'资料库空间核对未通过，采集已停止',unavailable:'窗口已失效，需重新选择'};
 const ocrReady=status&&status.worker_ready&&status.model_state==='ready';
 return <section className="screen-settings" aria-labelledby="screen-settings-title">
  <div className="settings-card-head">
   <div><h2 id="screen-settings-title">工作窗口感知</h2><p>只观察所选窗口在前台且未遮挡的可见文字，截图识别后即清理。</p></div>
   <div style={{display:'inline-flex',alignItems:'center',gap:6,flexShrink:0}}>
    {onOpenPerception&&<button type="button" className="pcp-jump-btn" onClick={onOpenPerception}>白名单与时段 →</button>}
    {status&&<span className="settings-pill" data-tone={ocrReady?'positive':'warning'} role="status">{ocrReady?'识别组件就绪':status.model_state==='checking'?'正在校验识别组件':'识别组件未就绪'}</span>}
   </div>
  </div>
  <div className="capture-picker-row">
   <UiSelect
    ariaLabel="工作窗口"
    disabled={!connected||busy||!choices.length}
    value={selected}
    onValueChange={setSelected}
    placeholder={choices.length?'请选择允许观察的窗口':'点击右侧刷新读取当前可见窗口'}
    options={[
     {value:'',label:choices.length?'请选择允许观察的窗口':'点击右侧刷新读取当前可见窗口'},
     ...choices.map(c=>({value:c.id,label:c.label})),
    ]}
   />
   <button type="button" className="btn-ghost btn-refresh-icon" aria-label="刷新工作窗口列表" title="刷新工作窗口列表" disabled={!connected||busy} onClick={refresh}><RefreshCw size={15} strokeWidth={1.75} aria-hidden="true"/></button>
   <button type="button" className="btn-primary" aria-label="开启所选窗口感知" disabled={!connected||busy||!selected||status?.model_state!=='ready'||!status.worker_ready} onClick={()=>void change()}>开启</button>
  </div>
  {status&&(!status.worker_ready||status.model_state!=='ready')&&<div style={{marginTop:10}}><InlineAlert tone="warning" role="status" message={status.model_state==='checking'?'正在校验本机文字识别组件…':'窗口采集或本机文字识别组件尚未就绪。若使用轻量安装包，请前往「系统维护与迁移 → 运行组件」一键下载补齐。'}/></div>}
  {status?.input&&<div className="capture-status-card" data-screen-input>
   <div className="capture-status-head">
    <div className="capture-status-title">
     <h3>{status.input.label}</h3>
     <span className="settings-pill" data-tone={status.input.state==='observing'||status.input.state==='processing'?'positive':status.input.state==='unavailable'||status.input.state==='storage_blocked'?'warning':undefined}>{status.input.cleanup_pending?'收尾中':labels[status.input.state]??'状态待核对'}</span>
    </div>
    <div className="capture-status-actions">
     {!status.input.input_stopped&&status.input.state!=='pausing'&&<button type="button" className="btn-secondary" disabled={busy} onClick={()=>void pause()}>暂停</button>}
     {status.input.state==='paused'&&status.input.input_stopped&&!status.input.cleanup_pending&&<button type="button" className="btn-secondary" disabled={busy} onClick={()=>void pause(true)}>恢复</button>}
     {(!status.input.input_stopped||status.input.state==='paused')&&<button type="button" className="btn-secondary" disabled={busy} onClick={()=>void change(true)}>停止</button>}
    </div>
   </div>
   <p className="capture-status-meta">已采样 {status.input.frames} 帧，保存 {status.input.stored_frames} 份来源，整理 {status.input.parsed_frames} 份文字{status.input.processing_failures>0?`，另有 ${status.input.processing_failures} 项待整理（空闲且模型就绪时自动补齐）`:''}。</p>
  </div>}
  <details className="settings-disclosure"><summary>观察规则与隐私说明</summary><div className="settings-disclosure-body"><p>只观察所选窗口在前台且可核实未遮挡的可见内容。选择后请切回该窗口工作；切到其他窗口、最小化或遮挡时暂停取帧，回到该窗口后重新核对。普通截图最多保留五分钟，文字识别后提前清理；文字独立按保留设置管理。锁屏、窗口失效或关闭工作记忆后需重新开启。当前仅支持完整位于单个显示器的窗口。</p></div></details>
  {error&&<div style={{marginTop:10}}><InlineAlert message={error} actionLabel={error.includes('新工作已暂停')?'恢复后台与新工作':undefined} onAction={error.includes('新工作已暂停')?()=>void resumeGlobalWork():undefined} onDismiss={()=>setError('')}/></div>}
 </section>;
}

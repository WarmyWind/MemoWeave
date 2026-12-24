import {useEffect,useMemo,useRef,useState} from 'react';
import {Activity,ArrowUpRight,CheckCircle2,RefreshCw,Sparkles} from 'lucide-react';
import {toast} from 'sonner';
import {
 cleanupShortNoiseAudio,
 getPerceptionPolicy,
 request,
 runMicSelfCheck,
 savePerceptionPolicy,
 type AudioInputKind,
 type AudioInputOption,
 type AudioKnowledgeActivity,
 type AudioSensitivityPreset,
 type AudioStatus,
 type MicSelfCheckResult,
 type PerceptionPolicy,
} from '../../bridge';
import {InlineAlert} from '../../components/ui/InlineAlert';
import {UiSelect} from '../../components/ui/Select';
import {UiSwitch} from '../../components/ui/Switch';
import {getAudioPickerCache,setAudioPickerCache} from '../../lib/settingsCache';
import {
 AUDIO_PIPELINE_STEPS,
 formatAudioActivityExcerpt,
 formatAudioActivityStage,
 formatAudioDurationShort,
 formatRelativeAudioTime,
 mergeAudioActivities,
 resolveAudioPipelineStep,
 sanitizeAudioActivityText,
 shouldShowAudioActivityDetail,
} from '../audio/audioActivityHelpers';
import {AUDIO_SENSITIVITY_PRESETS,formatDbValue,MIC_SELF_CHECK_VERDICT_META} from '../audio/audioHelpers';
import {LiveAudioMeterBar,QuickVoiceBookmarkBar} from '../audio/LiveAudioMeterBar';

export function AudioSettingsPane({
 connected,
 memoryReady=true,
 emergencyStopped=false,
 refreshRevision=0,
 recentActivities=[],
 initialAudioStatus=null,
 onChanged,
 onResumeGlobalWork,
 onOpenMemory,
 onOpenPerception,
 onOpenEvent,
 onOpenGraphNode,
 onOpenAudioAttribution,
}:{
 connected:boolean;
 memoryReady?:boolean;
 emergencyStopped?:boolean;
 refreshRevision?:number;
 recentActivities?:AudioKnowledgeActivity[];
 initialAudioStatus?:AudioStatus|null;
 onChanged:()=>Promise<void>;
 onResumeGlobalWork?:()=>Promise<void>;
 onOpenMemory?:()=>void;
 onOpenPerception?:()=>void;
 onOpenEvent?:(eventId:string)=>void;
 onOpenGraphNode?:(nodeId:string)=>void;
 onOpenAudioAttribution?:()=>void;
}){
 const cached=getAudioPickerCache();
 const [status,setStatus]=useState<AudioStatus|null>(initialAudioStatus);
 const [choices,setChoices]=useState<AudioInputOption[]>(cached.options);
 const [selected,setSelected]=useState(cached.selected);
 const [policy,setPolicy]=useState<number|null>(cached.policy);
 const [matchVoice,setMatchVoice]=useState(cached.matchVoice);
 const [perceptionPolicy,setPerceptionPolicy]=useState<PerceptionPolicy|null>(null);
 const [sensitivityBusy,setSensitivityBusy]=useState(false);
 const [selfCheckBusy,setSelfCheckBusy]=useState(false);
 const [selfCheckResult,setSelfCheckResult]=useState<MicSelfCheckResult|null>(null);
 const [busy,setBusy]=useState(false),[cleaningNoise,setCleaningNoise]=useState(false),[noiseCleanupSummary,setNoiseCleanupSummary]=useState<string>(''),[error,setError]=useState(''),generation=useRef(0);

 useEffect(()=>{
  setAudioPickerCache({options:choices,policy,selected,matchVoice});
 },[choices,policy,selected,matchVoice]);

 useEffect(()=>{
  const current=++generation.current;
  setBusy(false);setError('');
  let timer:ReturnType<typeof setTimeout>;
  async function read(){
   try{
    const v=await request({kind:'get_audio_capture_status'});
    if(current!==generation.current)return;
    if(v.kind==='audio_capture_status'){
     setStatus(v);
     const fastPoll=v.model_state==='checking'||v.proactive_enabled||v.processing_stage==='transcribing'||v.processing_stage==='filing'||v.inputs.some(i=>!i.input_stopped||i.cleanup_pending);
     if(fastPoll)timer=setTimeout(read,1000);
    }
   }catch(e){if(current===generation.current)setError((e as Error).message)}
  }
  async function syncInputsSilently(){
   try{
    const v=await request({kind:'list_audio_inputs'});
    if(current!==generation.current||v.kind!=='audio_inputs')return;
    const prevCache=getAudioPickerCache();
    const prevOption=prevCache.options.find(o=>o.id===prevCache.selected);
    setChoices(v.options);
    setPolicy(v.policy_revision);
    setSelected(prev=>{
     if(!prev)return '';
     if(v.options.some(o=>o.id===prev))return prev;
     if(prevOption){
      const matched=v.options.find(o=>o.label===prevOption.label&&o.input===prevOption.input)
       ??v.options.find(o=>o.label===prevOption.label);
      if(matched)return matched.id;
     }
     return '';
    });
   }catch{
    // non-fatal; user can still click refresh
   }
  }
  if(connected){
   void read();
   void syncInputsSilently();
   void getPerceptionPolicy().then(p=>{if(current===generation.current)setPerceptionPolicy(p)}).catch(()=>{});
  }
  return()=>{generation.current++;clearTimeout(timer)};
 },[connected,refreshRevision]);

 async function handleSensitivityChange(nextPreset:AudioSensitivityPreset){
  if(!connected||sensitivityBusy)return;
  setSensitivityBusy(true);setError('');
  try{
   const base=perceptionPolicy??await getPerceptionPolicy();
   const saved=await savePerceptionPolicy({...base,audio_sensitivity:nextPreset},base.revision);
   setPerceptionPolicy(saved);
   const meta=AUDIO_SENSITIVITY_PRESETS.find(p=>p.id===nextPreset);
   toast.success(`已切换收音灵敏度：${meta?.label??nextPreset}`);
  }catch(e){
   const msg=(e as Error).message||'更新收音灵敏度失败';
   setError(msg);
   toast.error(msg);
  }finally{
   setSensitivityBusy(false);
  }
 }

 async function handleMicSelfCheck(){
  if(!connected||selfCheckBusy)return;
  setSelfCheckBusy(true);setError('');
  try{
   const result=await runMicSelfCheck(2000);
   setSelfCheckResult(result);
   const verdict=MIC_SELF_CHECK_VERDICT_META[result.verdict];
   if(verdict.tone==='positive')toast.success(`麦克风自检完成：${verdict.label}`);
   else toast.warning(`麦克风自检：${verdict.label}`);
  }catch(e){
   const msg=(e as Error).message||'麦克风自检失败';
   setError(msg);
   toast.error(msg);
  }finally{
   setSelfCheckBusy(false);
  }
 }

 async function refresh(){
  if(busy)return;
  const current=generation.current;setBusy(true);setError('');
  try{
   const v=await request({kind:'list_audio_inputs'});
   if(current!==generation.current)return;
   if(v.kind!=='audio_inputs')throw Error('未能核对本机音频列表。');
   setChoices(v.options);setPolicy(v.policy_revision);
   setSelected(prev=>v.options.some(o=>o.id===prev)?prev:'');
   setMatchVoice(false);
  }catch(e){if(current===generation.current)setError((e as Error).message)}
  finally{if(current===generation.current)setBusy(false)}
 }
 async function change(input?:AudioInputKind){
  if(busy||(!input&&!selected))return;
  const current=generation.current;setBusy(true);setError('');
  try{
   if(input){
    const v=await request({kind:'stop_audio_input',input});
    if(current!==generation.current)return;
    if(v.kind!=='audio_capture_status')throw Error('音频控制回执无法核对。');
    setStatus(v);await onChanged();
    return;
   }
   let selectionId=selected;
   let expectedPolicy=policy;
   const chosenMeta=choices.find(c=>c.id===selected);
   if(!expectedPolicy){
    const fresh=await request({kind:'list_audio_inputs'});
    if(current!==generation.current)return;
    if(fresh.kind!=='audio_inputs')throw Error('未能核对本机音频列表。');
    setChoices(fresh.options);setPolicy(fresh.policy_revision);
    expectedPolicy=fresh.policy_revision;
    if(!fresh.options.some(o=>o.id===selectionId)&&chosenMeta){
     const remapped=fresh.options.find(o=>o.label===chosenMeta.label&&o.input===chosenMeta.input)
      ??fresh.options.find(o=>o.label===chosenMeta.label);
     if(remapped){selectionId=remapped.id;setSelected(remapped.id)}
    }
   }
   let v;
   try{
    v=await request({kind:matchVoice?'start_isolated_voice_input':'start_audio_input',selection:selectionId,expected_policy:expectedPolicy});
   }catch(firstError){
    const code=(firstError as{code?:string}).code??'';
    const msg=(firstError as Error).message??'';
    const staleSelection=code==='audio_input_unavailable'||code==='settings_changed'||code==='policy_changed'||code==='stale_policy'||msg.includes('重新选择')||msg.includes('变化')||msg.includes('失效');
    if(!staleSelection||!chosenMeta)throw firstError;
    const fresh=await request({kind:'list_audio_inputs'});
    if(current!==generation.current)return;
    if(fresh.kind!=='audio_inputs')throw firstError;
    setChoices(fresh.options);setPolicy(fresh.policy_revision);
    const remapped=fresh.options.find(o=>o.id===selectionId)
     ??fresh.options.find(o=>o.label===chosenMeta.label&&o.input===chosenMeta.input)
     ??fresh.options.find(o=>o.label===chosenMeta.label);
    if(!remapped)throw firstError;
    setSelected(remapped.id);
    v=await request({kind:matchVoice?'start_isolated_voice_input':'start_audio_input',selection:remapped.id,expected_policy:fresh.policy_revision});
   }
   if(current!==generation.current)return;
   if(v.kind!=='audio_capture_status')throw Error('音频控制回执无法核对。');
   setStatus(v);await onChanged();
  }catch(e){if(current===generation.current)setError((e as Error).message)}
  finally{if(current===generation.current)setBusy(false)}
 }
 async function pause(input:AudioInputKind,resume=false){
  if(busy)return;
  const current=generation.current;setBusy(true);setError('');
  try{
   const memory=resume?await request({kind:'get_memory_settings'}):null;
   if(current!==generation.current)return;
   if(resume&&memory?.kind!=='memory_settings')throw Error('当前音频权限尚未核对。');
   const policyRevision=memory?.kind==='memory_settings'?memory.settings.policy_revision:0;
   const v=await request(resume?{kind:'resume_audio_input',input,expected_policy:policyRevision}:{kind:'pause_audio_input',input});
   if(current!==generation.current)return;
   if(v.kind!=='audio_capture_status')throw Error('音频回执无法核对。');
   setStatus(v);await onChanged();
  }catch(e){if(current===generation.current)setError((e as Error).message)}
  finally{if(current===generation.current)setBusy(false)}
 }
 async function toggleProactive(enabled:boolean){
  if(busy)return;
  if(enabled&&!memoryReady){
   setError('需先开启本机工作记忆，才能启用主动感知收音。');
   return;
  }
  const current=generation.current;setBusy(true);setError('');
  try{
   let expectedPolicy=policy;
   if(!expectedPolicy){
    const memory=await request({kind:'get_memory_settings'});
    if(current!==generation.current)return;
    if(memory.kind==='memory_settings')expectedPolicy=memory.settings.policy_revision;
   }
   const chosenMic=choices.find(c=>c.id===selected&&c.input==='microphone');
   const preferredLabel=chosenMic?.label??status?.preferred_microphone??null;
   let v;
   try{
    v=await request({kind:'set_proactive_audio',enabled,preferred_label:preferredLabel,expected_policy:expectedPolicy??0});
   }catch(firstError){
    const code=(firstError as{code?:string}).code??'';
    const msg=(firstError as Error).message??'';
    if(code!=='settings_changed'&&code!=='policy_changed'&&code!=='stale_policy'&&!msg.includes('授权版本已变化'))throw firstError;
    const memory=await request({kind:'get_memory_settings'});
    if(current!==generation.current||memory.kind!=='memory_settings')throw firstError;
    setPolicy(memory.settings.policy_revision);
    v=await request({kind:'set_proactive_audio',enabled,preferred_label:preferredLabel,expected_policy:memory.settings.policy_revision});
   }
   if(current!==generation.current)return;
   if(v.kind!=='audio_capture_status')throw Error('主动感知回执无法核对。');
   setStatus(v);await onChanged();
  }catch(e){if(current===generation.current)setError((e as Error).message)}
  finally{if(current===generation.current)setBusy(false)}
 }
 async function handleCleanupShortNoise(){
  if(cleaningNoise||!connected)return;
  setCleaningNoise(true);setError('');
  try{
   const res=await cleanupShortNoiseAudio();
   const msg=res.removed_count>0
    ?`已清理 ${res.removed_count} 条无效短噪音录音`
    :'未发现无效短噪音录音';
   setNoiseCleanupSummary(
    res.removed_count>0
     ?`已清理 ${res.removed_count} 条短噪音录音（共扫描 ${res.scanned_count} 条）`
     :`已扫描 ${res.scanned_count} 条历史录音，未发现无效短噪音`,
   );
   toast.success(msg);
   if(res.removed_count>0)await onChanged().catch(()=>{});
  }catch(e){
   const msg=(e as Error).message||'清理历史短噪音录音失败';
   setError(msg);
   toast.error(msg);
  }finally{
   setCleaningNoise(false);
  }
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
 const labels:Record<string,string>={listening_standby:'主动感知 · 监听待机',auto_recording:'检测到人声 · 正在自动录制',paused:'已暂停采集',pausing:'正在等待停采回执',starting:'正在打开输入',recording:'正在记录',silent:'输入正常，当前安静',stopping:'正在停止输入',stopped:'输入已停止',stalled:'暂未收到音频包',storage_blocked:'资料库空间核对未通过，采集已停止',unavailable:'输入不可用，需重新选择'};
 const selectedInput=choices.find(c=>c.id===selected);
 const waitingForInput=status?.inputs.some(i=>i.input===selectedInput?.input&&(!i.input_stopped||i.cleanup_pending));
 const componentReady=status?.model_state==='ready';
 const proactiveEnabled=memoryReady&&Boolean(status?.proactive_enabled);
 const proactivePhase=proactiveEnabled?(status?.proactive_phase??'off'):'off';
 const proactiveCardPhase=!memoryReady?'locked':proactiveEnabled?proactivePhase:'off';
 const proactiveStatusLabel=!memoryReady?'需先开启本机工作记忆才能启用主动感知'
  :!proactiveEnabled?'已关闭 · 可随时开启或手动选择输入'
  :proactivePhase==='recording'?'检测到人声 · 正在录制'
  :proactivePhase==='snoozed'?'今日已暂停 · 已布防（次日 00:00 自动恢复）'
  :proactivePhase==='sleeping_schedule'?'非感知时段 · 已布防（休眠中）'
  :proactivePhase==='paused'?'已暂停监听'
  :proactivePhase==='standby'?'监听待机中'
  :proactivePhase==='waiting_model'?'等待语音组件就绪'
  :proactivePhase==='no_microphone'?'未检测到可用麦克风'
  :proactivePhase==='unavailable'?'麦克风输入异常，请核对设备'
  :'监听已停止';
 const preferredMicLabel=status?.preferred_microphone??choices.find(c=>c.input==='microphone'&&c.default)?.label??choices.find(c=>c.input==='microphone')?.label??'系统默认麦克风';
 const audioSensitivity:AudioSensitivityPreset=perceptionPolicy?.audio_sensitivity??'balanced';
 const sensitivityInfo=AUDIO_SENSITIVITY_PRESETS.find(p=>p.id===audioSensitivity)??AUDIO_SENSITIVITY_PRESETS[1];
 const mergedActivities=useMemo(
  ()=>mergeAudioActivities(status?.recent_activities??[],recentActivities,8),
  [status?.recent_activities,recentActivities],
 );
 const activePipelineStep=resolveAudioPipelineStep(status,memoryReady,emergencyStopped,mergedActivities);
 const pipelineHint=activePipelineStep===4
  ?'已完成本机转写并提取知识点，归档至时间线与知识图谱。'
  :activePipelineStep===3
   ?'刚保存的原音片段正在本机离线转写与热词纠偏…'
   :activePipelineStep===2
    ?'检测到人声，正在实时采集并准备保存片段…'
    :activePipelineStep===1
     ?'处于低功耗人声监听待机；当工作记忆与本机语音组件就绪时，系统会在说话停顿或空闲时自动完成转写、热词纠偏并整理进时间线与图谱。'
     :'开启主动感知或选择上方麦克风后，每次有效发言都会自动保存；当工作记忆与本机语音组件就绪时，系统会在停顿/空闲时自动完成转写、热词纠偏并整理进时间线与图谱。';
 const hasLiveAudio=Boolean(
  connected&&(
   (proactiveEnabled&&(proactivePhase==='standby'||proactivePhase==='recording'))
   ||status?.inputs.some(i=>!i.input_stopped&&['recording','auto_recording','listening_standby','silent'].includes(i.state))
  ),
 );
 return <section className="audio-settings" aria-labelledby="audio-settings-title">
  <div className="settings-card-head">
   <div><h2 id="audio-settings-title">语音采集与设备</h2><p>在本机离线转录麦克风或应用音频，原音按保留期限管理。</p></div>
   <div style={{display:'inline-flex',alignItems:'center',gap:6,flexShrink:0}}>
    {onOpenPerception&&<button type="button" className="pcp-jump-btn" onClick={onOpenPerception}>时段与规则 →</button>}
    {status&&<span className="settings-pill" data-tone={componentReady?'positive':'warning'} role="status">{componentReady?'语音组件就绪':status.model_state==='checking'?'正在校验语音组件':'语音组件未就绪'}</span>}
   </div>
  </div>

  {/* Hero Card ABOVE THE FOLD: Proactive Toggle + Mic Selector + Inline Test Mic */}
  <div className={`proactive-audio-card${proactiveEnabled?` is-${proactivePhase}`:''}`} data-proactive-phase={proactiveCardPhase} data-testid="audio-hero-card">
   <div className="setting-row-block">
    <div>
     <strong>主动感知（人声自动收音）</strong>
     <small>开启后自动待机监听，检测到说话自动录制与转写，静音不存空片。</small>
    </div>
    <UiSwitch checked={proactiveEnabled} disabled={!connected||!memoryReady||busy||!componentReady} ariaLabel="主动感知（人声自动收音）" title={!memoryReady?'需先开启本机工作记忆才能启用主动感知':undefined} onCheckedChange={v=>void toggleProactive(v)}/>
   </div>
   <div className="proactive-audio-meta">
    <span className="proactive-status-chip" data-phase={proactiveEnabled?proactivePhase:'off'} role="status">
     <span className="proactive-status-dot" aria-hidden="true"/>
     {proactiveStatusLabel}
    </span>
    {!memoryReady&&onOpenMemory
     ?<button type="button" className="proactive-gate-cta" onClick={onOpenMemory}>去开启 →</button>
     :<span className="proactive-mic-label">监听麦克风：{preferredMicLabel}</span>}
   </div>

   <div className="audio-hero-controls">
    <div className="capture-picker-row audio-hero-picker">
     <UiSelect
      ariaLabel="音频输入"
      disabled={!connected||busy||!choices.length}
      value={selected}
      onValueChange={val=>{setSelected(val);setMatchVoice(false)}}
      placeholder={choices.length?'选择麦克风或应用音频':'点击刷新读取可用音频输入'}
      options={[
       {value:'',label:choices.length?'选择麦克风或应用音频':'点击刷新读取可用音频输入'},
       ...choices.map(c=>({value:c.id,label:`${c.label}${c.default?'（默认设备）':''}`})),
      ]}
     />
     <button type="button" className="btn-ghost btn-refresh-icon" aria-label="刷新音频输入列表" title="刷新音频输入列表" disabled={!connected||busy} onClick={refresh}><RefreshCw size={15} strokeWidth={1.75} aria-hidden="true"/></button>
     <button type="button" className="btn-primary" aria-label="开启所选音频输入" disabled={!connected||busy||!selected||status?.model_state!=='ready'||waitingForInput} onClick={()=>void change()}>开启</button>
     <button
      type="button"
      className="btn-secondary"
      data-testid="mic-self-check-btn"
      title="2 秒实时检测音量与环境音，不保存任何录音文件"
      disabled={!connected||selfCheckBusy}
      onClick={()=>void handleMicSelfCheck()}
     >
      <Activity size={13.5} strokeWidth={1.9} aria-hidden="true"/>
      <span>{selfCheckBusy?'采样中…':'测试麦克风'}</span>
     </button>
    </div>
    {selectedInput?.isolated_voice_available&&(
     <div className="audio-hero-voice-match">
      <small>单人声纹自动匹配（所选应用仅一位发言人时启用）</small>
      <UiSwitch checked={matchVoice} disabled={busy} ariaLabel="自动使用已登记声纹匹配" onCheckedChange={setMatchVoice}/>
     </div>
    )}
   </div>

   {selfCheckResult&&(()=>{
    const vMeta=MIC_SELF_CHECK_VERDICT_META[selfCheckResult.verdict];
    return <div className="mic-self-check-result audio-hero-selfcheck" data-testid="mic-self-check-result" role="status">
     <div className="mic-self-check-head">
      <span className="settings-pill" data-tone={vMeta.tone}>{vMeta.label}</span>
      <span className="muted" style={{fontSize:11}}>实时检测完成 · 不保存录音</span>
     </div>
     <div className="mic-self-check-metrics">
      <div className="mic-self-check-metric"><span>检测设备</span><strong title={selfCheckResult.device_name||'默认麦克风'}>{selfCheckResult.device_name||'默认麦克风'}</strong></div>
      <div className="mic-self-check-metric"><span>采样率</span><strong>{selfCheckResult.sample_rate>0?`${(selfCheckResult.sample_rate/1000).toFixed(1)} kHz`:'—'}</strong></div>
      <div className="mic-self-check-metric"><span>峰值电平</span><strong>{formatDbValue(selfCheckResult.peak_db)}</strong></div>
      <div className="mic-self-check-metric"><span>环境底噪</span><strong>{formatDbValue(selfCheckResult.noise_floor_db)}</strong></div>
     </div>
     <p className="mic-self-check-guidance">{selfCheckResult.guidance}</p>
    </div>;
   })()}

   {hasLiveAudio&&(
    <div style={{marginTop:10}}>
     <LiveAudioMeterBar active={hasLiveAudio}/>
     <QuickVoiceBookmarkBar disabled={!connected||!memoryReady}/>
    </div>
   )}
  </div>

  {status?.model_state!=='ready'&&<div style={{marginTop:10}}><InlineAlert tone="warning" role="status" message={status?.model_state==='checking'?'正在校验本机语音组件…':'本机语音识别组件尚未就绪。请确认通过完整安装包安装，或检查本地 models 目录中的语音模型文件。'}/></div>}

  {/* Card 2: Recording Environment (1 concise sentence, zero duplicate subtitle) */}
  <div className="settings-group-card audio-sensitivity-card" data-testid="audio-sensitivity-card">
   <div className="setting-row-block">
    <div>
     <strong>收音环境</strong>
     <small>{sensitivityInfo.description}</small>
    </div>
    <div className="audio-sensitivity-pills" data-testid="audio-sensitivity-selector" role="group" aria-label="收音环境">
     {AUDIO_SENSITIVITY_PRESETS.map(preset=>(
      <button
       key={preset.id}
       type="button"
       className="audio-sensitivity-pill"
       aria-pressed={audioSensitivity===preset.id}
       disabled={!connected||sensitivityBusy}
       onClick={()=>void handleSensitivityChange(preset.id)}
      >
       {preset.label.replace('（默认）','')}
      </button>
     ))}
    </div>
   </div>
  </div>

  {/* Active Audio Input Status Cards (when recording/captured) */}
  {!!status?.inputs.length&&(
   <div className="audio-input-states">{status.inputs.map(i=><div className="capture-status-card" key={i.input} data-audio-input={i.input}>
    <div className="capture-status-head">
     <div className="capture-status-title">
      <h3>{i.input==='microphone'?'麦克风':'电脑音频'}</h3>
      <span className="settings-pill" data-tone={i.state==='auto_recording'?'live':i.state==='listening_standby'?'proactive':i.state==='recording'||i.state==='silent'?'positive':i.state==='unavailable'||i.state==='storage_blocked'?'warning':undefined}>{i.state==='unavailable'&&!i.input_stopped?'输入待核对':i.cleanup_pending?(i.input_stopped?'收尾中':'停采中'):labels[i.state]??'状态待核对'}</span>
     </div>
     <div className="capture-status-actions">
      {!i.input_stopped&&i.state!=='pausing'&&i.state!=='unavailable'&&<button type="button" className="btn-secondary" disabled={busy} onClick={()=>void pause(i.input)}>暂停</button>}
      {i.state==='paused'&&i.input_stopped&&!i.cleanup_pending&&<button type="button" className="btn-secondary" disabled={busy} onClick={()=>void pause(i.input,true)}>恢复</button>}
      {(!i.input_stopped||i.cleanup_pending)&&<button type="button" className="btn-secondary" disabled={busy} onClick={()=>void change(i.input)}>停止</button>}
     </div>
    </div>
    <p className="capture-status-meta">{i.label} · 已保存 {i.stored_chunks} 段原音，识别 {i.recognized_units} 个文字片段{i.processing_failures>0?`，另有 ${i.processing_failures} 段待整理（工作记忆与语音组件就绪后将在空闲时自动补齐整理）`:''}。</p>
    {i.stop_receipt&&<p className="capture-status-meta">{i.stop_receipt.outcome==='stream_invalidated'?'失效输入已释放':'实际停采时间'} <time dateTime={i.stop_receipt.stopped_at}>{new Date(i.stop_receipt.stopped_at).toLocaleString('zh-CN',{hour12:false})}</time> · {i.stop_receipt.last_captured_sequence?`最后采集分片 ${i.stop_receipt.last_captured_sequence}`:'本流未生成分片'}</p>}
    {i.voice_matching&&<p className="capture-status-meta">此音源已选用单人声纹匹配。</p>}
    {i.gap_intervals!==null&&i.gap_intervals>0&&<p className="capture-status-meta">本流记录了 {i.gap_intervals} 段采集缺口，文字仅覆盖实际取得的片段。</p>}
   </div>)}</div>
  )}

  {/* Card 3: Recent Auto Records */}
  <div className="settings-group-card audio-activity-log-card" data-testid="audio-knowledge-activity-log">
   <div className="audio-activity-log-head">
    <div>
     <strong>最近自动记录</strong>
     <small>有效语音自动转写并整理至时间线或项目图谱后实时呈现在此。</small>
    </div>
    {mergedActivities.length>0&&<span className="settings-pill">近期 {mergedActivities.length} 条</span>}
   </div>
   {mergedActivities.length===0?(
    <p className="audio-activity-log-empty">
     暂无近期自动记录。开启上方「主动感知」后，说话停顿即会自动保存、转写并归档至时间线与知识图谱。
    </p>
   ):(
    <ul className="audio-activity-log-list">
     {mergedActivities.map(act=>{
      const stageMeta=formatAudioActivityStage(act);
      const timeText=formatRelativeAudioTime(act.recorded_at_ms);
      const durText=formatAudioDurationShort(act.duration_ms);
      const excerpt=formatAudioActivityExcerpt(act,120);
      const rawDetail=sanitizeAudioActivityText((act.detail||'').trim());
      const calmFallbackDetail=act.stage==='failed'
       ?'原音已保存，将在工作记忆与转写组件就绪后自动整理（也可在图谱中点击「智能梳理」立即整理）'
       :act.stage==='saved_audio_only'
        ?'原音已安全保存，语音转写组件与工作记忆就绪后将在空闲时自动整理，也可在「图谱 → 智能梳理」立即整理'
        :'';
      const detailText=calmFallbackDetail&&(!rawDetail||rawDetail.includes('整理未完成')||rawDetail.includes('处理未完成')||rawDetail.includes('失败'))
       ?calmFallbackDetail
       :(rawDetail||stageMeta.label).trim();
      const showDetail=shouldShowAudioActivityDetail(excerpt,detailText);
      const hasActionButtons=Boolean(
       (act.stage==='pending_attribution'&&onOpenAudioAttribution)
       ||(act.timeline_entry_id&&onOpenEvent)
       ||(act.project_id&&onOpenGraphNode),
      );
      return <li key={act.id} className="audio-activity-log-row" data-stage={act.stage}>
       <div className="audio-activity-log-top">
        <div className="audio-activity-log-badges">
         <span className="audio-activity-badge" data-tone={stageMeta.tone}>
          <span className="audio-activity-dot" aria-hidden="true"/>
          {stageMeta.label}
         </span>
         {act.entities_extracted>0&&<span className="audio-activity-k-pill">+{act.entities_extracted} 知识点</span>}
         {act.source_label&&<span className="audio-activity-source">{act.source_label}</span>}
        </div>
        <span className="audio-activity-time">{[timeText,durText].filter(Boolean).join(' · ')}</span>
       </div>
       <p className="audio-activity-log-excerpt">{excerpt}</p>
       {(showDetail||hasActionButtons)&&<div className="audio-activity-log-footer">
        {showDetail&&<span className="audio-activity-log-detail">{detailText}</span>}
        {hasActionButtons&&<div className="audio-activity-log-actions">
         {act.stage==='pending_attribution'&&onOpenAudioAttribution&&(
          <button type="button" className="audio-activity-jump-btn" onClick={onOpenAudioAttribution}>
           <span>去对话确认归属</span>
           <ArrowUpRight size={12} strokeWidth={2} aria-hidden="true"/>
          </button>
         )}
         {act.timeline_entry_id&&onOpenEvent&&(
          <button type="button" className="audio-activity-jump-btn" onClick={()=>onOpenEvent(act.timeline_entry_id!)}>
           <span>查看时间线</span>
           <ArrowUpRight size={12} strokeWidth={2} aria-hidden="true"/>
          </button>
         )}
         {act.project_id&&onOpenGraphNode&&(
          <button type="button" className="audio-activity-jump-btn" onClick={()=>onOpenGraphNode(act.project_id!)}>
           <span>前往项目图谱</span>
           <ArrowUpRight size={12} strokeWidth={2} aria-hidden="true"/>
          </button>
         )}
        </div>}
       </div>}
      </li>;
     })}
    </ul>
   )}
  </div>

  {/* Compact Short-Noise Cleanup Row */}
  <div className="settings-group-card" data-testid="short-noise-cleanup-card" style={{marginTop:12}}>
   <div className="setting-row-block">
    <div>
     <strong>短噪音过滤与清理</strong>
     <small>自动丢弃 &lt; 1.4 秒环境杂音与空白静音，也可一键清理历史残留短噪音。</small>
     {noiseCleanupSummary&&<small style={{display:'block',marginTop:4,color:'var(--positive)'}} role="status">{noiseCleanupSummary}</small>}
    </div>
    <button
     type="button"
     className="btn-secondary"
     data-testid="cleanup-short-noise-btn"
     disabled={!connected||!memoryReady||cleaningNoise}
     onClick={()=>void handleCleanupShortNoise()}
    >
     <Sparkles size={13} strokeWidth={1.8} aria-hidden="true"/>
     <span>{cleaningNoise?'清理中…':'清理短噪音'}</span>
    </button>
   </div>
  </div>

  {/* Collapsed Disclosure: 4-step pipeline flowchart + privacy notes */}
  <details className="settings-disclosure" data-testid="audio-knowledge-pipeline">
   <summary>了解自动整理流程与触发条件</summary>
   <div className="settings-disclosure-body">
    <div className="audio-pipeline-inline-head">
     <span>当前阶段</span>
     <span className="settings-pill" data-tone={activePipelineStep>=2?'positive':activePipelineStep===1?'proactive':undefined}>
      {activePipelineStep===4?'正在归档知识图谱'
       :activePipelineStep===3?'正在本机转写纠偏'
       :activePipelineStep===2?'正在收音保存'
       :activePipelineStep===1?'监听就绪 · 自动保存'
       :'待机未启动'}
     </span>
    </div>
    <ol className="audio-pipeline-steps is-in-disclosure" aria-label="语音知识自动整理四阶段">
     {AUDIO_PIPELINE_STEPS.map(item=>{
      const isCurrent=activePipelineStep===item.step;
      const isDone=activePipelineStep>item.step;
      return <li
       key={item.step}
       className={`audio-pipeline-step${isCurrent?' is-active':''}${isDone?' is-done':''}`}
       data-step={item.step}
       data-active={isCurrent?'true':undefined}
      >
       <span className="audio-pipeline-num" aria-hidden="true">
        {isDone?<CheckCircle2 size={13} strokeWidth={2.2}/>:item.step}
       </span>
       <div className="audio-pipeline-copy">
        <strong>{item.title}</strong>
        <small>{item.subtitle}</small>
       </div>
      </li>;
     })}
    </ol>
    <p className="audio-pipeline-hint is-in-disclosure">{pipelineHint}</p>
    <p style={{marginTop:8}}>麦克风记录环境声音；应用音频只记录所选进程及子进程；“全部电脑声音”会包括该输出设备上的其他应用。文字在本机识别，原音按保留设置管理。</p>
   </div>
  </details>
  {error&&<div style={{marginTop:10}}><InlineAlert message={error} actionLabel={error.includes('新工作已暂停')?'恢复后台与新工作':error.includes('工作记忆')&&onOpenMemory?'去开启 →':undefined} onAction={error.includes('新工作已暂停')?()=>void resumeGlobalWork():error.includes('工作记忆')&&onOpenMemory?onOpenMemory:undefined} onDismiss={()=>setError('')}/></div>}
 </section>;
}

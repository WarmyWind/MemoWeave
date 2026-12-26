import {MessageSquarePlus} from 'lucide-react';
import {useEffect,useLayoutEffect,useRef,useState} from 'react';
import {request,type AudioKnowledgeActivity,type AudioStatus,type Status} from '../../bridge';
import {InlineAlert} from '../../components/ui/InlineAlert';
import {AppUpdaterCard} from './AppUpdaterCard';
import {AudioSettingsPane} from './AudioSettingsPane';
import {BackupRecoverySection,DbHealthMaintenanceSection} from './BackupRecoverySection';
import {DataSettingsPane} from './DataSettingsPane';
import {ExternalAgentsPane} from './ExternalAgentsPane';
import {LlmSettingsPane} from './LlmSettingsPane';
import {LocalMcpCard} from './LocalMcpCard';
import {MeetingDualTrackCard} from './MeetingDualTrackCard';
import {MemorySettingsPane} from './MemorySettingsPane';
import {MethodSettingsPane} from './MethodSettingsPane';
import {OwnerProfilePane} from './OwnerProfilePane';
import {PhoneSyncPane} from './PhoneSyncPane';
import {PerceptionPolicyPane} from './PerceptionPolicyPane';
import {PrimaryMigrationPane} from './PrimaryMigrationPane';
import {RuntimeDistributionCard} from './RuntimeDistributionCard';
import {ScreenSettingsPane} from './ScreenSettingsPane';
import {SemanticSettingsPane} from './SemanticSettingsPane';
import {SystemErgonomicsCard} from './SystemErgonomicsCard';
import {SystemReminderSettings} from './SystemReminderSettings';
import {UsageTelemetryCard} from './UsageTelemetryCard';
import {UserMemoryProfileCard} from './UserMemoryProfileCard';
import {VoiceSettingsPane} from './VoiceSettingsPane';
import {WatchedFoldersCard} from './WatchedFoldersCard';
import {WorkBriefingsCard} from './WorkBriefingsCard';
import { useSlidingIndicator } from '../../lib/useSlidingIndicator';
import {
 resolveSettingsSubTarget,
 settingsGroups,
 settingsSubItemsForGroup,
 settingsTargets as targets,
 type SettingsTarget,
} from './settingsMeta';
export {
 resolveSettingsSubTarget,
 settingsGroups,
 settingsGroupIcons,
 settingsGroupForTarget,
 type SettingsTarget,
 type SettingsGroup,
} from './settingsMeta';
import {ImportTray} from '../import/ImportTray';
import {useOnboarding} from '../onboarding/useOnboarding';
import {AppearanceSettings} from '../appearance/AppearanceSettings';
import type {Appearance} from '../appearance/appearance';
import type {AppAutoUpdateController} from '../updates/useAppAutoUpdate';

type Props = {
 status: Status | null;
 audioStatus?: AudioStatus | null;
 recentAudioActivities?: AudioKnowledgeActivity[];
 memoryReady: boolean;
 revision: number;
 target: SettingsTarget;
 targetNonce?: number;
 onTarget: (target: SettingsTarget) => void;
 refresh: () => Promise<void>;
 modelChanged: () => void;
 guide: ReturnType<typeof useOnboarding>;
 appearance: Appearance;
 onAppearance: (value: Appearance) => void;
 onGuide: () => void;
 onClose: () => void;
 onStartFolderImport?: () => void;
 onOpenEvent?: (eventId: string) => void;
 onOpenGraphNode?: (nodeId: string) => void;
 onOpenAudioAttribution?: () => void;
 appVersion?: string | null;
 updaterConfigured?: boolean;
 autoUpdate?: AppAutoUpdateController;
 onOpenFeedback?: () => void;
};

const INNER_SPOTLIGHT_TARGETS = new Set<SettingsTarget>([
 'meeting_dual_track',
 'voice',
 'perception',
 'watchlist',
 'watched_folders',
 'memory_switch',
 'backup',
 'briefings',
 'ergonomics',
 'app_update',
 'font_size',
 'onboarding',
 'local_mcp',
 'telemetry',
 'methods',
 'runtime',
 'semantic',
 'migration',
]);

export function SettingsWorkspace({
 status,
 audioStatus = null,
 recentAudioActivities = [],
 memoryReady,
 revision,
 target,
 targetNonce = 0,
 onTarget,
 refresh,
 modelChanged,
 appearance,
 onAppearance,
 onGuide,
 onClose,
 onStartFolderImport,
 onOpenEvent,
 onOpenGraphNode,
 onOpenAudioAttribution,
 appVersion = null,
 updaterConfigured = false,
 autoUpdate,
 onOpenFeedback,
}: Props) {
 const group = targets[target];
 const activeSubTarget = resolveSettingsSubTarget(target);
 const subItems = settingsSubItemsForGroup(group);
 const activeSubItem = subItems.find(item => item.target === activeSubTarget) ?? subItems[0];
 const connected = status?.mode === 'local' && status.core_ready;
 const content = useRef<HTMLDivElement>(null);
 const subnavRef = useRef<HTMLDivElement>(null);
 const subnavPillStyle = useSlidingIndicator(
  subnavRef,
  'button.is-active',
  [group, activeSubTarget],
  'x',
 );
 const [localJumpNonce,setLocalJumpNonce]=useState(0);
 const [globalStopped,setGlobalStopped]=useState(Boolean(status?.global_stopped));
 function jumpTo(next:SettingsTarget){
  onTarget(next);
  setLocalJumpNonce(n=>n+1);
 }
 const [resumingGlobal,setResumingGlobal]=useState(false);
 const [globalResumeError,setGlobalResumeError]=useState('');

 useEffect(()=>{
  setGlobalStopped(Boolean(status?.global_stopped));
 },[status?.global_stopped]);

 useEffect(()=>{
  if(!connected||group!=='capture')return;
  let active=true;
  void request({kind:'get_global_control'}).then(g=>{
   if(active&&g.kind==='global_control')setGlobalStopped(g.control.blocked);
  }).catch(()=>{});
  return()=>{active=false};
 },[connected,group,revision]);

 async function resumeGlobalWork(){
  if(resumingGlobal||!connected)return;
  setResumingGlobal(true);setGlobalResumeError('');
  try{
   const g=await request({kind:'get_global_control'});
   if(g.kind!=='global_control')throw Error('无法核对当前停止状态。');
   let latest=g.control;
   if(latest.blocked){
    const resumed=await request({kind:'resume_global_work',expected_version:latest.version});
    if(resumed.kind==='global_control')latest=resumed.control;
    if(latest.blocked||latest.persistence==='saving'){
     const deadline=Date.now()+3000;
     while(Date.now()<deadline){
      await new Promise(resolve=>setTimeout(resolve,60));
      const polled=await request({kind:'get_global_control'});
      if(polled.kind==='global_control'){
       latest=polled.control;
       if(!latest.blocked&&latest.persistence==='saved')break;
      }
     }
    }
   }
   setGlobalStopped(latest.blocked);
   await refresh();
  }catch(e){
   setGlobalResumeError((e as Error).message);
  }finally{
   setResumingGlobal(false);
  }
 }

 useLayoutEffect(()=>{
  const scroller = content.current;
  if(!scroller)return;
  scroller.scrollTop = 0;

  if(!INNER_SPOTLIGHT_TARGETS.has(target)){
   if(targetNonce > 0 || localJumpNonce > 0){
    const landing = scroller.querySelector<HTMLElement>(`[data-settings-target="${activeSubTarget}"]`);
    landing?.focus({preventScroll:true});
   }
   return;
  }

  let spotlightEl: HTMLElement | null = null;
  let spotlightTimer: number | undefined;
  const align=()=>{
   const node = scroller.querySelector<HTMLElement>(`[data-settings-target="${target}"]`);
   if(!node)return false;
   const sRect = scroller.getBoundingClientRect();
   const nRect = node.getBoundingClientRect();
   scroller.scrollTop = Math.max(0, Math.round(scroller.scrollTop + nRect.top - sRect.top - 14));
   node.focus({preventScroll:true});
   if(spotlightEl && spotlightEl !== node) spotlightEl.classList.remove('is-settings-spotlight');
   spotlightEl = node;
   node.classList.remove('is-settings-spotlight');
   void node.offsetWidth;
   node.classList.add('is-settings-spotlight');
   window.clearTimeout(spotlightTimer);
   spotlightTimer = window.setTimeout(()=>{ node.classList.remove('is-settings-spotlight'); }, 1800);
   return true;
  };
  const exact = align();
  const timers:number[] = [];
  if(!exact){
   for(const delay of [60, 160, 340]){
    timers.push(window.setTimeout(()=>{ if(align()) timers.forEach(clearTimeout); }, delay));
   }
  }
  return()=>{
   timers.forEach(clearTimeout);
   window.clearTimeout(spotlightTimer);
   spotlightEl?.classList.remove('is-settings-spotlight');
  };
 },[activeSubTarget,target,targetNonce,localJumpNonce]);

 useEffect(()=>{
  function onKey(e:KeyboardEvent){
   if(e.key!=='Escape'||e.defaultPrevented||e.isComposing||e.keyCode===229)return;
   const activeEl=document.activeElement;
   if(activeEl&&['INPUT','TEXTAREA','SELECT'].includes(activeEl.tagName))return;
   if(document.querySelector('dialog[open], [aria-modal="true"]'))return;
   e.preventDefault();
   onClose();
  }
  window.addEventListener('keydown',onKey);
  return()=>window.removeEventListener('keydown',onKey);
 },[onClose]);

 return <section className="settings-workspace" aria-label="设置" data-active-group={group} data-active-subtarget={activeSubTarget}>
  <div className="settings-drag-bar" data-tauri-drag-region aria-hidden="true"/>
  <div className="settings-header-band">
   <header className="settings-page-header">
    <div className="settings-page-title-row">
     <h1>{settingsGroups[group]}</h1>
     {subItems.length > 1 && activeSubItem && (
      <span className="settings-page-crumb" aria-hidden="true">/ {activeSubItem.label}</span>
     )}
    </div>
    {subItems.length > 1 && (
     <div
      ref={subnavRef}
      className="settings-subnav-bar mw-sliding-host"
      role="tablist"
      aria-label={`${settingsGroups[group]}子菜单快捷切换`}
      data-testid="settings-subnav-bar"
     >
      <span className="mw-sliding-pill" style={subnavPillStyle} aria-hidden="true" />
      {subItems.map(sub=>{
       const isActive = activeSubTarget === sub.target;
       return (
        <button
         key={sub.target}
         type="button"
         role="tab"
         aria-selected={isActive}
         data-subtarget={sub.target}
         className={`settings-subnav-btn${isActive?' is-active':''}`}
         title={sub.description}
         onClick={()=>jumpTo(sub.target)}
        >
         {sub.label}
        </button>
       );
      })}
     </div>
    )}
    {activeSubItem?.description && (
     <p className="settings-subnav-desc">{activeSubItem.description}</p>
    )}
   </header>
  </div>
  <div className="settings-scroll" ref={content}>
   <div className="settings setting-content">
    {group==='capture'&&<>
     {connected&&globalStopped&&(
      <div style={{marginTop:4,marginBottom:10}}>
       <InlineAlert tone="warning" message="当前处于「停止全部」急停状态，新采集与后台工作已暂停。" actionLabel={resumingGlobal?'正在恢复…':'恢复后台与新工作'} onAction={()=>void resumeGlobalWork()}/>
      </div>
     )}
     {globalResumeError&&(
      <div style={{marginBottom:10}}>
       <InlineAlert message={globalResumeError} onDismiss={()=>setGlobalResumeError('')}/>
      </div>
     )}
     {activeSubTarget==='audio'&&(
      <div className="settings-landing" data-settings-target="audio" tabIndex={-1}>
       <AudioSettingsPane
        refreshRevision={revision}
        connected={connected}
        memoryReady={memoryReady}
        emergencyStopped={globalStopped}
        recentActivities={recentAudioActivities}
        initialAudioStatus={audioStatus}
        onOpenMemory={()=>jumpTo('memory_switch')}
        onOpenPerception={()=>jumpTo('perception')}
        onOpenEvent={onOpenEvent}
        onOpenGraphNode={onOpenGraphNode}
        onOpenAudioAttribution={onOpenAudioAttribution}
        onChanged={refresh}
        onResumeGlobalWork={resumeGlobalWork}
       />
       <div className="settings-landing" data-settings-target="meeting_dual_track" tabIndex={-1}>
        <section className="audio-settings meeting-dual-track-page" aria-labelledby="meeting-dual-track-page-title">
         <div className="settings-card-head">
          <div>
           <h2 id="meeting-dual-track-page-title">会议双轨与热词</h2>
           <p>自动识别主流会议软件并并行录制本地与远端音轨，配合专属术语热词库提升转写准确度。</p>
          </div>
          <button type="button" className="pcp-jump-btn" onClick={()=>jumpTo('perception')}>管理热词库 →</button>
         </div>
         <MeetingDualTrackCard connected={connected} meetingStatus={audioStatus?.meeting_dual_track} refreshRevision={revision} onChanged={refresh}/>
        </section>
       </div>
       <div className="settings-landing" data-settings-target="voice" tabIndex={-1}>
        <VoiceSettingsPane connected={connected&&memoryReady}/>
       </div>
      </div>
     )}
     {activeSubTarget==='screen'&&(
      <div className="settings-landing" data-settings-target="screen" tabIndex={-1}>
       <ScreenSettingsPane refreshRevision={revision} connected={connected} onOpenPerception={()=>jumpTo('watchlist')} onChanged={refresh} onResumeGlobalWork={resumeGlobalWork}/>
       <div className="settings-landing" data-settings-target="perception" tabIndex={-1}>
        <PerceptionPolicyPane refreshRevision={revision} connected={connected} memoryReady={memoryReady} onChanged={refresh} onOpenModel={()=>jumpTo('external_agents')}/>
       </div>
      </div>
     )}
     {activeSubTarget==='phone'&&(
      <div className="settings-landing" data-settings-target="phone" tabIndex={-1}>
       <PhoneSyncPane connected={connected} onChanged={refresh}/>
      </div>
     )}
    </>}

    {group==='memory'&&<>
     {activeSubTarget==='import'&&(
      <div className="settings-landing" data-settings-target="import" tabIndex={-1}>
       <ImportTray refreshRevision={revision} connected={connected} memoryReady={memoryReady} onChanged={refresh} onStartFolderImport={onStartFolderImport}/>
       <div className="settings-landing" data-settings-target="watched_folders" tabIndex={-1}>
        <WatchedFoldersCard refreshRevision={revision} connected={connected}/>
       </div>
      </div>
     )}
     {activeSubTarget==='retention'&&(
      <div className="settings-landing" data-settings-target="retention" tabIndex={-1}>
       <div className="settings-landing" data-settings-target="memory_switch" tabIndex={-1}>
        <MemorySettingsPane refreshRevision={revision} connected={connected} onChanged={refresh}/>
       </div>
       <DataSettingsPane refreshRevision={revision} connected={connected} hideLegacyBackup={true} onChanged={refresh}/>
       <div className="settings-landing" data-settings-target="backup" tabIndex={-1}>
        <BackupRecoverySection refreshRevision={revision} connected={connected} showDbHealth={false} onChanged={refresh}/>
       </div>
      </div>
     )}
    </>}

    {group==='model'&&<>
     {activeSubTarget==='external_agents'&&(
      <ExternalAgentsPane
       connected={connected}
       revision={revision}
       onChanged={refresh}
       viewSection="external"
       onSwitchSection={section=>jumpTo(section==='builtin'?'builtin_llm':'external_agents')}
       requestedTarget={target}
       requestedTargetNonce={targetNonce + localJumpNonce}
      />
     )}
     {activeSubTarget==='builtin_llm'&&(
      <ExternalAgentsPane
       connected={connected}
       revision={revision}
       onChanged={refresh}
       viewSection="builtin"
       onSwitchSection={section=>jumpTo(section==='builtin'?'builtin_llm':'external_agents')}
       requestedTarget={target}
       requestedTargetNonce={targetNonce + localJumpNonce}
      >
       <LlmSettingsPane
        connected={connected}
        onChanged={modelChanged}
        memoryPermissions={{memoryEnabled:memoryReady,refreshRevision:revision,onOpenMemory:()=>jumpTo('memory_switch')}}
       />
      </ExternalAgentsPane>
     )}
    </>}

    {group==='personal'&&<>
     {activeSubTarget==='owner'&&(
      <div className="settings-landing" data-settings-target="owner" tabIndex={-1}>
       <OwnerProfilePane refreshRevision={revision} connected={connected} onChanged={refresh}/>
       <UserMemoryProfileCard connected={connected} refreshRevision={revision}/>
      </div>
     )}
     {activeSubTarget==='reminders'&&(
      <div className="settings-landing" data-settings-target="reminders" tabIndex={-1}>
       <div className="settings-landing" data-settings-target="briefings" tabIndex={-1}>
        <WorkBriefingsCard connected={connected} refreshRevision={revision}/>
       </div>
       <SystemReminderSettings connected={connected} refreshRevision={revision}/>
       <div className="settings-landing" data-settings-target="ergonomics" tabIndex={-1}>
        <SystemErgonomicsCard connected={connected} refreshRevision={revision}/>
       </div>
       <div className="settings-landing" data-settings-target="app_update" tabIndex={-1}>
        <AppUpdaterCard
         connected={connected}
         appVersion={appVersion}
         updaterConfigured={updaterConfigured}
         autoUpdate={autoUpdate}
        />
       </div>
       {onOpenFeedback && (
        <div className="bkp-card" data-testid="settings-feedback-card" style={{marginTop:12}}>
         <div className="bkp-card-head">
          <div className="bkp-card-title-group">
           <strong className="bkp-card-title">
            <MessageSquarePlus size={14} aria-hidden="true"/>
            用户体验反馈
           </strong>
           <small>提交问题反馈、界面体验优化或功能建议；支持 GitHub Issues 预填与免登录中转，绝不上传个人记忆数据。</small>
          </div>
          <div className="bkp-head-right">
           <button type="button" className="btn-secondary bkp-action-btn" onClick={onOpenFeedback}>
            <MessageSquarePlus size={13} aria-hidden="true"/>
            <span>提交反馈</span>
           </button>
          </div>
         </div>
        </div>
       )}
      </div>
     )}
     {activeSubTarget==='theme'&&(
      <div className="settings-landing" data-settings-target="theme" tabIndex={-1}>
       <AppearanceSettings value={appearance} onPreview={onAppearance} onGuide={onGuide}/>
      </div>
     )}
    </>}

    {group==='advanced'&&<>
     {activeSubTarget==='dev_integrations'&&(
      <div className="settings-landing" data-settings-target="dev_integrations" tabIndex={-1}>
       <div className="settings-landing" data-settings-target="local_mcp" tabIndex={-1}>
        <LocalMcpCard connected={connected} refreshRevision={revision}/>
       </div>
       <div className="settings-landing" data-settings-target="telemetry" tabIndex={-1}>
        <UsageTelemetryCard connected={connected} refreshRevision={revision}/>
       </div>
       <div className="settings-landing" data-settings-target="methods" tabIndex={-1}>
        <MethodSettingsPane refreshRevision={revision} connected={connected} onChanged={refresh}/>
       </div>
      </div>
     )}
     {activeSubTarget==='system_maintenance'&&(
      <div className="settings-landing" data-settings-target="system_maintenance" tabIndex={-1}>
       <div className="settings-landing" data-settings-target="runtime" tabIndex={-1}>
        <RuntimeDistributionCard refreshRevision={revision} connected={connected}/>
       </div>
       <DbHealthMaintenanceSection refreshRevision={revision} connected={connected} onChanged={refresh}/>
       <div className="settings-landing" data-settings-target="semantic" tabIndex={-1}>
        <SemanticSettingsPane refreshRevision={revision} connected={connected}/>
       </div>
       <div className="settings-landing" data-settings-target="migration" tabIndex={-1}>
        <PrimaryMigrationPane available={status?.mode==='local'} onChanged={refresh}/>
       </div>
      </div>
     )}
    </>}
   </div>
  </div>
 </section>;
}

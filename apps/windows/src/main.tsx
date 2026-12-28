import {lazy,Suspense,useCallback,useEffect,useLayoutEffect,useMemo,useRef,useState} from 'react';
import {createRoot} from 'react-dom/client';
import {Toaster,toast} from 'sonner';
import {isTauri} from '@tauri-apps/api/core';
import {listen} from '@tauri-apps/api/event';
import {getUiPreferences,initialTarget,kbQueryTimeline,pickLocalFolder,request,saveUiPreferences,type AudioKnowledgeActivity,type Item,type Status} from './bridge';
import {subscribeDataScopeChange,subscribeStateChange} from './lib/useEventSync';
import {AppSidebar} from './app/AppSidebar';
import {
 formatReturnTrailLabel,
 isAltBackShortcut,
 popNavigationTrail,
 pushNavigationTrail,
 type EventJumpTarget,
 type NavigationTrailEntry,
 type TimelineViewSnapshot,
} from './app/navigationTrailHelpers';
import {TimelineTopBar} from './app/TimelineTopBar';
import {useAppPolling} from './app/useAppPolling';
import {useSavedChatSessions} from './app/useSavedChatSessions';
import {
 chatBackgroundStore,
 mergeLiveSessionsIntoSidebar,
 useChatBackgroundSnapshot,
} from './features/chat/chatBackgroundStore';
import {buildAudioActivityToast} from './features/audio/audioActivityHelpers';
import {AppErrorBoundary} from './components/AppErrorBoundary';
import {AppUpdatePushBanner} from './components/AppUpdatePushBanner';
import {KeyboardShortcutsModal} from './components/KeyboardShortcutsModal';
import {resolveShortcutsOverlayAction} from './components/keyboardShortcutsData';
import {SlimOnboardingBanner} from './components/SlimOnboardingBanner';
import {WindowControls} from './components/ui/WindowControls';
import {DesktopCloseDialog} from './features/source-controls/DesktopCloseDialog';
import {FeedbackModal} from './features/feedback/FeedbackModal';
import {useAppAutoUpdate} from './features/updates/useAppAutoUpdate';
import {
  appearanceTokens,
  appearancesEqual,
  applyAppearance,
  defaultAppearance,
  hasAeroPaletteMigrated,
  hasAppearanceMigrated,
  isDefaultAppearance,
  isLegacyDefaultPalette,
  markAeroPaletteMigrated,
  markAppearanceMigrated,
  normalizeAppearance,
  readAppearance,
  resolvedAppearanceMode,
  saveAppearance,
  type Appearance,
} from './features/appearance/appearance';
import {DatePicker} from './features/calendar/DatePicker';
import {ConversationPane} from './features/chat/ConversationPane';
import type {GraphChatContextRequest} from './features/chat/GraphContextCard';
import type {FolderImportTriggerRequest} from './features/import/ConversationalFolderImportCard';
import {useOnboarding} from './features/onboarding/useOnboarding';
import {settingsTargets,type SettingsTarget} from './features/settings/settingsMeta';
import type {TimelineFocusRequest} from './features/timeline/TimelineWorkspace';
import {useTimeline} from './features/timeline/useTimeline';
import './styles/design-system.css';
import './features/appearance/theme.css';
import './style.css';
import './features/calendar/calendar.css';
import './features/timeline/reader.css';
import './features/graph/graph-flagship.css';
import './features/graph/kb-modals.css';
import './features/timeline/timeline-kb.css';
import './features/settings/workspace.css';
import './styles/precision-aero.css';
import './styles/typography.css';

const SettingsWorkspace=lazy(()=>import('./features/settings/SettingsWorkspace').then(m=>({default:m.SettingsWorkspace})));
const TimelineWorkspace=lazy(()=>import('./features/timeline/TimelineWorkspace').then(m=>({default:m.TimelineWorkspace})));
const ObservationPane=lazy(()=>import('./features/timeline/ObservationPane').then(m=>({default:m.ObservationPane})));
const TaskQueuePane=lazy(()=>import('./features/tasks/TaskQueuePane').then(m=>({default:m.TaskQueuePane})));
const OnboardingPanel=lazy(()=>import('./features/onboarding/OnboardingPanel').then(m=>({default:m.OnboardingPanel})));
const QuickSearchModal=lazy(()=>import('./features/search/QuickSearchModal').then(m=>({default:m.QuickSearchModal})));
const MemoryGraphPane=lazy(()=>import('./features/graph/MemoryGraphPane').then(module=>({default:module.MemoryGraphPane})));
const ReportPane=lazy(()=>import('./features/reports/ReportPane').then(module=>({default:module.ReportPane})));
const startupAppearance=readAppearance();
applyAppearance(startupAppearance,appearanceTokens(startupAppearance));

function App(){
 const [appearance,setAppearance]=useState<Appearance>(startupAppearance);
 const [systemDarkTick,setSystemDarkTick]=useState(0);
 const colors=useMemo(()=>appearanceTokens(appearance),[appearance,systemDarkTick]);
 useLayoutEffect(()=>applyAppearance(appearance,colors),[appearance,colors]);
 useEffect(()=>{
  if(appearance.mode!=='system'||typeof window==='undefined'||!window.matchMedia)return;
  const mq=window.matchMedia('(prefers-color-scheme: dark)');
  const onChange=()=>setSystemDarkTick(n=>n+1);
  mq.addEventListener?.('change',onChange);
  return()=>mq.removeEventListener?.('change',onChange);
 },[appearance.mode]);

 const [status,setStatus]=useState<Status|null>(null),[page,setPage]=useState<'timeline'|'chat'|'graph'>('timeline'),[settings,setSettings]=useState(false);
 const [settingsTarget,setSettingsTarget]=useState<SettingsTarget>('capture'),[settingsNonce,setSettingsNonce]=useState(0);
 const userNavigated=useRef(false);
 const [graphTarget,setGraphTarget]=useState<string|null>(null),[graphNodeTarget,setGraphNodeTarget]=useState<string|null>(null),[observationTarget,setObservationTarget]=useState<string|null>(null);
 const [reportTarget,setReportTarget]=useState<string|null>(null),[personTarget,setPersonTarget]=useState<string|null>(null);
 const [graphPeopleOpen,setGraphPeopleOpen]=useState(false),[graphPeopleNonce,setGraphPeopleNonce]=useState(0),[graphDeepWeaveNonce,setGraphDeepWeaveNonce]=useState(0);
 const [settingsRevision,setSettingsRevision]=useState(0),[viewScopeRevision,setViewScopeRevision]=useState(0),[dataRestrictionRevision,setDataRestrictionRevision]=useState(0);
 const [reportRefreshRevision,setReportRefreshRevision]=useState(0),[observationRefreshRevision,setObservationRefreshRevision]=useState(0),[recordsRefreshRevision,setRecordsRefreshRevision]=useState(0);
 const bumpSettingsRevision=useCallback(()=>setSettingsRevision(n=>n+1),[]);
 const refreshViewScope=useCallback(()=>setViewScopeRevision(n=>n+1),[]);
 const evidenceRevision=settingsRevision+dataRestrictionRevision,viewerRevision=evidenceRevision+viewScopeRevision;
 const [timelineTab,setTimelineTab]=useState<'records'|'observations'|'reports'>('records');
 const [timelineFocusRequest,setTimelineFocusRequest]=useState<TimelineFocusRequest|null>(null);
 const [navTrail,setNavTrail]=useState<NavigationTrailEntry[]>([]);
 const timelineViewStateRef=useRef<TimelineViewSnapshot|null>(null);
 const taskDrawerTriggerRef=useRef<HTMLElement|null>(null);
 const [taskDrawerOpen,setTaskDrawerOpen]=useState(false),[captureHubOpen,setCaptureHubOpen]=useState(false),[notificationsOpen,setNotificationsOpen]=useState(false),[searchOpen,setSearchOpen]=useState(false),[shortcutsOpen,setShortcutsOpen]=useState(false),[feedbackOpen,setFeedbackOpen]=useState(false);
 const [chatDraftPrompt,setChatDraftPrompt]=useState<{nonce:number;text:string}|null>(null),[focusedTask,setFocusedTask]=useState<string|null>(null);
 const [folderImportTrigger,setFolderImportTrigger]=useState<FolderImportTriggerRequest|null>(null),[audioAttributionOpenNonce,setAudioAttributionOpenNonce]=useState(0),[graphChatContext,setGraphChatContext]=useState<GraphChatContextRequest|null>(null);
 const [date,setDate]=useState(''),[error,setError]=useState(''),[calendar,setCalendar]=useState(false),[targetCursor,setTargetCursor]=useState<string|null>(null);
 const localCoreReady=!!status?.core_ready&&status.mode==='local';
 const localCoreReadyRef=useRef(localCoreReady);
 localCoreReadyRef.current=localCoreReady;
 const onboarding=useOnboarding(localCoreReady);
 const onboardingNavigateRef=useRef(onboarding.navigate);
 onboardingNavigateRef.current=onboarding.navigate;
 const pickingFolderRef=useRef(false);
 const seenAudioToastRef=useRef<Map<string,string>>(new Map());
 const [filingCelebrationActive,setFilingCelebrationActive]=useState(false);
 const celebrationTimerRef=useRef<number|null>(null);
 useEffect(()=>()=>{if(celebrationTimerRef.current!==null)window.clearTimeout(celebrationTimerRef.current)},[]);
 const triggerFilingCelebration=useCallback(()=>{
  if(celebrationTimerRef.current!==null)window.clearTimeout(celebrationTimerRef.current);
  setFilingCelebrationActive(true);
  celebrationTimerRef.current=window.setTimeout(()=>{
   celebrationTimerRef.current=null;
   setFilingCelebrationActive(false);
  },4200);
 },[]);
 const audioEventHandlersRef=useRef<{
  record:(act:AudioKnowledgeActivity)=>void;
  refreshView:()=>void;
  openEvent:(id:string)=>void;
  openGraph:(id:string)=>void;
  openAttribution:()=>void;
 }>({
  record:()=>{},
  refreshView:()=>{},
  openEvent:()=>{},
  openGraph:()=>{},
  openAttribution:()=>{},
 });

 const handleAppearanceChange=useCallback((next:Appearance)=>{
  const norm=normalizeAppearance(next);
  setAppearance(cur=>appearancesEqual(cur,norm)?cur:norm);
  saveAppearance(norm);
  if(localCoreReadyRef.current){
   void saveUiPreferences(norm).catch(()=>{});
  }
 },[]);

 // Rust UiPreferences single source of truth + one-time localStorage migration + live 'appearance' sync
 useEffect(()=>{
  if(!localCoreReady)return;
  let alive=true;
  const syncFromCore=async(allowMigration:boolean)=>{
   try{
    const raw=await getUiPreferences();
    if(!alive)return;
    const backendPrefs=normalizeAppearance(raw);
    if(allowMigration&&!hasAppearanceMigrated()){
     const legacyLocal=readAppearance();
     if(isDefaultAppearance(backendPrefs)&&!isDefaultAppearance(legacyLocal)){
      try{
       const migrated=normalizeAppearance(await saveUiPreferences(legacyLocal));
       if(!alive)return;
       markAppearanceMigrated();
       markAeroPaletteMigrated();
       saveAppearance(migrated);
       setAppearance(cur=>appearancesEqual(cur,migrated)?cur:migrated);
       return;
      }catch{}
     }
     markAppearanceMigrated();
    }
    if(allowMigration&&!hasAeroPaletteMigrated()){
     markAeroPaletteMigrated();
     if(isLegacyDefaultPalette(backendPrefs)){
      try{
       const upgraded=normalizeAppearance(await saveUiPreferences({
        ...backendPrefs,
        primary:defaultAppearance.primary,
        secondary:defaultAppearance.secondary,
       }));
       if(!alive)return;
       saveAppearance(upgraded);
       setAppearance(cur=>appearancesEqual(cur,upgraded)?cur:upgraded);
       return;
      }catch{}
     }
    }
    saveAppearance(backendPrefs);
    setAppearance(cur=>appearancesEqual(cur,backendPrefs)?cur:backendPrefs);
   }catch{}
  };
  void syncFromCore(true);
  const unsub=subscribeStateChange(['appearance'],()=>{void syncFromCore(false)});
  return()=>{alive=false;unsub()};
 },[localCoreReady]);

 useEffect(()=>{
  if(!isTauri())return;
  let alive=true;
  const unlisteners:Array<()=>void>=[];
  const bind=<T,>(eventName:string,handler:(payload:T)=>void)=>{
   try{
    void listen<T>(eventName,event=>{if(alive)handler(event.payload)}).then(fn=>{
     if(alive)unlisteners.push(fn);else fn();
    }).catch(()=>{});
   }catch{}
  };
  bind<{kind?:string;mode?:string}>('memoweave-mobile-command',p=>{
   if(p?.kind==='set_theme'&&(p.mode==='light'||p.mode==='dark'||p.mode==='system')){
    setAppearance(cur=>{
     const next=normalizeAppearance({...cur,mode:p.mode as 'light'|'dark'|'system'});
     saveAppearance(next);
     if(localCoreReadyRef.current)void saveUiPreferences(next).catch(()=>{});
     return next;
    });
   }
  });
  bind<{page?:string;settings_target?:string|null;node_id?:string|null;report_id?:string|null}>('memoweave-workspace-navigate',p=>{
   if(!p?.page)return;
   userNavigated.current=true;
   onboardingNavigateRef.current();
   setCaptureHubOpen(false);
   if(p.page==='chat'){
    setSettings(false);setPage('chat');
   }else if(p.page==='timeline'){
    setSettings(false);setPage('timeline');
    if(p.report_id){setReportTarget(p.report_id);setTimelineTab('reports')}
    else{setTimelineTab('records')}
   }else if(p.page==='graph'){
    setSettings(false);setPersonTarget(null);setGraphPeopleOpen(false);setGraphTarget(null);
    setGraphNodeTarget(p.node_id?p.node_id:null);
    setPage('graph');
   }else if(p.page==='people'){
    setSettings(false);setGraphTarget(null);setGraphNodeTarget(null);
    setPersonTarget(p.node_id?p.node_id:null);
    setGraphPeopleOpen(true);setGraphPeopleNonce(n=>n+1);setPage('graph');
   }else if(p.page==='settings'){
    const rawTarget=p.settings_target?.trim()??'';
    const resolved:SettingsTarget=rawTarget&&rawTarget in settingsTargets?(rawTarget as SettingsTarget):'capture';
    setSettingsTarget(resolved);setSettingsNonce(n=>n+1);setSettings(true);
   }
  });
  bind<unknown>('memoweave://shortcut-quick-search',()=>{setSearchOpen(true)});
  bind<unknown>('memoweave://shortcut-toggle-perception',()=>{
   void (async()=>{
    try{
     const cur=await request({kind:'get_capture_control'});
     if(cur.kind!=='capture_control')return;
     if(cur.control.blocked_by_emergency){toast.warning('当前处于急停状态，请先在采集控制中恢复后台工作');return}
     const next=await request(cur.control.paused?{kind:'resume_paused_capture',expected_version:cur.control.version}:{kind:'pause_all_capture'});
     if(next.kind==='capture_control'){toast.success(next.control.paused?'已通过快捷键暂停本机感知采集':'已通过快捷键恢复本机感知采集');setSettingsRevision(n=>n+1)}
    }catch(e){toast.error((e as Error).message||'切换感知采集状态失败')}
   })();
  });
  bind<AudioKnowledgeActivity>('memoweave-audio-activity',act=>{
   if(!act?.id)return;
   audioEventHandlersRef.current.record(act);
   if(act.stage==='filed_project'||act.stage==='filed_timeline'||act.stage==='pending_attribution'){
    audioEventHandlersRef.current.refreshView();
   }
   if(act.stage==='filed_project'||act.stage==='filed_timeline'){
    triggerFilingCelebration();
   }
   if(seenAudioToastRef.current.get(act.id)===act.stage)return;
   seenAudioToastRef.current.set(act.id,act.stage);
   if(seenAudioToastRef.current.size>120){
    const firstKey=seenAudioToastRef.current.keys().next().value;
    if(firstKey)seenAudioToastRef.current.delete(firstKey);
   }
   const spec=buildAudioActivityToast(act);
   if(!spec)return;
   const action=spec.actionLabel&&spec.actionKind?{
    label:spec.actionLabel,
    onClick:()=>{
     if(spec.actionKind==='attribution')audioEventHandlersRef.current.openAttribution();
     else if(spec.actionKind==='timeline'&&act.timeline_entry_id)audioEventHandlersRef.current.openEvent(act.timeline_entry_id);
     else if(spec.actionKind==='graph'&&act.project_id)audioEventHandlersRef.current.openGraph(act.project_id);
    },
   }:undefined;
   const opts={description:spec.description,duration:4800,action};
   if(spec.kind==='success')toast.success(spec.title,opts);
   else if(spec.kind==='info')toast.info(spec.title,opts);
   else toast.warning(spec.title,opts);
  });
  return()=>{alive=false;unlisteners.forEach(fn=>fn())};
 },[]);
 const memoryReady=!!status?.core_ready&&status.memory_ready!==false;
 const timeline=useTimeline(date,memoryReady,targetCursor,evidenceRevision,viewScopeRevision),{items,coverage}=timeline;
 const dateButton=useRef<HTMLButtonElement>(null),eventList=useRef<HTMLDivElement>(null),anchor=useRef<{date:string;id:string;offset:number;scroll:number}|null>(null),readingPosition=useRef<{date:string;scroll:number}|null>(null);
 const dismissCalendar=useCallback(()=>{setCalendar(false);dateButton.current?.focus()},[]);
 const [target,setTarget]=useState<EventJumpTarget|null>(()=>{const init=initialTarget();return init?{id:init,nonce:1}:null}),[selected,setSelected]=useState<Item|null>(null),[chatQuote,setChatQuote]=useState<Item|null>(null);
 const closeTaskDrawer=useCallback(()=>{
  setTaskDrawerOpen(false);
  const prev=taskDrawerTriggerRef.current;
  taskDrawerTriggerRef.current=null;
  requestAnimationFrame(()=>{if(prev&&prev.isConnected)prev.focus({preventScroll:true})});
 },[]);
 const openTaskDrawerWithFocus=useCallback((taskId:string|null)=>{
  taskDrawerTriggerRef.current=document.activeElement as HTMLElement|null;
  setFocusedTask(taskId);
  setTaskDrawerOpen(true);
 },[]);
 const navContextRef=useRef({page,timelineTab,date,graphPeopleOpen,graphNodeTarget,settings,onboardingOpen:onboarding.open});
 navContextRef.current={page,timelineTab,date,graphPeopleOpen,graphNodeTarget,settings,onboardingOpen:onboarding.open};
 const pushCurrentToTrail=useCallback(()=>{
  const cur=navContextRef.current;
  if(cur.settings||cur.onboardingOpen)return;
  setNavTrail(stack=>pushNavigationTrail(stack,{
   page:cur.page,
   timelineTab:cur.timelineTab,
   date:cur.date,
   graphPeopleOpen:cur.graphPeopleOpen,
   graphNodeId:cur.graphNodeTarget,
  }));
 },[]);
 const returnTrailLabel=navTrail.length>0?formatReturnTrailLabel(navTrail[navTrail.length-1]):null;
 const handleReturnTrail=useCallback(()=>{
  const {entry,nextStack}=popNavigationTrail(navTrail);
  if(!entry)return;
  setNavTrail(nextStack);
  userNavigated.current=true;
  onboardingNavigateRef.current();
  setSettings(false);
  if(entry.page==='chat'){
   setPage('chat');
   return;
  }
  if(entry.page==='graph'){
   setGraphPeopleOpen(Boolean(entry.graphPeopleOpen));
   if(entry.graphPeopleOpen)setGraphPeopleNonce(n=>n+1);
   setGraphNodeTarget(entry.graphNodeId??null);
   setPersonTarget(null);
   setGraphTarget(null);
   setPage('graph');
   return;
  }
  if(entry.date)setDate(entry.date);
  setTarget(null);
  setTimelineTab(entry.timelineTab??'records');
  setPage('timeline');
 },[navTrail]);

 const polling=useAppPolling({status,setStatus,memoryReady,captureHubOpen,settingsRevision,bumpSettingsRevision});
 const savedChat=useSavedChatSessions(!!status?.core_ready&&(status.mode==='local'||status.mode==='ui_contract'));
 const bgChat=useChatBackgroundSnapshot();
 const mergedChatSessions=useMemo(
  ()=>mergeLiveSessionsIntoSidebar(savedChat.sessions,bgChat.liveSessions),
  [savedChat.sessions,bgChat.liveSessions],
 );
 useEffect(()=>{
  chatBackgroundStore.connect({onSessionsSynced:savedChat.onSessionsSynced});
 },[savedChat.onSessionsSynced]);
 useEffect(()=>{
  chatBackgroundStore.syncSavedSessionsMetadata(savedChat.sessions);
 },[savedChat.sessions]);
 useEffect(()=>{
  chatBackgroundStore.setViewState(!settings&&!onboarding.open&&page==='chat',savedChat.activeSessionId||null);
 },[settings,onboarding.open,page,savedChat.activeSessionId]);
 useEffect(()=>{
  chatBackgroundStore.notifyGlobalStopped(Boolean(status?.global_stopped));
 },[status?.global_stopped]);
 const openUpdateSettingsRef=useRef<()=>void>(()=>{});
 const autoUpdate=useAppAutoUpdate({
  connected:localCoreReady,
  onOpenUpdateSettings:()=>openUpdateSettingsRef.current(),
 });

 useEffect(()=>{
  function onKey(e:KeyboardEvent){
   if((e.ctrlKey||e.metaKey)&&!e.altKey&&!e.isComposing&&e.key.toLowerCase()==='k'){e.preventDefault();setShortcutsOpen(false);setSearchOpen(v=>!v);return}
   const shortcutAction=resolveShortcutsOverlayAction(
    {key:e.key,code:e.code,ctrlKey:e.ctrlKey,metaKey:e.metaKey,altKey:e.altKey,shiftKey:e.shiftKey,isComposing:e.isComposing,keyCode:e.keyCode,defaultPrevented:e.defaultPrevented},
    (e.target as HTMLElement|null)??(document.activeElement as HTMLElement|null),
    Boolean(searchOpen||shortcutsOpen||feedbackOpen||document.querySelector('dialog[open], [aria-modal="true"]')),
   );
   if(shortcutAction==='toggle'){
    e.preventDefault();
    e.stopPropagation();
    setSearchOpen(false);
    setShortcutsOpen(v=>!v);
    return;
   }
   if(shortcutAction==='open'){
    e.preventDefault();
    e.stopPropagation();
    setShortcutsOpen(true);
    return;
   }
   if((e.ctrlKey||e.metaKey)&&!e.altKey&&!e.shiftKey&&!e.isComposing&&e.key.toLowerCase()==='n'){
    if(document.querySelector('dialog[open], [aria-modal="true"]'))return;
    e.preventDefault();
    e.stopPropagation();
    userNavigated.current=true;onboarding.navigate();setNavTrail([]);setSettings(false);setPage('chat');savedChat.onNewChat();
    return;
   }
   if(navTrail.length>0&&!settings&&!onboarding.open&&isAltBackShortcut(
    {key:e.key,altKey:e.altKey,ctrlKey:e.ctrlKey,metaKey:e.metaKey,shiftKey:e.shiftKey,isComposing:e.isComposing,keyCode:e.keyCode,defaultPrevented:e.defaultPrevented},
    (e.target as HTMLElement|null)??(document.activeElement as HTMLElement|null),
    Boolean(searchOpen||shortcutsOpen||feedbackOpen||taskDrawerOpen||document.querySelector('dialog[open], [aria-modal="true"]')),
   )){
    e.preventDefault();
    e.stopPropagation();
    handleReturnTrail();
    return;
   }
   if(e.key==='Escape'&&!e.defaultPrevented&&!e.isComposing){
    if(searchOpen||shortcutsOpen||document.querySelector('dialog[open], [aria-modal="true"]:not(.task-drawer)'))return;
    if(taskDrawerOpen){closeTaskDrawer();e.preventDefault();e.stopPropagation();return}
    if(captureHubOpen){setCaptureHubOpen(false);e.preventDefault();e.stopPropagation()}
   }
  }
  function onMouseUp(e:MouseEvent){
   if(e.button!==3||navTrail.length===0||settings||onboarding.open)return;
   if(searchOpen||shortcutsOpen||feedbackOpen||taskDrawerOpen||document.querySelector('dialog[open], [aria-modal="true"]'))return;
   e.preventDefault();
   handleReturnTrail();
  }
  window.addEventListener('keydown',onKey,true);
  window.addEventListener('mouseup',onMouseUp,true);
  return()=>{window.removeEventListener('keydown',onKey,true);window.removeEventListener('mouseup',onMouseUp,true)};
 },[searchOpen,shortcutsOpen,feedbackOpen,captureHubOpen,taskDrawerOpen,onboarding,savedChat,navTrail.length,settings,handleReturnTrail,closeTaskDrawer]);

 useEffect(()=>subscribeDataScopeChange(()=>{setChatQuote(null);setDataRestrictionRevision(n=>n+1)}),[]);
 useEffect(()=>{let active=true;request({kind:'get_status'}).then(async v=>{
  if(!active||v.kind!=='status')return;
  setStatus(v.status);setDate(v.status.today);setTarget(t=>t||(v.status.initial_event?{id:v.status.initial_event,nonce:Date.now()}:null));
  if(v.status.mode!=='local'||!v.status.core_ready||v.status.initial_event||initialTarget())return;
  const sel=await request({kind:'get_agent_selection'}).catch(()=>null);
  if(active&&!userNavigated.current&&(sel?.kind==='agent_selection'?sel.ready:v.status.chat_ready))setPage('chat');
 }).catch(e=>active&&setError(e.message));return()=>{active=false}},[]);

 const statusLoaded=!!status;
 useEffect(()=>{
  if(!target||!statusLoaded)return;
  let active=true;
  const targetId=target.id;
  void (async()=>{
   try{
    const v=await request({kind:'locate_event',event_id:targetId});
    if(active&&v.kind==='located'){
     setTargetCursor(v.cursor??null);
     setDate(v.date);
     setTimelineTab('records');
     setPage('timeline');
     return;
    }
   }catch{
    // Fall through to KB timeline lookup for KB-only entries (todos, notes, watched-folder docs, voice summaries)
   }
   try{
    const snap=await kbQueryTimeline({date:null,archive_mode:'all'});
    if(!active)return;
    const hit=snap.items.find(it=>it.id===targetId);
    if(hit){
     setTargetCursor(null);
     if(hit.occurred_date)setDate(hit.occurred_date);
     if(hit.archived){
      setTarget(cur=>(cur&&cur.id===targetId&&!cur.archived?{...cur,archived:true}:cur));
     }
     setTimelineTab('records');
     setPage('timeline');
     return;
    }
   }catch{
    // Non-fatal fallback
   }
  })();
  return()=>{active=false};
 },[target?.id,target?.nonce,statusLoaded]);
 useEffect(()=>{if(target){const found=items.find(i=>i.id===target.id);if(found)setSelected(found)}},[items,target]);
 useEffect(()=>{if(selected&&timeline.withdrawn.includes(selected.id))setSelected(null)},[selected,timeline.withdrawn]);
 useEffect(()=>{if(!memoryReady||timeline.unavailable){setSelected(null);setChatQuote(null)}},[memoryReady,timeline.unavailable]);
 useEffect(()=>{if(settings||page!=='timeline'||timelineTab!=='records')setCalendar(false)},[page,settings,timelineTab]);
 useLayoutEffect(()=>{const list=eventList.current;if(list)list.scrollTop=readingPosition.current?.date===date?readingPosition.current.scroll:0},[date,page,settings]);
 useLayoutEffect(()=>{const saved=anchor.current,list=eventList.current;if(!saved||!list||timeline.pending)return;anchor.current=null;if(saved.date!==date)return;const row=list.querySelector<HTMLElement>(`[data-event="${CSS.escape(saved.id)}"]`);if(row)list.scrollTop+=row.getBoundingClientRect().top-list.getBoundingClientRect().top-saved.offset;else list.scrollTop=saved.scroll},[items,timeline.pending,date]);

 function rememberTimeline(){userNavigated.current=true;onboarding.navigate();if(eventList.current)readingPosition.current={date,scroll:eventList.current.scrollTop}}
 function openSettings(t:SettingsTarget){rememberTimeline();setCaptureHubOpen(false);setSettingsTarget(t);setSettingsNonce(n=>n+1);setSettings(true)}
 function openModelSettings(explicit?: 'external_agents' | 'builtin_llm' | 'model'){
  if(explicit==='external_agents'||explicit==='builtin_llm'){openSettings(explicit);return}
  void request({kind:'get_agent_selection'})
   .then(sel=>{
    const resolved=sel.kind==='agent_selection'&&sel.selection.choice.backend==='builtin_pi'?'builtin_llm':'external_agents';
    openSettings(resolved);
   })
   .catch(()=>openSettings('external_agents'));
 }
 openUpdateSettingsRef.current=()=>openSettings('app_update');
 function openTask(id:string){rememberTimeline();openTaskDrawerWithFocus(id)}
 function openObservation(id:string|null){rememberTimeline();pushCurrentToTrail();setTarget(null);setObservationTarget(id);setTimelineTab('observations');setPage('timeline');setSettings(false)}
 function openReport(id:string|null){rememberTimeline();pushCurrentToTrail();setReportTarget(id);setTimelineTab('reports');setPage('timeline');setSettings(false)}
 function openPerson(id:string,event:string){rememberTimeline();pushCurrentToTrail();setPersonTarget(id);setGraphTarget(event);setGraphNodeTarget(null);setPage('graph');setSettings(false)}
 function openGraphNode(nodeId:string){rememberTimeline();pushCurrentToTrail();setPersonTarget(null);setGraphPeopleOpen(false);setGraphTarget(null);setGraphNodeTarget(nodeId);setPage('graph');setSettings(false)}
 function openTimelineEvent(eventId:string){rememberTimeline();pushCurrentToTrail();setTimelineFocusRequest(null);setTarget({id:eventId,nonce:Date.now()});setTimelineTab('records');setPage('timeline');setSettings(false)}
 function openConversation(){rememberTimeline();setPage('chat');setSettings(false)}
 async function toggleCaptureFromPalette(){
  try{
   const cur=await request({kind:'get_capture_control'});
   if(cur.kind!=='capture_control')return;
   if(cur.control.blocked_by_emergency){toast.warning('当前处于急停状态，请先在采集设置中恢复后台工作');return}
   const next=await request(cur.control.paused?{kind:'resume_paused_capture',expected_version:cur.control.version}:{kind:'pause_all_capture'});
   if(next.kind==='capture_control'){
    toast.success(next.control.paused?'已暂停本机感知采集':'已恢复本机感知采集');
    setSettingsRevision(n=>n+1);
    polling.refreshCaptureStatus();
   }
  }catch(e){toast.error((e as Error).message||'切换感知采集状态失败')}
 }
 async function startConversationalFolderImport(){
  if(pickingFolderRef.current)return;
  pickingFolderRef.current=true;
  try{
   const pickedPath=await pickLocalFolder('选择要智能整理的资料文件夹');
   if(!pickedPath)return;
   rememberTimeline();
   setSettings(false);
   setPage('chat');
   setFolderImportTrigger({nonce:Date.now(),mode:'path',path:pickedPath,startFreshSession:true});
  }catch(e){
   toast.error((e as Error).message||'打开文件夹选择器失败');
  }finally{
   pickingFolderRef.current=false;
  }
 }
 function openAudioAttributionInChat(){rememberTimeline();setSettings(false);setPage('chat');setAudioAttributionOpenNonce(n=>n+1)}
 audioEventHandlersRef.current={
  record:polling.recordAudioActivity,
  refreshView:refreshViewScope,
  openEvent:openTimelineEvent,
  openGraph:openGraphNode,
  openAttribution:openAudioAttributionInChat,
 };
 function commitDate(value:string){setTarget(null);setTargetCursor(null);setSelected(null);setDate(value)}
 function refreshTimeline(){
  if(timelineTab==='observations'){setObservationRefreshRevision(n=>n+1);return}
  if(timelineTab==='reports'){setReportRefreshRevision(n=>n+1);return}
  const list=eventList.current;if(list){const top=list.getBoundingClientRect().top;const row=Array.from(list.querySelectorAll<HTMLElement>('[data-event]')).find(r=>r.getBoundingClientRect().bottom>top+52);if(row)anchor.current={date,id:row.dataset.event!,offset:row.getBoundingClientRect().top-top,scroll:list.scrollTop}}setRecordsRefreshRevision(n=>n+1);timeline.refresh();
 }

 const canGoNextDate=!!(date&&status?.today&&date<status.today);
 const effectiveTheme=resolvedAppearanceMode(appearance.mode);
 const activeAudioRimPhase=useMemo<''|'recording'|'processing'|'celebrate'>(()=>{
  if(status?.global_stopped)return '';
  const st=polling.audioStatus;
  if(st?.processing_stage==='recording'||st?.proactive_phase==='recording'||st?.inputs.some(i=>!i.input_stopped&&(i.state==='auto_recording'||i.state==='recording')))return 'recording';
  if(st?.processing_stage==='transcribing'||st?.processing_stage==='filing')return 'processing';
  if(filingCelebrationActive)return 'celebrate';
  return '';
 },[status?.global_stopped,polling.audioStatus,filingCelebrationActive]);
 const toastOnChat=!settings&&!onboarding.open&&page==='chat',toastOnGraph=!settings&&!onboarding.open&&page==='graph';
 const toastAtTop=toastOnChat||toastOnGraph;
 useLayoutEffect(()=>{toast.dismiss()},[page,settings,onboarding.open]);
 useEffect(()=>{
  const release=()=>{document.querySelectorAll('[data-sonner-toaster]').forEach(el=>{el.dispatchEvent(new PointerEvent('pointerout',{bubbles:true,relatedTarget:document.body}));el.dispatchEvent(new MouseEvent('mouseout',{bubbles:true,relatedTarget:document.body}));el.dispatchEvent(new PointerEvent('pointerleave',{bubbles:false}));el.dispatchEvent(new MouseEvent('mouseleave',{bubbles:false}))})};
  const onClick=(e:MouseEvent)=>{if((e.target as HTMLElement|null)?.closest('[data-sonner-toast] [data-button]'))requestAnimationFrame(release)};
  document.addEventListener('click',onClick,true);
  return()=>document.removeEventListener('click',onClick,true);
 },[]);

 return <><Toaster key={toastAtTop?'toast-top':'toast-bottom'} position={toastAtTop?'top-center':'bottom-center'} offset={toastOnGraph?56:(toastOnChat?8:18)} expand={false} visibleToasts={1} theme={effectiveTheme} toastOptions={{duration:2800}}/><div className="app">
  <DesktopCloseDialog/>
  <KeyboardShortcutsModal open={shortcutsOpen} onClose={()=>setShortcutsOpen(false)}/>
  <FeedbackModal
   open={feedbackOpen}
   onClose={()=>setFeedbackOpen(false)}
   diagnosticsInput={{
    appVersion:polling.runtimeStatus?.app_version,
    distributionMode:polling.runtimeStatus?.distribution_mode,
    appearanceMode:effectiveTheme,
    fontSizePx:appearance.font_size_px,
    memoryReady,
    proactiveAudioEnabled:Boolean(polling.audioStatus?.proactive_enabled),
   }}
  />
  <AppSidebar
   settings={settings} onboardingOpen={onboarding.open} page={page} settingsTarget={settingsTarget}
   status={status} audioStatus={polling.audioStatus} recentAudioActivities={polling.recentAudioActivities} perceptionStatus={polling.perceptionStatus}
   memoryReady={memoryReady} settingsRevision={settingsRevision} captureHubOpen={captureHubOpen}
   proactiveBusy={polling.proactiveBusy} proactiveError={polling.proactiveError}
   hasPendingUpdate={autoUpdate.hasPendingUpdate}
   chatSessions={mergedChatSessions} activeChatSessionId={savedChat.activeSessionId}
   streamingSessionIds={bgChat.streamingSessionIds}
   unreadReadySessionIds={bgChat.unreadReadySessionIds}
   onExitSettings={()=>{setSettings(false);polling.refreshCaptureStatus()}}
   onSelectSettingsGroup={id=>{setSettingsTarget(id);setSettingsNonce(n=>n+1)}}
   onOpenSearch={()=>setSearchOpen(true)}
   onSelectPage={p=>{rememberTimeline();setNavTrail([]);if(p==='graph'){setGraphPeopleOpen(false);setPersonTarget(null)}if(p==='chat'){savedChat.onNewChat({silent:true})}setPage(p);setSettings(false)}}
   onNewChat={()=>{rememberTimeline();setNavTrail([]);setSettings(false);setPage('chat');savedChat.onNewChat()}}
   onSelectChatSession={session=>{rememberTimeline();setNavTrail([]);setSettings(false);setPage('chat');savedChat.onSelectSession(session)}}
   onDeleteChatSession={id=>void savedChat.onDeleteSession(id)}
   onRenameChatSession={(s,t)=>void savedChat.onRenameSession(s,t)}
   onTogglePinChatSession={s=>void savedChat.onTogglePinSession(s)}
   onCaptureHubOpenChange={setCaptureHubOpen}
   onToggleProactive={polling.toggleProactiveFromHub}
   onOpenSettings={openSettings}
   onOpenEvent={openTimelineEvent}
   onOpenGraphNode={openGraphNode}
   onOpenAudioAttribution={openAudioAttributionInChat}
   onPerceptionStatus={polling.setPerceptionStatus}
   onRefreshStatus={polling.refreshStatus}
   onRefreshCaptureStatus={polling.refreshCaptureStatus}
   onOpenTask={openTask}
   onNotificationsOpenChange={setNotificationsOpen}
   onNotificationAction={action=>{rememberTimeline();if(action==='open_conversation'){setPage('chat');setSettings(false)}else if(action==='open_tasks'){openTaskDrawerWithFocus(null)}else setSettings(true)}}
   onToggleSettingsGear={()=>{if(settings){setSettings(false);return}openSettings(settingsTarget)}}
  />
  <main className={notificationsOpen?'with-notifications':undefined}>
   <div className="living-perception-rim" data-active={activeAudioRimPhase?'true':undefined} data-phase={activeAudioRimPhase||undefined} aria-hidden="true"/>
   <div className="window-controls-slot"><WindowControls/></div>
   {(!settings&&(onboarding.open||page==='timeline'))&&<TimelineTopBar onboardingOpen={onboarding.open} page={page} timelineTab={timelineTab} date={date} today={status?.today} memoryReady={memoryReady} calendar={calendar} canGoNextDate={canGoNextDate} pending={timeline.pending} notice={timeline.notice} dateButtonRef={dateButton} returnTrailLabel={returnTrailLabel} onReturnTrail={handleReturnTrail} onCommitDate={commitDate} onToggleCalendar={()=>setCalendar(v=>!v)} onSelectTab={tab=>{if(tab==='reports')setReportTarget(null);setTimelineTab(tab)}} onRefresh={refreshTimeline}/>}
   <AppUpdatePushBanner updater={autoUpdate} onOpenSettings={()=>openSettings('app_update')}/>
   <SlimOnboardingBanner runtimeStatus={polling.runtimeStatus} dismissed={polling.slimBannerDismissed} onDismiss={polling.dismissSlimBanner} onOpenRuntimeSettings={()=>openSettings('runtime')} onHydrated={polling.refreshStatus}/>
   {searchOpen&&<Suspense fallback={null}><QuickSearchModal
     open={searchOpen}
     memoryReady={memoryReady}
     chatSessions={mergedChatSessions}
     appearance={appearance}
     today={status?.today}
     capturePaused={Boolean(status?.sources.some(s=>s.state==='paused')||polling.audioStatus?.proactive_phase==='paused')}
     captureBlocked={Boolean(status?.global_stopped)}
     proactiveEnabled={Boolean(polling.audioStatus?.proactive_enabled)}
     onClose={()=>setSearchOpen(false)}
     onOpenMemorySettings={()=>openSettings('memory')}
     onOpenTask={openTask}
     onOpenEvent={openTimelineEvent}
     onOpenGraph={()=>{rememberTimeline();setNavTrail([]);setGraphPeopleOpen(false);setPersonTarget(null);setPage('graph');setSettings(false)}}
     onOpenGraphNode={openGraphNode}
     onAskChat={prompt=>{rememberTimeline();pushCurrentToTrail();setChatDraftPrompt({nonce:Date.now(),text:prompt});setPage('chat');setSettings(false)}}
     onNewChat={()=>{rememberTimeline();setNavTrail([]);setSettings(false);setPage('chat');savedChat.onNewChat()}}
     onSelectChatSession={session=>{rememberTimeline();setNavTrail([]);setSettings(false);setPage('chat');savedChat.onSelectSession(session)}}
     onOpenTimelineDate={d=>{rememberTimeline();pushCurrentToTrail();setTimelineFocusRequest(null);commitDate(d);setTimelineTab('records');setPage('timeline');setSettings(false)}}
     onOpenCommitments={()=>{rememberTimeline();pushCurrentToTrail();setTarget(null);setTimelineTab('records');setTimelineFocusRequest({nonce:Date.now(),mode:'commitments'});setPage('timeline');setSettings(false)}}
     onOpenWeeklyBriefing={()=>{rememberTimeline();pushCurrentToTrail();setTarget(null);setTimelineTab('records');setTimelineFocusRequest({nonce:Date.now(),mode:'weekly'});setPage('timeline');setSettings(false)}}
     onOpenDeepWeave={()=>{rememberTimeline();pushCurrentToTrail();setGraphPeopleOpen(false);setPersonTarget(null);setGraphDeepWeaveNonce(n=>n+1);setPage('graph');setSettings(false)}}
     onOpenPeople={()=>{rememberTimeline();pushCurrentToTrail();setGraphTarget(null);setGraphNodeTarget(null);setPersonTarget(null);setGraphPeopleOpen(true);setGraphPeopleNonce(n=>n+1);setPage('graph');setSettings(false)}}
     onOpenTasksDrawer={()=>{rememberTimeline();openTaskDrawerWithFocus(null)}}
     onOpenSettingsTarget={openSettings}
     onStartFolderImport={()=>void startConversationalFolderImport()}
     onAppearanceChange={next=>{handleAppearanceChange(next);toast.success(`外观已切换为${next.mode==='system'?'跟随系统':next.mode==='dark'?'深色曜石':'浅色珍珠'}`)}}
     onToggleCapture={()=>void toggleCaptureFromPalette()}
     onOpenShortcuts={()=>setShortcutsOpen(true)}
    /></Suspense>}
   {calendar&&date&&status&&<DatePicker selected={date} today={status.today} connected={status.core_ready} onCommit={commitDate} onDismiss={dismissCalendar}/>}
   {status?.mode==='demo'&&<div className="mode-banner" role="status">{status.chat_ready?'公开演示资料 · 已连接本机Codex，仅用于夹具验证':'演示适配器 · 示例不是真实采集，未连接Agent'}</div>}
   {status?.mode==='ui_contract'&&<div className="mode-banner" role="status">{status.detail}</div>}
   {error&&<div className="error" role="alert">{error}<button type="button" onClick={()=>setError('')} aria-label="关闭提示">×</button></div>}
   {settings?<Suspense fallback={<div className="workspace-loading">加载中…</div>}><SettingsWorkspace status={status} audioStatus={polling.audioStatus} recentAudioActivities={polling.recentAudioActivities} memoryReady={memoryReady} revision={settingsRevision} target={settingsTarget} targetNonce={settingsNonce} onTarget={setSettingsTarget}
     refresh={polling.refreshStatus} modelChanged={refreshViewScope} guide={onboarding} appearance={appearance} onAppearance={handleAppearanceChange}
     onGuide={()=>{setSettings(false);void onboarding.start()}} onClose={()=>{setSettings(false);polling.refreshCaptureStatus()}} onStartFolderImport={()=>void startConversationalFolderImport()} onOpenEvent={openTimelineEvent} onOpenGraphNode={openGraphNode} onOpenAudioAttribution={openAudioAttributionInChat}
     appVersion={polling.runtimeStatus?.app_version} updaterConfigured={polling.runtimeStatus?.updater_configured} autoUpdate={autoUpdate} onOpenFeedback={()=>setFeedbackOpen(true)}/></Suspense>
   :onboarding.open?<Suspense fallback={<div className="workspace-loading">加载中…</div>}><OnboardingPanel guide={onboarding} connected={!!status?.core_ready&&status.mode==='local'} memoryEnabled={memoryReady} refreshRevision={settingsRevision} onChanged={polling.refreshStatus} onModelChanged={refreshViewScope} onNavigate={t=>{if(t==='settings')openSettings('capture');else{rememberTimeline();setSettings(false);setPage(t)}}} onStartFolderImport={()=>void startConversationalFolderImport()} onCompleted={()=>{userNavigated.current=true;setSettings(false);setPage('chat')}}/></Suspense>:page==='timeline'?<section className="timeline">
    {timelineTab==='reports'?<Suspense fallback={<div className="workspace-loading">加载中…</div>}><ReportPane key={reportTarget??'catalogue'} initialReport={reportTarget} connected={!!status?.core_ready&&status.mode==='local'&&memoryReady} restrictionRevision={dataRestrictionRevision} refreshRevision={reportRefreshRevision} onEvent={openTimelineEvent} onConversation={openConversation}/></Suspense>
     :timelineTab==='observations'?<div className="timeline-body is-observations"><article className="reading"><div className="reading-inner"><Suspense fallback={<div className="workspace-loading">加载中…</div>}><ObservationPane onReviewSaved={refreshViewScope} initialEpisode={observationTarget} connected={!!status?.core_ready&&status.mode==='local'&&memoryReady} refreshRevision={evidenceRevision+observationRefreshRevision} onOpenCaptureSettings={()=>openSettings('capture')}/></Suspense></div></article></div>
     :<Suspense fallback={<div className="workspace-loading">加载中…</div>}><TimelineWorkspace
       date={date} today={status?.today||date} memoryReady={memoryReady} coreReady={!!status?.core_ready} statusDetail={status?.detail||''}
       nativeItems={items} nativePending={timeline.pending} nativeNext={timeline.next} nativeCoverage={coverage} targetEventId={target?.id??null} targetEventNonce={target?.nonce??0} targetEventArchived={Boolean(target?.archived)} timelineFocusRequest={timelineFocusRequest} onConsumeFocusRequest={()=>setTimelineFocusRequest(null)} initialViewState={timelineViewStateRef.current} onViewStateChange={snap=>{timelineViewStateRef.current=snap}}
       restrictionRevision={dataRestrictionRevision} refreshRevision={viewerRevision+recordsRefreshRevision}
       onLoadMoreNative={timeline.more} onCommitDate={commitDate} onOpenSettings={openSettings} onOpenSearch={()=>setSearchOpen(true)}
       onOpenGraph={id=>{rememberTimeline();pushCurrentToTrail();setPersonTarget(null);setGraphNodeTarget(null);setGraphTarget(id);setPage('graph')}}
       onOpenGraphNode={openGraphNode} onOpenPerson={openPerson} onQuoteInChat={item=>{rememberTimeline();pushCurrentToTrail();setChatQuote(item);setPage('chat')}} onReviewSaved={refreshViewScope}
       onStartFolderImport={()=>void startConversationalFolderImport()} onOpenAudioAttribution={openAudioAttributionInChat} onOpenChat={openConversation} onAskInChat={prompt=>{rememberTimeline();pushCurrentToTrail();setChatDraftPrompt({nonce:Date.now(),text:prompt});setPage('chat');setSettings(false)}} onOpenTask={openTask}
      /></Suspense>}
    </section>
   :null}
   <Suspense fallback={<div className="workspace-loading">加载中…</div>}>
    {!settings&&!onboarding.open&&page==='graph'&&<MemoryGraphPane connected={!!status?.core_ready&&(status.mode==='local'||status.mode==='ui_contract')&&memoryReady} eventId={graphTarget} initialNodeId={graphNodeTarget} personId={personTarget} initialPeople={graphPeopleOpen} peopleNonce={graphPeopleNonce} refreshRevision={viewerRevision} colors={colors} fontSizePx={appearance.font_size_px} openDeepWeaveNonce={graphDeepWeaveNonce} returnTrailLabel={returnTrailLabel} onReturnTrail={handleReturnTrail} onClear={()=>{setGraphTarget(null);setGraphNodeTarget(null);setPersonTarget(null);setGraphPeopleOpen(false)}} onEvent={openTimelineEvent} onObservation={openObservation} onOpenMemorySettings={()=>openSettings('memory')} onOpenModelSettings={openModelSettings} onOpenWatchedFolders={()=>openSettings('watched_folders')} onStartFolderImport={()=>void startConversationalFolderImport()} onStartChatWithGraphContext={ctx=>{rememberTimeline();pushCurrentToTrail();setSettings(false);setPage('chat');setGraphChatContext({nonce:Date.now(),context:ctx})}} onAskChatPrompt={prompt=>{rememberTimeline();pushCurrentToTrail();setChatDraftPrompt({nonce:Date.now(),text:prompt});setPage('chat');setSettings(false)}}/>}
   </Suspense>
   <ConversationPane active={!settings&&!onboarding.open&&page==='chat'} ready={!!status?.chat_ready} quote={chatQuote} onRemoveQuote={()=>setChatQuote(null)} onPreparationTask={openTask} contextRevision={viewerRevision} memoryReady={memoryReady} externalDraft={chatDraftPrompt} onModelSettings={openModelSettings}
     appearance={appearance} onAppearance={handleAppearanceChange} returnTrailLabel={returnTrailLabel} onReturnTrail={handleReturnTrail} onNavigate={p=>{rememberTimeline();if(p==='people'){pushCurrentToTrail();setGraphTarget(null);setPersonTarget(null);setGraphPeopleOpen(true);setGraphPeopleNonce(n=>n+1);setPage('graph');setSettings(false)}else{if(p==='graph'){pushCurrentToTrail();setGraphPeopleOpen(false);setPersonTarget(null)}setPage(p);setSettings(false)}}} onOpenEvent={openTimelineEvent} onOpenGraphNode={openGraphNode} onDataChanged={refreshViewScope} folderImportTrigger={folderImportTrigger} onClearFolderImportTrigger={()=>setFolderImportTrigger(null)} audioAttributionOpenNonce={audioAttributionOpenNonce} graphChatContext={graphChatContext} onClearGraphContext={()=>setGraphChatContext(null)} onReplayOnboarding={()=>{setSettings(false);void onboarding.start()}} onRefreshStatus={polling.refreshStatus}
     savedSessions={savedChat.sessions} selectedSessionRequest={savedChat.selectedSessionRequest} newChatNonce={savedChat.newChatNonce} newChatSilent={savedChat.newChatSilent} onClearSelectedSession={savedChat.onClearSelectedSession} onActiveSessionIdChange={savedChat.onActiveSessionChange} onSessionsSynced={savedChat.onSessionsSynced}
     workspace={{onSettings:openSettings,onOpenReport:openReport,onOpenObservation:openObservation,onOpenObservations:()=>openObservation(null)}}/>
   {taskDrawerOpen&&<div className="task-drawer-backdrop" onMouseDown={e=>{if(e.target===e.currentTarget)closeTaskDrawer()}}><aside className="task-drawer" role="dialog" aria-modal="true" aria-label="待办与交办核对"><div className="task-drawer-header"><h2>待办与交办核对</h2><button type="button" aria-label="关闭待办核对" onClick={closeTaskDrawer}>关闭 ×</button></div><div className="task-drawer-body"><Suspense fallback={<div className="workspace-loading">加载中…</div>}><TaskQueuePane focusTask={focusedTask} connected={!!status?.core_ready&&status.mode==='local'&&memoryReady} refreshRevision={evidenceRevision} onChanged={polling.refreshStatus}/></Suspense></div></aside></div>}
  </main>
 </div></>;
}
createRoot(document.getElementById('root')!).render(<AppErrorBoundary><App/></AppErrorBoundary>);

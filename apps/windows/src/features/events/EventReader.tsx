import {EventDataControl} from './EventDataControl';
import {Fragment,useCallback,useEffect,useMemo,useRef,useState,type ReactNode} from 'react';
import {FileText,Image as ImageIcon,Mic} from 'lucide-react';
import {request,type EventDetail,type Item} from '../../bridge';
import {splitSourcePath} from '../../lib/formatPath';
import {subscribeStateChange} from '../../lib/useEventSync';
import {SourceDrawer} from '../evidence/SourceDrawer';
import {nextActiveSourceAfterRefresh,resolveActiveSourceAfterRefresh,selectionFromSource,stableSourceKey,type ActiveSourceSelection,type SourceRefreshPolicy} from '../evidence/sourceSelectionHelpers';
import {AudioRecordEnhancements} from './AudioRecordEnhancements';
import './events.css';
import {EventVisualSection} from './EventVisualSection';
import {stripLegacyVisualSummary} from './visualText';
import {ProjectCorrection} from './ProjectCorrection';
import {SpeakerReview} from './SpeakerReview';

const stages:Record<string,string>={
 note:'工作手记',decision:'关键决策',milestone:'里程碑',meeting:'会议纪要',todo:'待办事项',voice:'语音记录',
 curated_digest:'智能梳理摘要',import_doc:'导入文档记录',import_batch:'导入资料批次',mobile_memo:'手机同步备忘',
 import_receipt_recovered:'恢复资料接收回执',import_started:'资料导入批次',mentioned:'工作提及',assigned:'收到交办',planned:'工作计划',viewed:'查看记录',editing:'正在编辑',contents_changed:'内容发生变化',artifact_available:'产物可用',draft_created:'已形成草稿',saved_copy:'副本已保存',submission_attempted:'已尝试提交',submission_failed:'提交未成功',delivered:'已有交付回执',accepted:'已验收',unknown_result:'结果待核对',cancelled:'已取消',
};
const levels:Record<string,string>={
 native_receipt:'本机导入记录',manual:'用户手动记录',mobile:'手机局域网同步',curated:'本地智能梳理',import:'导入资料解析',
 reported:'原话陈述',observed:'可见观察',user_confirmed:'用户确认',tool_verified:'工具核验',
};
const contributions:Record<string,string>={
 user_authored:'本人录入与整理',self_authored:'本人创作',agent_assisted:'Agent协助',collaborative:'协作完成',reviewed_others:'审核他人工作',team_only:'团队成果',unknown:'个人贡献待核对',
};
const KB_STAGES=new Set(['note','decision','milestone','meeting','todo','curated_digest','import_doc','import_batch','mobile_memo']);
const taskStates:Record<string,string>={awaiting_clarification:'待澄清',pending:'待开始',in_progress:'进行中',waiting_others:'等待他人',blocked:'受阻',awaiting_acceptance:'待验收',completed:'已完成',cancelled:'已取消'};

function SourceTypeIcon({kind}:{kind:string}){
 if(['microphone','system_audio','imported_audio','audio','voice'].includes(kind)){
  return <Mic size={15} strokeWidth={1.75} aria-hidden="true"/>;
 }
 if(['screen','imported_image'].includes(kind)){
  return <ImageIcon size={15} strokeWidth={1.75} aria-hidden="true"/>;
 }
 return <FileText size={15} strokeWidth={1.75} aria-hidden="true"/>;
}

function isAudioSourceKind(kind:string){
 return ['microphone','system_audio','imported_audio','audio','voice'].includes(kind);
}

function formatSourceHms(value:string){
 const first=value.split(' — ')[0]?.trim();
 if(!first)return '';
 const d=new Date(first);
 if(!Number.isNaN(d.valueOf())){
  return d.toLocaleTimeString('zh-CN',{hour12:false,hour:'2-digit',minute:'2-digit',second:'2-digit'});
 }
 const m=first.match(/(\d{2}:\d{2}(?::\d{2})?)/);
 return m?m[1]:'';
}

function audioSourceSubtitle(s:EventDetail['sources'][number]){
 const hms=formatSourceHms(s.original_time);
 const raw=s.units.map(u=>u.text.replace(/\s+/g,' ').trim()).find(Boolean)||'';
 const chars=Array.from(raw);
 const excerpt=chars.length>28?`${chars.slice(0,28).join('')}…`:raw;
 return [hms,excerpt].filter(Boolean).join(' · ');
}

function sourceKindShort(kind:string){
 if(['microphone','system_audio','imported_audio','audio','voice'].includes(kind))return '语音';
 if(['screen','imported_image'].includes(kind))return '图像';
 return '文档';
}

function renderInlineMd(text:string):ReactNode{
 return text.split(/(\*\*[^*]+\*\*|`[^`]+`)/g).map((part,idx)=>{
  if(part.startsWith('**')&&part.endsWith('**')&&part.length>4)return <strong key={idx}>{part.slice(2,-2)}</strong>;
  if(part.startsWith('`')&&part.endsWith('`')&&part.length>2)return <code key={idx}>{part.slice(1,-1)}</code>;
  return <Fragment key={idx}>{part}</Fragment>;
 });
}

function EventBodyMarkdown({text}:{text:string}){
 const lines=text.split(/\r?\n/);
 const nodes:ReactNode[]=[];
 let bullets:ReactNode[]=[];
 const flushBullets=(key:string)=>{
  if(bullets.length){nodes.push(<ul key={key} className="event-body-list">{bullets}</ul>);bullets=[]}
 };
 lines.forEach((raw,i)=>{
  const line=raw.trim();
  if(!line){flushBullets(`ul-${i}`);return}
  const heading=line.match(/^#{1,6}\s+(.+)$/);
  if(heading){flushBullets(`ul-${i}`);nodes.push(<h4 key={`h-${i}`} className="event-body-h">{renderInlineMd(heading[1])}</h4>);return}
  const cb=line.match(/^[-*+]\s+\[([ xX])\]\s+(.+)$/);
  if(cb){bullets.push(<li key={`cb-${i}`} className="is-check">{cb[1].toLowerCase()==='x'?'☑ ':'☐ '}{renderInlineMd(cb[2])}</li>);return}
  const li=line.match(/^[-*+•]\s+(.+)$/);
  if(li){bullets.push(<li key={`li-${i}`}>{renderInlineMd(li[1])}</li>);return}
  // Split inline " - key：val - key2：val2" flattened bullet chains into crisp readable list items!
  if(/^-\s+.+\s+-\s+/.test(line)){
   const parts=line.split(/\s+-\s+/).map(p=>p.replace(/^-\s+/,'').trim()).filter(Boolean);
   parts.forEach((p,j)=>bullets.push(<li key={`fl-${i}-${j}`}>{renderInlineMd(p)}</li>));
   return;
  }
  flushBullets(`ul-${i}`);
  nodes.push(<p key={`p-${i}`}>{renderInlineMd(line)}</p>);
 });
 flushBullets('ul-end');
 return <div className="event-body-md">{nodes}</div>;
}

function stripConcatenatedBody(raw:string):string{
 const clean=raw.trim();
 const dashIdx=clean.indexOf(' — ');
 if(dashIdx>=4&&clean.length>42)return clean.slice(0,dashIdx).trim();
 return clean;
}

export function EventReader({item,restrictionRevision,refreshRevision=0,hideDataControl=false,onReviewSaved,onPerson}:{item:Item;restrictionRevision:number;refreshRevision?:number;hideDataControl?:boolean;onReviewSaved?:()=>void;onPerson?:(id:string)=>void}){
 const [detail,setDetail]=useState<EventDetail|null>(null),[error,setError]=useState(''),[loading,setLoading]=useState(true),[activeSource,setActiveSource]=useState<ActiveSourceSelection|null>(null),[pendingSeekMs,setPendingSeekMs]=useState<number|null>(null);
 const [correcting,setCorrecting]=useState(false),[feedbackNotice,setFeedbackNotice]=useState('');
 const [speakerReview,setSpeakerReview]=useState<{key:string;label:string;sourceSelection:ActiveSourceSelection}|null>(null);
 const [sourcesExpanded,setSourcesExpanded]=useState(false);
 const [sourceFilter,setSourceFilter]=useState('');
 const correctionTrigger=useRef<HTMLButtonElement>(null);
 const closeCorrection=useCallback(()=>{setCorrecting(false);correctionTrigger.current?.focus()},[]);
 const generation=useRef(0),inFlight=useRef(false),sourceTrigger=useRef<HTMLButtonElement|null>(null),pinnedSourceRef=useRef<ActiveSourceSelection|null>(null);
 const closeSource=useCallback(()=>{pinnedSourceRef.current=null;setPendingSeekMs(null);setActiveSource(null);sourceTrigger.current?.focus()},[]);

 const refresh=useCallback(async(force=true,policy:SourceRefreshPolicy={})=>{
  if(!force&&inFlight.current)return;
  inFlight.current=true;
  const token=++generation.current;
  if(force)setLoading(true);
  try {
   const view=await request({kind:'event_detail',event_id:item.id});
   if(token!==generation.current)return;
   if(view.kind!=='event_detail'||view.detail.id!==item.id)throw new Error('记录响应无效，请重新打开。');
   const currentSources=view.detail.sources;
   const effectivePolicy:SourceRefreshPolicy=policy.resetSource
    ?policy
    :{...policy,preserveSource:policy.preserveSource!==undefined?policy.preserveSource:(pinnedSourceRef.current??undefined)};
   setDetail(view.detail);
   setActiveSource(selected=>nextActiveSourceAfterRefresh(currentSources,selected,effectivePolicy));
   setSpeakerReview(review=>{
    if(!review||policy.resetSource)return null;
    const matched=resolveActiveSourceAfterRefresh(currentSources,review.sourceSelection.id,review.sourceSelection.sourceKey,review.sourceSelection.revision);
    if(!matched||!matched.units.some(unit=>unit.speaker_review_key===review.key))return null;
    return {...review,sourceSelection:selectionFromSource(matched)};
   });
   setError('');
  }catch(error){
   if(token===generation.current){pinnedSourceRef.current=null;setDetail(null);setActiveSource(null);setSpeakerReview(null);setError(error instanceof Error?error.message:'事件详情暂不可读。')}
  }finally{
   if(token===generation.current){setLoading(false);inFlight.current=false}
  }
 },[item.id]);

 useEffect(()=>{pinnedSourceRef.current=null;setDetail(null);setActiveSource(null);setSpeakerReview(null);setSourcesExpanded(false);setSourceFilter('');void refresh(true,{resetSource:true});const unsub=subscribeStateChange(['data'],()=>void refresh(false));const interval=setInterval(()=>{if(!document.hidden)void refresh(false)},10000);return()=>{generation.current++;clearInterval(interval);unsub()}},[refresh,restrictionRevision]);
 const lastRefreshRevision=useRef(refreshRevision);
 useEffect(()=>{if(lastRefreshRevision.current===refreshRevision)return;lastRefreshRevision.current=refreshRevision;void refresh(true)},[refreshRevision,refresh]);

 const shown=detail?.id===item.id?detail:null,source=shown&&activeSource?resolveActiveSourceAfterRefresh(shown.sources,activeSource.id,activeSource.sourceKey,activeSource.revision):null;
 const filteredSources=useMemo(()=>{
  if(!shown)return [];
  const q=sourceFilter.trim().toLowerCase();
  return q?shown.sources.filter(s=>s.label.toLowerCase().includes(q)):shown.sources;
 },[shown,sourceFilter]);
 const visibleSources=sourcesExpanded?filteredSources:filteredSources.slice(0,10);

 const isKbStage=Boolean(shown&&KB_STAGES.has(shown.stage));
 const cleanItemTitle=stripConcatenatedBody(item.title||'');
 const cleanExtent=shown?.extent?stripConcatenatedBody(shown.extent):'';
 const headingTitle=shown
  ?(isKbStage||shown.stage==='voice'||shown.stage==='import_started'||shown.stage==='import_receipt_recovered'
   ?(cleanItemTitle&&cleanItemTitle!=='发起资料导入'?cleanItemTitle:cleanExtent||stages[shown.stage]||'工作记录')
   :(stages[shown.stage]||cleanItemTitle||'工作进展'))
  :error?'记录暂不可用':cleanItemTitle;
 // Never repeat title as a second subtitle line right underneath H2 (GTUI-R17-05)
 const showExtent=Boolean(
  shown
  && !isKbStage
  && shown.extent
  && shown.extent.trim()!==headingTitle.trim()
  && cleanExtent!==headingTitle.trim()
  && !shown.extent.trim().startsWith(headingTitle.trim()),
 );
 const effectiveVisualSummary=(shown?.visual_summary??item.visual_summary??'').trim();
 const rawBodyText=(shown?.summary||'').trim();
 const bodyText=(effectiveVisualSummary?stripLegacyVisualSummary(rawBodyText):rawBodyText).trim();
 const showSummary=Boolean(bodyText&&bodyText!==headingTitle.trim()&&bodyText!==(shown?.extent||'').trim());
 const firstAudioSource=shown?.sources.find(s=>isAudioSourceKind(s.source_kind))??null;
 const isAudioRecord=Boolean(shown&&(shown.stage==='voice'||Boolean(firstAudioSource)));

 const isImportBatchStage=Boolean(shown&&['import_started','import_receipt_recovered','import_batch'].includes(shown.stage));
 const populatedContribution=shown&&!isKbStage&&!isImportBatchStage&&shown.contribution&&shown.contribution!=='unknown'
  ?(contributions[shown.contribution]||''):'';

 return <><div className="event-reader"><div className="event-reader-heading"><span className="eyebrow">{shown?(stages[shown.stage]||'工作记录'):'工作记录'}</span></div><h2 className="event-reader-title" title={headingTitle}>{headingTitle}</h2>
 {error&&<p className="detail-error" role="alert">{error}</p>}{loading&&!shown&&<p role="status">正在核验记录与来源……</p>}
 {shown&&<>{showExtent&&<p className="event-extent">{shown.extent}</p>}
 {showSummary&&<section className="event-section is-primary-content"><h3>{['import_started','import_receipt_recovered'].includes(shown.stage)?'导入说明':isKbStage?'记录正文':'片段总结'}</h3><EventBodyMarkdown text={bodyText}/></section>}
 <div className="event-meta-chips" aria-label="记录属性">
  <span className="event-meta-chip">{levels[shown.level]||'已记录'}</span>
  {!isImportBatchStage&&shown.project?.name&&<span className="event-meta-chip is-project">项目：{shown.project.name}</span>}
  {!isImportBatchStage&&!isKbStage&&shown.actor&&(
   onPerson
    ?<button type="button" className="event-meta-chip is-person" onClick={()=>onPerson(shown.actor!.id)}>参与人：{shown.actor.name}</button>
    :<span className="event-meta-chip is-person">参与人：{shown.actor.name}</span>
  )}
  {populatedContribution&&<span className="event-meta-chip">{populatedContribution}</span>}
  {shown.review_available&&<button ref={correctionTrigger} type="button" className="event-meta-chip is-action" onClick={()=>{setActiveSource(null);setCorrecting(true)}}>修改项目归属</button>}
 </div>
 {feedbackNotice&&<p className="feedback-notice" role="status">{feedbackNotice}</p>}
 {isAudioRecord&&(
  <AudioRecordEnhancements
   timelineEntryId={shown.id}
   sourceId={firstAudioSource?.source_key||undefined}
   currentProjectId={shown.project?.id??null}
   currentProjectName={shown.project?.name??null}
   onSeekBookmark={firstAudioSource?(offsetMs)=>{setPendingSeekMs(offsetMs);setActiveSource(selectionFromSource(firstAudioSource))}:undefined}
   onMutated={()=>{void refresh(true);onReviewSaved?.()}}
  />
 )}
 <EventVisualSection
  eventId={shown.id}
  keyframePath={shown.keyframe_path??item.keyframe_path}
  visualSummary={shown.visual_summary??item.visual_summary}
  visualStatus={shown.visual_status??item.visual_status}
  visualModel={shown.visual_model??item.visual_model}
  onUpdated={()=>{void refresh(true);onReviewSaved?.()}}
 />
 <section className="event-section">
  <div className="source-section-head">
   <h3>来源依据 · {shown.sources.length}</h3>
   {shown.sources.length>10&&<input type="search" className="source-filter-input" aria-label="筛选来源依据" placeholder="筛选文件名或目录…" value={sourceFilter} onChange={e=>setSourceFilter(e.target.value)}/>}
  </div>
  <div className="source-links">{visibleSources.map((s,idx)=>{
   const {folder,name}=splitSourcePath(s.label);
   const audioSub=isAudioSourceKind(s.source_kind)?audioSourceSubtitle(s):'';
   const subLine=[folder,audioSub].filter(Boolean).join(' · ');
   return <button type="button" key={s.id||`${s.source_revision}:${idx}`} className="source-row" title={subLine?`${s.label} — ${subLine}`:s.label} onClick={event=>{sourceTrigger.current=event.currentTarget;setPendingSeekMs(null);setActiveSource(selectionFromSource(s))}} aria-expanded={Boolean(source&&source.id===s.id)}>
    <span className="source-row-main">
     <SourceTypeIcon kind={s.source_kind}/>
     <span className="source-row-text">
      <strong>{name}</strong>
      {subLine&&<small>{subLine}</small>}
     </span>
    </span>
    <span className="source-row-meta">{sourceKindShort(s.source_kind)} · {s.units.length} 片段</span>
    <span className="source-row-chevron" aria-hidden="true">›</span>
   </button>;
  })}</div>
  {filteredSources.length>10&&<button type="button" className="source-expand-btn" onClick={()=>setSourcesExpanded(v=>!v)}>{sourcesExpanded?'收起来源列表':`展开全部 ${filteredSources.length} 份来源`}</button>}
  {shown.missing_sources>0&&<p className="muted">{shown.missing_sources} 项来源目前不可读。</p>}
  {!shown.sources.length&&<p className="muted">当前没有可读取的来源。</p>}
  {shown.sources.length>0&&!filteredSources.length&&<p className="muted">没有匹配的来源文件。</p>}
 </section>
 {!['import_started','import_receipt_recovered','import_batch'].includes(shown.stage)&&!isKbStage&&shown.tasks_available&&<section className="event-section"><h3>关联任务</h3>{!shown.tasks.length?<p className="muted">选定来源中没有已关联的交办任务。</p>:shown.tasks.map(t=><article className="related-task" key={t.id}><h4>{t.title}</h4><p>{taskStates[t.state]||'状态待核对'}{t.due_original?` · 原始期限：${t.due_original}`:''}</p>{t.requester&&<p>交办人：{t.requester.name}</p>}{t.assignee&&<p>承接人：{t.assignee.name}</p>}{t.protected_fields.length>0&&<p className="muted">包含人工确认字段，冲突需要复核。</p>}</article>)}</section>}
 </>}
 {!hideDataControl&&<EventDataControl key={item.id} selection={{kind:'event',event:item.id}} available={!!shown&&shown.level!=='native_receipt'&&!isKbStage} onApplied={()=>void refresh(true,{resetSource:true})}/>}
 </div>{source&&shown&&<SourceDrawer key={stableSourceKey(source)} source={source} timelineEntryId={shown.id} currentProjectId={shown.project?.id??null} currentProjectName={shown.project?.name??null} initialSeekMs={pendingSeekMs} onClose={closeSource} reviewOpen={!!speakerReview} voiceContext={{context:'event',recordId:shown.id,version:shown.version}} onReviewSpeaker={(key,label)=>setSpeakerReview({key,label,sourceSelection:selectionFromSource(source)})} onSpeakerClaimed={async()=>{const pinned=selectionFromSource(source);pinnedSourceRef.current=pinned;setActiveSource(pinned);try{await refresh(true,{preserveSource:pinned})}finally{if(pinnedSourceRef.current===pinned)pinnedSourceRef.current=null}onReviewSaved?.()}}/>}
 {shown&&speakerReview&&<SpeakerReview context="event" recordId={shown.id} version={shown.version} segmentKey={speakerReview.key} label={speakerReview.label} voiceAvailable={!!source?.media_handle}
   onClose={()=>setSpeakerReview(null)} onApplied={needsReview=>{
     setFeedbackNotice(needsReview?'发言人已确认，相关记录与任务仍需复核。':'发言人已确认。');
     const pinned=speakerReview.sourceSelection;
     setSpeakerReview(null);
     pinnedSourceRef.current=pinned;
     setActiveSource(pinned);
     void refresh(true,{preserveSource:pinned}).finally(()=>{if(pinnedSourceRef.current===pinned)pinnedSourceRef.current=null;onReviewSaved?.()});
   }}/>}
 {shown&&correcting&&<ProjectCorrection eventId={shown.id} version={shown.version} onClose={closeCorrection} onApplied={()=>{setFeedbackNotice('项目归属已修改，关联任务如有冲突仍需复核。');closeCorrection();onReviewSaved?.();void refresh(true)}}/>}</>
}

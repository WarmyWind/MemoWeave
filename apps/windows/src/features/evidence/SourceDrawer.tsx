import {Fragment,useCallback,useEffect,useMemo,useRef,useState,type ReactNode} from 'react';
import {createPortal} from 'react-dom';
import {ChevronDown,ChevronUp,Play,RotateCcw,RotateCw,Search,Star,X} from 'lucide-react';
import {kbListGraph,readSourceMediaChunk,request,type AudioSpeakerClaimResult,type AudioTranscriptUnitUpdatedResult,type DetailAvailability,type DetailSource} from '../../bridge';
import {AudioRecordEnhancements} from '../events/AudioRecordEnhancements';
import {VoiceEnrollment, type VoiceContext} from '../events/VoiceEnrollment';
import {
  clampAudioSeekSeconds,
  findActiveUnitForTimeMs,
  findCorrelatedUnitForBookmark,
  findMatchingTranscriptUnits,
  formatAudioTimeMmSs,
  nextPlaybackRate,
  splitTextForHighlight,
  stepSearchMatchIndex,
  type AudioPlaybackRate,
} from './audioPlaybackHelpers';
import {formatSourceTrackPill,isAudioSourceKind,resolveUnitSpeakerBadge} from './speakerBadgeHelpers';
import {
  ALLOWED_IMAGE_MIMES,
  AUDIO_CHUNK_BYTES,
  computeChunkProgressPercent,
  decodeBase64Bytes,
  formatAudioLoadLabel,
  MAX_AUDIO_MEDIA_BYTES,
  validateAudioChunkHeader,
} from './sourceMediaHelpers';
import {stableSourceKey} from './sourceSelectionHelpers';
import {SpeakerClaimInline,type KnownPersonOption} from './SpeakerClaimInline';
import {TranscriptEditInline} from './TranscriptEditInline';
const reasons:Record<string,string>={expired:'已到期',not_collected:'未保留',pending:'等待处理',parse_failed:'解析未完成',excluded:'已排除',deleted:'已删除',file_missing:'文件缺失',corrupt:'校验失败',permission_denied:'授权已失效',unsupported:'暂不支持',occluded:'画面不可见',paused:'已暂停'};
export function availabilityText(value:DetailAvailability|undefined){if(!value)return '未提供';return value.state==='available'?'可用':value.state==='partial'?`部分可用 · ${reasons[value.reason||'']||'信息不完整'}`:reasons[value.reason||'']||'不可用'}
const sourceTimeFormat = new Intl.DateTimeFormat('zh-CN', {dateStyle: 'short', timeStyle: 'medium'});
export function sourceTimeText(value: string) {
 const [start, end] = value.split(' — ').map(part => new Date(part));
 if (!start || Number.isNaN(start.valueOf()) || (end && (Number.isNaN(end.valueOf()) || end < start))) return value;
 return end ? sourceTimeFormat.formatRange(start, end) : sourceTimeFormat.format(start);
}
function timestamp(ms:number){const seconds=Math.floor(ms/1000);return `${Math.floor(seconds/60)}:${String(seconds%60).padStart(2,'0')}`}
function renderHighlightedPlain(text:string,query?:string):ReactNode{
 if(!query||!query.trim())return text;
 return splitTextForHighlight(text,query).map((seg,i)=>seg.hit?<mark key={i} className="source-match-mark">{seg.text}</mark>:<Fragment key={i}>{seg.text}</Fragment>);
}
function renderInlineMd(text:string,highlightQuery?:string):ReactNode{
 return text.split(/(\*\*[^*]+\*\*|`[^`]+`)/g).map((part,idx)=>{
  if(part.startsWith('**')&&part.endsWith('**')&&part.length>4)return <strong key={idx}>{renderHighlightedPlain(part.slice(2,-2),highlightQuery)}</strong>;
  if(part.startsWith('`')&&part.endsWith('`')&&part.length>2)return <code key={idx}>{renderHighlightedPlain(part.slice(1,-1),highlightQuery)}</code>;
  return <Fragment key={idx}>{renderHighlightedPlain(part,highlightQuery)}</Fragment>;
 });
}
function FormattedSourceText({text,isMarkdown,highlightQuery}:{text:string;isMarkdown:boolean;highlightQuery?:string}){
 if(!isMarkdown&&!/^(#{1,6}\s|[-*]\s+\[[ xX]\]\s)/m.test(text))return <p>{renderHighlightedPlain(text,highlightQuery)}</p>;
 const lines=text.split(/\r?\n/);
 const nodes:ReactNode[]=[];
 let listItems:ReactNode[]=[];
 const flushList=(key:string)=>{
  if(listItems.length){nodes.push(<ul key={key}>{listItems}</ul>);listItems=[]}
 };
 lines.forEach((raw,i)=>{
  const line=raw.trim();
  if(!line){flushList(`ul-${i}`);return}
  const heading=line.match(/^(#{1,6})\s+(.+)$/);
  if(heading){
   flushList(`ul-${i}`);
   const level=heading[1].length;
   nodes.push(level<=2?<h4 key={`h-${i}`} style={{margin:'10px 0 4px',fontSize:14,fontWeight:600}}>{renderInlineMd(heading[2],highlightQuery)}</h4>:<h5 key={`h-${i}`} style={{margin:'8px 0 4px',fontSize:13,fontWeight:600}}>{renderInlineMd(heading[2],highlightQuery)}</h5>);
   return;
  }
  const checkbox=line.match(/^[-*+]\s+\[([ xX])\]\s+(.+)$/);
  if(checkbox){
   const done=checkbox[1].toLowerCase()==='x';
   listItems.push(<li key={`cb-${i}`} style={{listStyle:'none',marginLeft:-14,marginBottom:3}}>{done?'☑ ':'☐ '}{renderInlineMd(checkbox[2],highlightQuery)}</li>);
   return;
  }
  const bullet=line.match(/^[-*+]\s+(.+)$/);
  if(bullet){
   listItems.push(<li key={`li-${i}`} style={{marginBottom:3}}>{renderInlineMd(bullet[1],highlightQuery)}</li>);
   return;
  }
  flushList(`ul-${i}`);
  nodes.push(<p key={`p-${i}`} style={{margin:'4px 0'}}>{renderInlineMd(line,highlightQuery)}</p>);
 });
 flushList('ul-end');
 return <div className="source-unit-markdown">{nodes}</div>;
}
type ReviewSpeaker = (segmentKey: string, label: string) => void;
export function SourceDrawer({source,timelineEntryId,currentProjectId=null,currentProjectName=null,initialSeekMs=null,onClose,readAction='read_source_media',onReviewSpeaker,reviewOpen=false,voiceContext,onSpeakerClaimed,onSourceMutated}:{source:DetailSource;timelineEntryId?:string;currentProjectId?:string|null;currentProjectName?:string|null;initialSeekMs?:number|null;onClose:()=>void;readAction?:'read_source_media'|'read_graph_source_media';onReviewSpeaker?:ReviewSpeaker;reviewOpen?:boolean;voiceContext?:VoiceContext;onSpeakerClaimed?:()=>Promise<void>|void;onSourceMutated?:()=>Promise<void>|void}){
 const [media,setMedia]=useState<string|null>(null),[busy,setBusy]=useState(false),[loadProgress,setLoadProgress]=useState<number|null>(null),[failure,setFailure]=useState(''),[zoom,setZoom]=useState(false);
 const [voice,setVoice]=useState<{selection:VoiceContext; segmentKey:string}|null>(null);
 const [claimingUnitId,setClaimingUnitId]=useState<string|null>(null);
 const [editingUnitId,setEditingUnitId]=useState<string|null>(null);
 const [audioInlineOpen,setAudioInlineOpen]=useState(false);
 const [knownPeople,setKnownPeople]=useState<KnownPersonOption[]>([]);
 const [claimedMap,setClaimedMap]=useState<Record<string,string>>({});
 const [editedTextMap,setEditedTextMap]=useState<Record<string,string>>({});
 const [playbackRate,setPlaybackRate]=useState<AudioPlaybackRate>(1);
 const [playbackTimeMs,setPlaybackTimeMs]=useState<number|null>(null);
 const [highlightedUnitId,setHighlightedUnitId]=useState<string|null>(null);
 const [bookmarkAddNonce,setBookmarkAddNonce]=useState(0);
 const [transcriptQuery,setTranscriptQuery]=useState('');
 const [activeMatchIdx,setActiveMatchIdx]=useState(0);
 const close=useRef<HTMLButtonElement>(null),audio=useRef<HTMLAudioElement>(null),generation=useRef(0);
 const transcriptSearchRef=useRef<HTMLInputElement>(null);
 const prevFocusRef=useRef<HTMLElement|null>(null);
 const pendingSeekMsRef=useRef<number|null>(null);
 const unitRefs=useRef<Map<string,HTMLElement>>(new Map());
 const audioSource=isAudioSourceKind(source.source_kind),imageSource=['screen','imported_image'].includes(source.source_kind);
 const sourceStableId=stableSourceKey(source);
 const notifyMutated=onSourceMutated??onSpeakerClaimed;
 const handleClose=useCallback(()=>{
  onClose();
  const prev=prevFocusRef.current;
  requestAnimationFrame(()=>{if(prev&&prev.isConnected)prev.focus({preventScroll:true})});
 },[onClose]);
 useEffect(()=>{
  prevFocusRef.current=document.activeElement as HTMLElement|null;
  close.current?.focus();
  return()=>{generation.current++};
 },[]);
 useEffect(()=>{
  setMedia(null);setBusy(false);setLoadProgress(null);setFailure('');setZoom(false);
  setClaimingUnitId(null);setEditingUnitId(null);setClaimedMap({});setEditedTextMap({});
  setPlaybackTimeMs(null);setHighlightedUnitId(null);setTranscriptQuery('');setActiveMatchIdx(0);pendingSeekMsRef.current=null;
  generation.current++;
 },[sourceStableId]);
 useEffect(()=>{setClaimedMap({});setEditedTextMap({});},[source]);
 useEffect(()=>{
  if(audio.current)audio.current.playbackRate=playbackRate;
 },[playbackRate,media]);
 useEffect(()=>{
  if(!audioSource||!source.source_key)return;
  let active=true;
  void kbListGraph({kinds:['person'],archive_mode:'active'}).then(snap=>{
   if(!active)return;
   const seen=new Set<string>();
   const people:KnownPersonOption[]=[];
   for(const n of snap.nodes){
    const label=n.label?.trim();
    if(!label||n.archived||seen.has(label.toLowerCase()))continue;
    seen.add(label.toLowerCase());
    people.push({id:n.id,name:label});
    if(people.length>=24)break;
   }
   setKnownPeople(people);
  }).catch(()=>{});
  return()=>{active=false};
 },[audioSource,source.source_key]);
 useEffect(()=>()=>{if(media)URL.revokeObjectURL(media)},[media]);
 useEffect(()=>{const hide=()=>{if(document.hidden){audio.current?.pause();setMedia(null);generation.current++}};document.addEventListener('visibilitychange',hide);return()=>document.removeEventListener('visibilitychange',hide)},[]);
 useEffect(()=>{
  const key=(e:KeyboardEvent)=>{
   if(e.isComposing||e.keyCode===229)return;
   if(e.key==='Escape'&&!reviewOpen&&!voice&&!claimingUnitId&&!editingUnitId&&!audioInlineOpen){
    e.preventDefault();
    e.stopPropagation();
    if(zoom){setZoom(false);return}
    if(transcriptQuery){setTranscriptQuery('');setActiveMatchIdx(0);return}
    handleClose();
   }
  };
  document.addEventListener('keydown',key,true);
  return()=>document.removeEventListener('keydown',key,true);
 },[handleClose,zoom,reviewOpen,voice,claimingUnitId,editingUnitId,audioInlineOpen,transcriptQuery]);
 async function load(){
  if(!source.media_handle||busy)return;
  setBusy(true);setFailure('');setLoadProgress(audioSource?0:null);
  const current=++generation.current;
  try{
   if(audioSource){
    let offset=0,mimeType:string|null=null,totalDecoded=0;
    const chunks:Uint8Array<ArrayBuffer>[]=[];
    while(true){
     const chunk=await readSourceMediaChunk(source.media_handle,offset,AUDIO_CHUNK_BYTES);
     if(current!==generation.current)return;
     validateAudioChunkHeader(chunk,source.media_handle,source.source_revision,mimeType,offset);
     mimeType=chunk.mime_type;
     const bytes=decodeBase64Bytes(chunk.base64);
     totalDecoded+=bytes.byteLength;
     if(totalDecoded>MAX_AUDIO_MEDIA_BYTES)throw new Error('原音文件超过 64 MiB 分段上限。');
     if(bytes.byteLength>0)chunks.push(bytes);
     offset=chunk.next_offset;
     setLoadProgress(computeChunkProgressPercent(Math.max(offset,totalDecoded),chunk.total_bytes));
     if(chunk.done)break;
    }
    if(!mimeType)throw new Error('来源版本已变化，请重新打开。');
    setMedia(URL.createObjectURL(new Blob(chunks,{type:mimeType})));
   }else{
    const v=await request({kind:readAction,handle:source.media_handle});
    if(current!==generation.current)return;
    if(v.kind!=='source_media'||v.handle!==source.media_handle||v.source_revision!==source.source_revision||!ALLOWED_IMAGE_MIMES.has(v.mime_type))throw new Error('来源版本已变化，请重新打开。');
    const bytes=decodeBase64Bytes(v.base64);
    if(bytes.byteLength>4*1024*1024)throw new Error('此来源需分段读取。');
    setMedia(URL.createObjectURL(new Blob([bytes],{type:v.mime_type})));
   }
  }catch(e){
   if(current===generation.current){setMedia(null);setFailure(e instanceof Error?e.message:'来源暂不可用，请刷新。')}
  }finally{
   if(current===generation.current){setBusy(false);setLoadProgress(null)}
  }
 }
 const isMarkdown=/\.md\b/i.test(source.label);
 const trackPill=formatSourceTrackPill(source);
 const replacements=source.hotword_replacements??[];
 const hasHotwordInfo=Boolean(source.raw_asr_text||replacements.length>0);
 // Deduplicate identical excerpt units by normalized text + timestamp + speaker (GTUI-R17-03)
 const dedupedUnits=useMemo(()=>{
  const seen=new Set<string>();
  return source.units.filter(u=>{
   const normText=u.text.replace(/\s+/g,' ').trim();
   const key=`${normText}\0${u.start_ms??''}\0${u.end_ms??''}\0${u.speaker?.id??''}\0${u.speaker_label??''}\0${u.track_role??''}`;
   if(seen.has(key))return false;
   seen.add(key);
   return true;
  });
 },[source.units]);
 const activeUnitId=useMemo(
  ()=>(audioSource&&playbackTimeMs!==null?findActiveUnitForTimeMs(dedupedUnits,playbackTimeMs):null),
  [audioSource,playbackTimeMs,dedupedUnits],
 );
 const transcriptMatches=useMemo(
  ()=>findMatchingTranscriptUnits(
   dedupedUnits.map(u=>({id:u.id,start_ms:u.start_ms,end_ms:u.end_ms,text:editedTextMap[u.id]??u.text})),
   transcriptQuery,
  ),
  [dedupedUnits,editedTextMap,transcriptQuery],
 );
 const safeMatchIdx=transcriptMatches.length>0?Math.min(activeMatchIdx,transcriptMatches.length-1):0;
 const activeSearchMatch=transcriptMatches[safeMatchIdx]??null;
 const scrollUnitIntoView=useCallback((unitId:string|null)=>{
  if(!unitId)return;
  const el=unitRefs.current.get(unitId);
  if(!el)return;
  const reduced=typeof window!=='undefined'&&window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
  el.scrollIntoView({behavior:reduced?'auto':'smooth',block:'nearest'});
 },[]);
 useEffect(()=>{
  setActiveMatchIdx(0);
 },[transcriptQuery]);
 useEffect(()=>{
  if(activeSearchMatch?.unitId){
   scrollUnitIntoView(activeSearchMatch.unitId);
  }
 },[activeSearchMatch?.unitId,safeMatchIdx,scrollUnitIntoView]);
 const seekAudioToMs=useCallback((offsetMs:number)=>{
  const matchedId=findCorrelatedUnitForBookmark(dedupedUnits,offsetMs);
  if(matchedId){
   setHighlightedUnitId(matchedId);
   scrollUnitIntoView(matchedId);
  }
  const safeSec=clampAudioSeekSeconds(offsetMs/1000,audio.current?.duration);
  if(media&&audio.current){
   audio.current.playbackRate=playbackRate;
   audio.current.currentTime=safeSec;
   setPlaybackTimeMs(Math.round(safeSec*1000));
   void audio.current.play().catch(()=>setFailure('请使用播放器继续回听。'));
   return;
  }
  if(audioSource&&source.media_handle){
   pendingSeekMsRef.current=offsetMs;
   if(!busy)void load();
  }
 },[dedupedUnits,scrollUnitIntoView,media,playbackRate,audioSource,source.media_handle,busy]);
 const appliedInitialSeekRef=useRef<string|null>(null);
 useEffect(()=>{
  if(initialSeekMs===null||initialSeekMs===undefined||!audioSource)return;
  const key=`${sourceStableId}:${initialSeekMs}`;
  if(appliedInitialSeekRef.current===key)return;
  appliedInitialSeekRef.current=key;
  seekAudioToMs(initialSeekMs);
 },[initialSeekMs,audioSource,sourceStableId,seekAudioToMs]);
 const stepTranscriptMatch=useCallback((direction:'next'|'prev',seekIfAudio=false)=>{
  if(!transcriptMatches.length)return;
  const nextIdx=stepSearchMatchIndex(safeMatchIdx,transcriptMatches.length,direction);
  setActiveMatchIdx(nextIdx);
  const hit=transcriptMatches[nextIdx];
  if(hit){
   setHighlightedUnitId(hit.unitId);
   scrollUnitIntoView(hit.unitId);
   if(seekIfAudio&&audioSource&&hit.start_ms!==null){
    seekAudioToMs(hit.start_ms);
   }
  }
 },[transcriptMatches,safeMatchIdx,scrollUnitIntoView,audioSource,seekAudioToMs]);
 function nudgeAudio(deltaSeconds:number){
  const el=audio.current;
  if(!el)return;
  const next=clampAudioSeekSeconds(el.currentTime+deltaSeconds,el.duration);
  el.currentTime=next;
  setPlaybackTimeMs(Math.round(next*1000));
 }
 async function handleSpeakerClaimed(unitId:string,clusterId:string|undefined,res:AudioSpeakerClaimResult){
  setClaimingUnitId(null);
  setClaimedMap(prev=>{
   const next={...prev,[unitId]:res.speaker_label};
   if(clusterId)next[`cluster:${clusterId}`]=res.speaker_label;
   return next;
  });
  await notifyMutated?.();
 }
 async function handleUnitEdited(unitId:string,res:AudioTranscriptUnitUpdatedResult){
  setEditingUnitId(null);
  setEditedTextMap(prev=>({...prev,[unitId]:res.text}));
  await notifyMutated?.();
 }
 return createPortal(<div className="source-drawer-backdrop" onMouseDown={e=>{if(e.target===e.currentTarget)handleClose()}}><aside className="source-drawer" role="dialog" aria-modal="true" aria-label="来源详情"><header><div><div className="source-header-eyebrow-row"><span className="eyebrow">来源依据</span>{trackPill&&<span className="source-track-pill" data-track={trackPill.tone}>{trackPill.text}</span>}</div><h3>{source.label}</h3></div><button type="button" ref={close} onClick={handleClose} aria-label="关闭来源详情">×</button></header>
 <p className="source-time">{sourceTimeText(source.original_time)}</p>
 <dl className="availability-list">{audioSource&&<><dt>原音</dt><dd>{availabilityText(source.availability.raw)}</dd><dt>转录</dt><dd>{availabilityText(source.availability.transcript)}</dd></>}{imageSource&&<><dt>截图</dt><dd>{availabilityText(source.availability.image)}</dd><dt>保留文字</dt><dd>{availabilityText(source.availability.excerpt)}</dd></>}{!audioSource&&!imageSource&&<><dt>原件</dt><dd>{availabilityText(source.availability.raw)}</dd><dt>保留摘录</dt><dd>{availabilityText(source.availability.excerpt)}</dd></>}</dl>
 {source.media_handle&&<button type="button" className="evidence-action" disabled={busy} onClick={load}>{busy?(audioSource?formatAudioLoadLabel(loadProgress):'正在核验来源'):imageSource?'查看截图':'读取原音'}</button>}
 {!source.media_handle&&(audioSource||imageSource)&&<p className="muted">{(imageSource?source.availability.image:source.availability.raw)?.state==='available'?'此原件需分段读取，当前未提供回看入口。':'可继续核对已保存的文字依据。'}</p>}
 {failure&&<p className="detail-error" role="alert">{failure}</p>}
 {media&&audioSource&&(
  <div className="source-audio-player">
   <audio
    ref={audio}
    controls
    preload="metadata"
    src={media}
    aria-label="已核验原音"
    onLoadedMetadata={e=>{
     const el=e.currentTarget;
     el.playbackRate=playbackRate;
     if(pendingSeekMsRef.current!==null){
      const targetSec=clampAudioSeekSeconds(pendingSeekMsRef.current/1000,el.duration);
      pendingSeekMsRef.current=null;
      el.currentTime=targetSec;
      setPlaybackTimeMs(Math.round(targetSec*1000));
      void el.play().catch(()=>setFailure('请使用播放器继续回听。'));
     }
    }}
    onTimeUpdate={e=>{
     setPlaybackTimeMs(Math.round(e.currentTarget.currentTime*1000));
    }}
   />
   <div className="source-audio-bar" data-testid="source-audio-controls" role="group" aria-label="原音回听控制">
    <div className="source-audio-bar-group">
     <button type="button" className="source-audio-ctrl-btn" onClick={()=>nudgeAudio(-10)} aria-label="后退 10 秒" title="后退 10 秒">
      <RotateCcw size={12} strokeWidth={2} aria-hidden="true"/><span>-10s</span>
     </button>
     <button type="button" className="source-audio-ctrl-btn" onClick={()=>nudgeAudio(10)} aria-label="前进 10 秒" title="前进 10 秒">
      <RotateCw size={12} strokeWidth={2} aria-hidden="true"/><span>+10s</span>
     </button>
     <button
      type="button"
      className="source-audio-ctrl-btn is-speed"
      data-testid="source-audio-speed-btn"
      onClick={()=>setPlaybackRate(r=>nextPlaybackRate(r))}
      aria-label={`当前倍速 ${playbackRate}x，点击切换`}
      title="切换回听倍速"
     >
      {playbackRate}x
     </button>
     <span className="source-audio-clock" aria-live="off">
      {formatAudioTimeMmSs((playbackTimeMs??0)/1000)}
     </span>
    </div>
    <button
     type="button"
     className="source-audio-ctrl-btn is-mark"
     data-testid="source-audio-mark-here-btn"
     onClick={()=>setBookmarkAddNonce(n=>n+1)}
     title="在当前播放位置添加重点标记"
    >
     <Star size={12} strokeWidth={2} aria-hidden="true"/>
     <span>在当前位置标记</span>
    </button>
   </div>
  </div>
 )}
 {audioSource&&(
  <AudioRecordEnhancements
   timelineEntryId={timelineEntryId}
   sourceId={source.source_key||source.id}
   currentProjectId={currentProjectId}
   currentProjectName={currentProjectName}
   onSeekBookmark={seekAudioToMs}
   currentPlaybackMs={playbackTimeMs}
   externalAddNonce={bookmarkAddNonce}
   onInlinePanelOpenChange={setAudioInlineOpen}
   onMutated={()=>{void notifyMutated?.()}}
  />
 )}
 {media&&imageSource&&<button type="button" className="keyframe" onClick={()=>setZoom(true)} aria-label="放大截图"><img src={media} alt={`${source.label}，已核验的保留截图`}/></button>}
 {hasHotwordInfo&&<details className="source-hotword-box"><summary><span>热词纠偏记录{replacements.length?` · ${replacements.length} 处`:''}</span><small>{source.raw_asr_text?'含原始识别文本':'查看纠偏明细'}</small></summary><div className="source-hotword-body">{replacements.length>0&&<ul className="source-hotword-chips" aria-label="热词替换项">{replacements.map((r,idx)=><li key={`${r.unit_index}-${r.start_char}-${idx}`} className="source-hotword-chip" title={r.reason||undefined}><del>{r.from}</del><span aria-hidden="true">→</span><ins>{r.to}</ins></li>)}</ul>}{source.raw_asr_text&&<div className="source-raw-asr"><span className="source-raw-asr-label">原始识别文本</span><p>{source.raw_asr_text}</p></div>}</div></details>}
 {dedupedUnits.length>0&&(
  <div className="source-transcript-search" data-testid="source-transcript-search">
   <Search size={13} strokeWidth={1.9} className="source-transcript-search-icon" aria-hidden="true"/>
   <input
    ref={transcriptSearchRef}
    type="search"
    className="source-transcript-search-input"
    data-testid="source-transcript-search-input"
    aria-label="在转录与原文中搜索关键词"
    placeholder={audioSource?'搜索原话关键词… (Enter 跳听下一处)':'搜索原文关键词… (Enter 下一处)'}
    value={transcriptQuery}
    onChange={e=>setTranscriptQuery(e.target.value)}
    onKeyDown={e=>{
     if(e.nativeEvent.isComposing||e.keyCode===229)return;
     if(e.key==='Enter'){
      e.preventDefault();
      if(transcriptMatches.length===1&&audioSource&&transcriptMatches[0].start_ms!==null){
       seekAudioToMs(transcriptMatches[0].start_ms);
      }else{
       stepTranscriptMatch(e.shiftKey?'prev':'next',audioSource);
      }
     }else if(e.key==='Escape'&&transcriptQuery){
      e.preventDefault();
      e.stopPropagation();
      setTranscriptQuery('');
      setActiveMatchIdx(0);
     }
    }}
   />
   {transcriptQuery.trim()&&(
    <div className="source-transcript-search-nav">
     <span className={`source-transcript-match-count${transcriptMatches.length===0?' is-empty':''}`} data-testid="source-transcript-match-count">
      {transcriptMatches.length>0?`${safeMatchIdx+1}/${transcriptMatches.length}`:'0 处'}
     </span>
     {transcriptMatches.length>1&&(
      <>
       <button type="button" className="source-transcript-nav-btn" aria-label="上一处匹配" title="上一处 (Shift+Enter)" onClick={()=>stepTranscriptMatch('prev',false)}>
        <ChevronUp size={13} strokeWidth={2} aria-hidden="true"/>
       </button>
       <button type="button" className="source-transcript-nav-btn" aria-label="下一处匹配" title="下一处 (Enter)" onClick={()=>stepTranscriptMatch('next',false)}>
        <ChevronDown size={13} strokeWidth={2} aria-hidden="true"/>
       </button>
      </>
     )}
     {audioSource&&(media||source.media_handle)&&activeSearchMatch&&activeSearchMatch.start_ms!==null&&(
      <button
       type="button"
       className="source-transcript-jump-btn"
       data-testid="source-transcript-jump-audio-btn"
       title={`跳至 ${timestamp(activeSearchMatch.start_ms)} 回听当前匹配`}
       onClick={()=>seekAudioToMs(activeSearchMatch.start_ms!)}
      >
       <Play size={10.5} strokeWidth={2.2} aria-hidden="true"/>
       <span>跳听 {timestamp(activeSearchMatch.start_ms)}</span>
      </button>
     )}
     <button type="button" className="source-transcript-nav-btn" aria-label="清空原话搜索" title="清空 (Esc)" onClick={()=>{setTranscriptQuery('');setActiveMatchIdx(0);transcriptSearchRef.current?.focus()}}>
      <X size={12.5} strokeWidth={2} aria-hidden="true"/>
     </button>
    </div>
   )}
  </div>
 )}
 <div className="source-units">{dedupedUnits.map(u=>{
   const segmentKey=u.speaker_review_key;
   const overrideName=claimedMap[u.id]??(u.speaker_cluster_id?claimedMap[`cluster:${u.speaker_cluster_id}`]:undefined);
   const effectiveUnit=overrideName?{...u,speaker_label:overrideName,speaker_claimed:true}:u;
   const badge=audioSource?resolveUnitSpeakerBadge(effectiveUnit,source.track_role):null;
   const canClaim=Boolean(audioSource&&source.source_key&&u.unit_index!=null);
   const isClaiming=claimingUnitId===u.id;
   const isEditing=editingUnitId===u.id;
   const isPlayingUnit=activeUnitId===u.id;
   const isBookmarkHit=highlightedUnitId===u.id;
   const isSearchHit=Boolean(activeSearchMatch&&activeSearchMatch.unitId===u.id);
   const unitText=editedTextMap[u.id]??u.text;
   return <section
     className={`source-unit${isPlayingUnit?' is-playing':''}${isBookmarkHit?' is-bookmark-hit':''}${isSearchHit?' is-search-hit':''}`}
     key={u.id}
     ref={node=>{if(node)unitRefs.current.set(u.id,node);else unitRefs.current.delete(u.id)}}
   >
     <div className="unit-heading">
       <span>{u.label}{u.start_ms!==null?` · ${timestamp(u.start_ms)}–${timestamp(u.end_ms??u.start_ms)}`:''}</span>
       {badge&&<span className="unit-speaker-pill" data-tone={badge.tone}>{badge.text}</span>}
       {!audioSource&&u.speaker&&<strong>{u.speaker.name}</strong>}
       {canClaim&&<button type="button" className="unit-claim-btn" aria-expanded={isClaiming} onClick={()=>{audio.current?.pause();setEditingUnitId(null);setClaimingUnitId(isClaiming?null:u.id)}}>{badge?.claimed?'修改说话人':'认领说话人'}</button>}
       {canClaim&&<button type="button" className="unit-edit-btn" aria-expanded={isEditing} onClick={()=>{audio.current?.pause();setClaimingUnitId(null);setEditingUnitId(isEditing?null:u.id)}}>{isEditing?'取消编辑':'编辑文字'}</button>}
     </div>
     {isClaiming&&source.source_key&&u.unit_index!=null&&<SpeakerClaimInline
       sourceKey={source.source_key}
       unitIndex={u.unit_index}
       clusterId={u.speaker_cluster_id}
       initialName={badge?.claimed?badge.label:''}
       knownPeople={knownPeople}
       onCancel={()=>setClaimingUnitId(null)}
       onClaimed={res=>handleSpeakerClaimed(u.id,u.speaker_cluster_id,res)}
     />}
     {isEditing&&source.source_key&&u.unit_index!=null
       ?<TranscriptEditInline
         sourceKey={source.source_key}
         unitIndex={u.unit_index}
         initialText={unitText}
         onCancel={()=>setEditingUnitId(null)}
         onSaved={res=>handleUnitEdited(u.id,res)}
       />
       :<FormattedSourceText text={unitText} isMarkdown={isMarkdown} highlightQuery={transcriptQuery}/>}
     {audioSource&&u.start_ms!==null&&(media||source.media_handle)&&<button type="button" className="evidence-action" onClick={()=>seekAudioToMs(u.start_ms!)}>从此片段回听</button>}
     {!canClaim&&segmentKey&&onReviewSpeaker&&<button type="button" className="evidence-action" onClick={()=>{audio.current?.pause();onReviewSpeaker(segmentKey,u.label)}}>{u.speaker?'修改发言人':'确认发言人'}</button>}
     {segmentKey&&voiceContext&&u.identity_status==='user_confirmed'&&source.availability.raw?.state==='available'&&<button type="button" className="evidence-action" onClick={()=>{audio.current?.pause();setVoice({selection:voiceContext,segmentKey})}}>登记这段声音</button>}
   </section>})}{!dedupedUnits.length&&<p className="muted">当前没有可读取的保留文字。</p>}{source.truncated&&<p className="muted">当前显示选定片段的部分文字，请按片段核对完整来源。</p>}</div>
 {zoom&&media&&<div className="keyframe-zoom" role="dialog" aria-modal="true" aria-label="放大截图"><button type="button" onClick={()=>setZoom(false)} aria-label="关闭截图放大">关闭</button><img src={media} alt={`${source.label}，保留截图原图`}/></div>}
 {voice&&<VoiceEnrollment selection={voice.selection} segmentKey={voice.segmentKey} onClose={()=>setVoice(null)}/>}
 </aside></div>,document.body);
}

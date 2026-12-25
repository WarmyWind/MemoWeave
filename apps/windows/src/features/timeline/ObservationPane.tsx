import {useEffect,useMemo,useRef,useState} from 'react';
import {ChevronRight,Mic,Search,X} from 'lucide-react';
import {request,type ObservationList,type ObservationDetail} from '../../bridge';
import '../tasks/tasks.css';
import './timeline-kb.css';
import {EventDataControl} from '../events/EventDataControl';
import {WorkAnalysis} from '../import/WorkAnalysis';
import {ObservationSources} from './ObservationSources';
function isStaleSnapshotError(err:unknown):boolean{
 const code=(err as{code?:string})?.code??'';
 const msg=(err as Error)?.message??'';
 return code==='snapshot_expired'||code==='stale_snapshot'||msg.includes('快照已失效')||msg.includes('刷新这一天');
}
function formatExcerptPreview(detail:ObservationDetail):string{
 const joined=detail.units.map(u=>u.text.replace(/\s+/g,' ').trim()).filter(Boolean).join(' · ');
 const chars=Array.from(joined);
 return chars.length>110?`${chars.slice(0,110).join('')}…`:joined;
}
export function ObservationPane({connected,refreshRevision=0,initialEpisode=null,onReviewSaved,onOpenCaptureSettings}:{connected:boolean;refreshRevision?:number;initialEpisode?:string|null;onReviewSaved?:()=>void;onOpenCaptureSettings?:()=>void}){
 const detailRegion=useRef<HTMLElement|null>(null);
 const [controlEpisode,setControlEpisode]=useState(initialEpisode);
 const [page,setPage]=useState<ObservationList|null>(null),[detail,setDetail]=useState<ObservationDetail|null>(null),[after,setAfter]=useState<string|null>(null),[refresh,setRefresh]=useState(0),[busy,setBusy]=useState(false),[error,setError]=useState('');
 const [filterText,setFilterText]=useState('');
 const [previews,setPreviews]=useState<Record<string,string>>({});
 const fetchedPreviewsRef=useRef<Set<string>>(new Set());
 const generation=useRef(0),selected=useRef<string|null>(null);
 useEffect(()=>{selected.current=initialEpisode;setControlEpisode(initialEpisode)},[initialEpisode]);
 useEffect(()=>{const current=++generation.current;let timer:ReturnType<typeof setTimeout>;setPage(null);setDetail(null);setError('');setBusy(false);
  async function read(retried=false){try{const value=await request({kind:'list_work_observations',after});if(current!==generation.current)return;if(value.kind!=='work_observations')throw Error('采集记录尚未核对。');setPage(value);setError('');const id=selected.current;if(id){const v=await request({kind:'read_work_observation',episode:id}).catch(()=>null);if(current===generation.current&&selected.current===id&&v?.kind==='work_observation_detail'){setDetail(v);const text=formatExcerptPreview(v);if(text)setPreviews(prev=>prev[id]===text?prev:{...prev,[id]:text})}}}catch(e){if(current===generation.current){if(isStaleSnapshotError(e)&&!retried){setAfter(null);void read(true);return}setPage(null);setDetail(null);setError((e as Error).message)}}finally{if(current===generation.current)timer=setTimeout(()=>void read(false),2000)}}
  if(connected)void read();return()=>{generation.current++;clearTimeout(timer)};
 },[connected,refreshRevision,after,refresh,initialEpisode]);
 useEffect(()=>{
  if(!connected||!page?.items.length)return;
  let cancelled=false;
  const targets=page.items.slice(0,15).filter(item=>!fetchedPreviewsRef.current.has(item.id));
  if(!targets.length)return;
  targets.forEach(item=>fetchedPreviewsRef.current.add(item.id));
  void Promise.allSettled(targets.map(async item=>{
   const res=await request({kind:'read_work_observation',episode:item.id});
   if(cancelled||res.kind!=='work_observation_detail')return;
   const text=formatExcerptPreview(res);
   if(text)setPreviews(prev=>prev[item.id]===text?prev:{...prev,[item.id]:text});
  }));
  return()=>{cancelled=true};
 },[connected,page]);
 useEffect(()=>{if(detail)detailRegion.current?.scrollIntoView({block:'start'})},[detail?.episode]);
 async function open(id:string){if(busy)return;const current=generation.current;selected.current=id;setControlEpisode(id);setDetail(null);setBusy(true);setError('');try{const value=await request({kind:'read_work_observation',episode:id});if(current===generation.current&&selected.current===id&&value.kind==='work_observation_detail'){setDetail(value);const text=formatExcerptPreview(value);if(text)setPreviews(prev=>prev[id]===text?prev:{...prev,[id]:text})}}catch(e){if(current===generation.current)setError((e as Error).message)}finally{if(current===generation.current)setBusy(false)}}
 const filteredItems=useMemo(()=>{
  const items=page?.items??[];
  const q=filterText.trim().toLowerCase();
  if(!q)return items;
  return items.filter(item=>{
   const excerpt=(previews[item.id]||'').toLowerCase();
   return item.label.toLowerCase().includes(q)||excerpt.includes(q)||item.time_label.toLowerCase().includes(q);
  });
 },[page?.items,filterText,previews]);
 return <section className="task-queue observation-pane" aria-labelledby="observations-title"><div className="task-heading"><div><h2 id="observations-title">原话与窗口记录</h2><p className="task-subtitle">汇总来自本机音频、工作窗口与手机同步的原始文字片段，便于逐条核对发言人与来源依据。</p></div>{page&&page.items.length>0&&<div className="tl-inline-search obs-filter-box"><Search size={13} strokeWidth={1.85} style={{color:'var(--muted)',flexShrink:0}} aria-hidden="true"/><input type="search" aria-label="筛选原话或窗口片段" placeholder="筛选片段标题或原话…" value={filterText} onChange={e=>setFilterText(e.target.value)} onKeyDown={e=>{if(e.key==='Escape'&&filterText&&!e.nativeEvent.isComposing&&e.keyCode!==229){e.preventDefault();e.stopPropagation();setFilterText('')}}}/>{filterText&&<button type="button" aria-label="清空片段筛选" onClick={()=>setFilterText('')}><X size={12} strokeWidth={2} aria-hidden="true"/></button>}</div>}</div>
  {error&&<p className="task-error-banner" role="alert">{error}</p>}{!connected&&<p className="muted">开启工作记忆后可读取已采集的原始片段。</p>}
  {connected&&!page&&!error&&<div className="task-skeleton-list" data-testid="obs-loading-skeleton" role="status" aria-busy="true" aria-label="正在读取原始片段"><div className="task-skeleton-card is-short"/><div className="task-skeleton-card is-short"/><div className="task-skeleton-card is-short"/></div>}
  {page&&!page.items.length&&<div className="reading-empty" style={{margin:'32px auto'}}><div className="reading-empty-icon"><Mic size={20} strokeWidth={1.65} aria-hidden="true"/></div><h2>暂无语音转录或窗口观察片段</h2><p>开启本机音频、工作窗口或手机同步后，采集到的原始文字片段将按时间汇总于此。</p>{onOpenCaptureSettings&&<div className="reading-empty-actions"><button type="button" className="btn-primary" onClick={onOpenCaptureSettings}>前往采集设置</button></div>}</div>}
  {page&&page.items.length>0&&filteredItems.length===0&&<div className="task-empty-card"><Search size={18} strokeWidth={1.7} aria-hidden="true"/><strong>当前筛选下暂无匹配片段</strong><button type="button" className="btn-secondary" onClick={()=>setFilterText('')}>清空筛选</button></div>}
  <ul className="obs-card-list">{filteredItems.map(item=>{
   const active=detail?.episode===item.id;
   const excerpt=previews[item.id];
   return <li key={item.id}>
    <button type="button" className={`obs-card-btn${active?' is-active':''}`} disabled={busy} aria-pressed={active} onClick={()=>void open(item.id)}>
     <div className="obs-card-head">
      <strong className="obs-card-title">{item.label}</strong>
      <span className="obs-card-meta">
       {item.units>1&&<span className="obs-card-units">{item.units} 段</span>}
       <span>{item.time_label}</span>
       <ChevronRight size={14} strokeWidth={1.8} aria-hidden="true"/>
      </span>
     </div>
     <p className="obs-card-excerpt">{excerpt||'点击展开查看原始记录内容'}</p>
    </button>
   </li>;
  })}</ul>
  {page?.next&&<button type="button" className="btn-secondary" disabled={busy} onClick={()=>setAfter(page.next)}>读取下一批采集记录</button>}
  {detail&&<section ref={detailRegion} aria-label="采集片段原文"><h3>原文与来源</h3><ObservationSources key={detail.episode} episode={detail.episode} refreshRevision={refreshRevision} onReviewSaved={onReviewSaved}/>{detail.units.map((unit,i)=><div className="capture-status-card" key={i}><p className="capture-status-meta"><strong>{unit.label}</strong> · {unit.time_label}</p><blockquote style={{whiteSpace:'pre-wrap',overflowWrap:'anywhere',margin:'4px 0',paddingLeft:12,borderLeft:'2px solid var(--control-border)'}}>{unit.text}</blockquote><p className="capture-status-meta">{unit.original_available?'原始资料仍在保留期内。':'原始资料当前不可回放，已保存文字独立保留。'}</p></div>)}{detail.truncated&&<p className="muted">当前只显示部分文字，不能据此判断完整现场。</p>}{Array.from(new Map(detail.units.map(u=>[JSON.stringify(u.source),u])).values()).map(u=><div key={u.revision.revision_id}><p className="muted">分析完整来源：{u.label}</p><WorkAnalysis input={{id:u.revision.revision_id,source:u.source,revision:u.revision,units:1}} connected={connected} refreshRevision={refreshRevision}/></div>)}</section>}
  {controlEpisode&&detail?.episode===controlEpisode&&(
   <details className="obs-manage-disclosure">
    <summary>移除或限制此条采集记录</summary>
    <EventDataControl key={controlEpisode} selection={{kind:'observation',episode:controlEpisode}}
      available={connected&&detail?.episode===controlEpisode} onApplied={progress=>{
        if(progress.read_restricted){selected.current=null;setDetail(null);setRefresh(value=>value+1)}
      }}/>
   </details>
  )}
 </section>
}

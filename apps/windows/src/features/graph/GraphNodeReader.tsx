import {useCallback,useEffect,useRef,useState} from 'react';
import {request,type GraphNode,type GraphNodeDetail,type GraphFocus} from '../../bridge';
import {splitSourcePath} from '../../lib/formatPath';
import {subscribeStateChange} from '../../lib/useEventSync';
import {SourceDrawer} from '../evidence/SourceDrawer';
import {resolveActiveSourceAfterRefresh,selectionFromSource,stableSourceKey,type ActiveSourceSelection} from '../evidence/sourceSelectionHelpers';
import '../events/events.css';

const names:Record<string,string>={event:'事件',observation:'观察',person:'人物',project:'项目',fact:'记忆',task:'任务',document:'文档',audio:'录音',image:'图片',source:'资料'};
const sourceKindsLabel:Record<string,string>={microphone:'语音',system_audio:'音频',imported_audio:'音频',screen:'屏幕',imported_image:'图片',document:'文档',source:'资料'};
const fields:Record<string,string>={budget:'预算',amount:'金额',cost:'费用',currency:'币种',project_name:'项目名称',name:'名称',term:'术语',definition:'定义',description:'说明',statement:'原话',constraint:'限制',qualifier:'限定说明',value:'内容',status:'状态'};

function text(value:unknown){return typeof value==='string'?value:JSON.stringify(value)}

export function GraphNodeReader({node,eventId,after,focus,epochKey,onEvent,onObservation,origin,silentOnMissing=false}:{node:GraphNode;eventId:string|null;after:string|null;focus:GraphFocus|null;epochKey:string;onEvent:(id:string)=>void;onObservation:(id:string)=>void;origin?:string;silentOnMissing?:boolean}){
 const [detail,setDetail]=useState<GraphNodeDetail|null>(null),[error,setError]=useState(''),[loading,setLoading]=useState(true),[activeSource,setActiveSource]=useState<ActiveSourceSelection|null>(null);
 const generation=useRef(0),trigger=useRef<HTMLButtonElement|null>(null),refreshRef=useRef<(()=>Promise<void>)|null>(null),lastNodeScope=useRef<string|null>(null);
 const closeSource=useCallback(()=>{setActiveSource(null);trigger.current?.focus()},[]);
 useEffect(()=>{
  const ticket=++generation.current;let timer:ReturnType<typeof setTimeout>|undefined;
  const scopeKey=`${node.id}\0${eventId??''}\0${after??''}\0${focus?.node??''}\0${focus?.hops??''}`;
  if(lastNodeScope.current!==scopeKey){
   lastNodeScope.current=scopeKey;
   setDetail(null);setActiveSource(null);
  }
  setError('');setLoading(true);
  async function read(){
   try{
    const v=await request({kind:'read_graph_node',event:eventId,after,node:node.id,focus});
    if(ticket!==generation.current)return;
    if(v.kind!=='graph_node_detail'||v.detail.node.id!==node.id)throw Error('记忆依据已变化，请刷新后重试。');
    setDetail(v.detail);
    setActiveSource(current=>{
     if(!current)return null;
     const matched=resolveActiveSourceAfterRefresh(v.detail.sources,current.id,current.sourceKey,current.revision);
     return matched?selectionFromSource(matched):null;
    });
    setError('');
   }catch(e){if(ticket===generation.current){setDetail(null);setActiveSource(null);setError((e as Error).message)}}
   finally{
    if(ticket===generation.current){
     setLoading(false);
     timer=setTimeout(()=>{if(!document.hidden)void read();else timer=setTimeout(()=>void read(),10000)},10000);
    }
   }
  }
  refreshRef.current=async()=>{clearTimeout(timer);await read()};
  const unsub=subscribeStateChange(['data'],()=>{clearTimeout(timer);void read()});
  void read();
  return()=>{generation.current++;refreshRef.current=null;clearTimeout(timer);unsub()};
 },[node.id,node.revision?.revision_id,node.availability,eventId,after,focus,epochKey]);

 const source=detail&&activeSource?resolveActiveSourceAfterRefresh(detail.sources,activeSource.id,activeSource.sourceKey,activeSource.revision):null,fact=detail?.fact;
 const {folder,name}=splitSourcePath(node.label);

 return <>
  {!silentOnMissing&&<>
   <div className="graph-node-meta">
    <span className="graph-kind-pill">{names[node.kind]||'资料'}</span>
    {node.time_label&&<span className="graph-node-time">{node.time_label}</span>}
   </div>
   <h2 title={node.label}>{name}</h2>
   {folder&&<p className="graph-node-folder" title={folder}>{folder}</p>}
  </>}
  {error?(silentOnMissing?<p className="graph-node-note">暂无关联原话或文件依据</p>:<p className="graph-error" role="alert">{error}</p>):loading&&!detail?<p className="muted" role="status">正在核对依据……</p>:!detail?<p className="graph-node-note">暂无关联原话或文件依据</p>:<>
   {fact
    ?<div className="graph-fact-details" data-fact-state={fact.state}>
      <p className={`graph-claim-state claim-${fact.state}`}>{fact.state==='user_confirmed'?'已由用户核对':fact.state==='conflict'?'冲突候选，保留原有事实':'模型候选，尚未核对'}</p>
      <dl>{Object.entries(fact.fields).map(([key,value])=><div key={key}><dt>{fields[key]||key}{fact.confirmed_fields.includes(key)&&<small> · 已核对</small>}</dt><dd>{text(value)}</dd></div>)}</dl>
      <p className="muted">{fact.effective_time}</p>
      <p className="muted">记入时间：{new Date(fact.recorded_at).toLocaleString('zh-CN')}</p>
     </div>
    :<p className="graph-node-note">{node.availability==='keyframe_and_summary'?'已本地保留关键帧与画面摘要。':node.availability==='keyframe_available'?'已本地保留关键帧图像。':node.availability==='text_only'?'原件当前不可用，仍可核对独立保留的文字。':origin==='manual'?'手动创建节点':'来自当前获准的工作记录。'}</p>}
   {node.entity&&node.kind==='event'&&<button type="button" className="graph-detail-link-btn" onClick={()=>onEvent(node.entity!)}>回到时间线事件</button>}
   {node.entity&&node.kind==='observation'&&<button type="button" className="graph-detail-link-btn" onClick={()=>onObservation(node.entity!)}>查看原话与来源</button>}
   {!!detail.sources.length&&<div className="graph-source-links"><h3>来源依据 · {detail.sources.length}</h3><ul className="graph-source-list">{detail.sources.map(s=>{
    const sp=splitSourcePath(s.label);
    return <li key={s.id}><button type="button" className="graph-source-row" title={s.label} onClick={e=>{trigger.current=e.currentTarget;setActiveSource(selectionFromSource(s))}} data-graph-source={s.source_kind}>
     <span className="graph-rel-main-text">
      <span className="graph-rel-title">{sp.name}</span>
      <span className="graph-rel-sub">{[sourceKindsLabel[s.source_kind]||'资料',sp.folder].filter(Boolean).join(' · ')}</span>
     </span>
     <span className="graph-row-arrow" aria-hidden="true">›</span>
    </button></li>;
   })}</ul>{detail.sources_truncated&&<p className="muted">当前仅显示部分依据，请按来源继续核对。</p>}</div>}
  </>}
  {source&&<SourceDrawer key={stableSourceKey(source)} source={source} readAction="read_graph_source_media" onClose={closeSource} onSpeakerClaimed={async()=>{await refreshRef.current?.()}}/>}</>;
}

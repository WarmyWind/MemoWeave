import {useEffect,useRef,useState} from 'react';
import {request,type DataDeletionSelection,type DataImpactPreview,type DataChangeProgress} from '../../bridge';
import {DataImpactPanel} from '../settings/DataImpactPanel';
export function EventDataControl({selection,available,onApplied}:{selection:Exclude<DataDeletionSelection,{kind:'source'}>;available:boolean;onApplied:(progress:DataChangeProgress)=>void}){
 const [preview,setPreview]=useState<DataImpactPreview|null>(null),[progress,setProgress]=useState<DataChangeProgress|null>(null),[busy,setBusy]=useState(false),[error,setError]=useState('');
 const generation=useRef(0),pending=useRef<DataImpactPreview|null>(null),applied=useRef(false);
 useEffect(()=>{generation.current++;return()=>{generation.current++;const p=pending.current;if(p&&!applied.current)void request({kind:'discard_data_preview',token:p.token}).catch(()=>{})}},[]);
 async function command(action:'preview'|'apply'|'refresh'|'close'){
  if(busy)return;const g=generation.current;setBusy(true);setError('');try{
   if(action==='close'){if(pending.current&&!applied.current)await request({kind:'discard_data_preview',token:pending.current.token});if(g!==generation.current)return;pending.current=null;setPreview(null);setProgress(null);return}
   if(action!=='preview'&&!pending.current)return;
   if(action==='apply')applied.current=true;
   const v=await request(action==='preview'?{kind:'preview_data_deletion',selection}:action==='apply'?{kind:'apply_data_change',token:pending.current!.token}:{kind:'retry_data_cleanup',token:pending.current!.token});
   if(g!==generation.current)return;
   if(action==='preview'){if(v.kind!=='data_preview')throw Error('删除影响尚未核对。');pending.current=v.preview;applied.current=false;setPreview(v.preview);setProgress(null)}
   else{if(v.kind!=='data_progress'||v.progress.token!==pending.current?.token)throw Error('清理回执尚未核对。');setProgress(v.progress);onApplied(v.progress)}
  }catch(e){if(g===generation.current)setError((e as Error).message)}finally{if(g===generation.current)setBusy(false)}
 }
 return <div className="event-data-control">
  {available&&!preview&&!progress&&<button className="evidence-action" disabled={busy} onClick={()=>void command('preview')}>{selection.kind==='observation'?'预览忘掉这条采集记录的影响':'预览忘掉这件事的影响'}</button>}
  <DataImpactPanel preview={preview} progress={progress} busy={busy} error={error} onApply={()=>void command('apply')} onClose={()=>void command('close')} onRefresh={()=>void command('refresh')}/>
  {!preview&&!progress&&error&&<p className="detail-error" role="alert">{error}</p>}
 </div>
}

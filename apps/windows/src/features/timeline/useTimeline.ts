import {useCallback,useEffect,useRef,useState} from 'react';
import {request,type Item} from '../../bridge';
import {subscribeStateChange} from '../../lib/useEventSync';
function isStaleSnapshotError(cause:unknown):boolean{
 const code=(cause as {code?:string}|null)?.code??'';
 const msg=cause instanceof Error?cause.message:String(cause??'');
 return code==='stale_snapshot'||code==='snapshot_expired'||code==='timeline_snapshot_stale'||code==='scope_unavailable'||msg.includes('快照已失效')||msg.includes('请刷新这一天')||msg.includes('当前记录范围不可读取');
}
export function useTimeline(date:string,connected:boolean,initialCursor:string|null=null,authorityRevision=0,softRefreshRevision=0){
 const [items,setItems]=useState<Item[]>([]),[coverage,setCoverage]=useState(''),[next,setNext]=useState<string|null>(null),[snapshot,setSnapshot]=useState<string|null>(null),[notice,setNotice]=useState(0),[error,setError]=useState(''),[pending,setPending]=useState(false),[refreshKey,setRefreshKey]=useState(0);
 const generation=useRef(0),paging=useRef(false),lastDate=useRef(''),lastAuthority=useRef(authorityRevision),lastSoft=useRef(softRefreshRevision),manualRefresh=useRef(false),autoRefreshAttempts=useRef(0);const [withdrawn,setWithdrawn]=useState<string[]>([]),[unavailable,setUnavailable]=useState(false);
 const fail=useCallback((cause:unknown)=>{setUnavailable(true);setItems([]);setCoverage('');setNext(null);setSnapshot(null);setNotice(0);setError(cause instanceof Error?cause.message:'当前记录暂不可读取。')},[]);
 const triggerSilentRefresh=useCallback(()=>{
  if(autoRefreshAttempts.current>=3)return false;
  autoRefreshAttempts.current+=1;
  manualRefresh.current=true;
  setError('');
  setRefreshKey(v=>v+1);
  return true;
 },[]);
 useEffect(()=>{const current=++generation.current;const authorityChanged=lastAuthority.current!==authorityRevision;const softChanged=lastSoft.current!==softRefreshRevision;if(lastDate.current!==date||authorityChanged){setItems([]);lastDate.current=date;lastAuthority.current=authorityRevision;lastSoft.current=softRefreshRevision;autoRefreshAttempts.current=0;}else if(softChanged){lastSoft.current=softRefreshRevision;autoRefreshAttempts.current=0;}setNext(null);setSnapshot(null);setNotice(0);setError('');setPending(connected);if(!connected||!date){setItems([]);return}
  const cursor=manualRefresh.current||authorityChanged||softChanged?null:initialCursor;manualRefresh.current=false;
  request({kind:'timeline_page',date,cursor}).then(v=>{if(current===generation.current&&v.kind==='timeline'){autoRefreshAttempts.current=0;setUnavailable(false);setNotice(0);setItems(v.items);setCoverage(v.coverage);setNext(v.next_cursor);setSnapshot(v.snapshot_id??null)}}).catch(e=>{if(current===generation.current){if(isStaleSnapshotError(e)&&triggerSilentRefresh())return;fail(e)}}).finally(()=>{if(current===generation.current)setPending(false)});
  return()=>{if(generation.current===current)generation.current++}
 },[date,connected,refreshKey,initialCursor,authorityRevision,softRefreshRevision,fail,triggerSilentRefresh]);
 useEffect(()=>{if(!connected||!date)return;let timer:ReturnType<typeof setTimeout>|undefined;const unsub=subscribeStateChange(['data','notifications'],()=>{clearTimeout(timer);timer=setTimeout(()=>{manualRefresh.current=true;setRefreshKey(v=>v+1)},600)});return()=>{clearTimeout(timer);unsub()}},[date,connected]);
 useEffect(()=>{if(!connected||!snapshot)return;let active=true;const current=generation.current;const poll=async()=>{try{const v=await request({kind:'timeline_changes',date,snapshot_id:snapshot});if(active&&current===generation.current&&v.kind==='timeline_delta'){autoRefreshAttempts.current=0;if(v.unavailable_ids.length){const hidden=new Set(v.unavailable_ids);setWithdrawn(v.unavailable_ids);setItems(items=>items.filter(i=>!hidden.has(i.id)))}if(v.new_count>0&&!document.hidden&&!paging.current){setNotice(0);manualRefresh.current=true;setRefreshKey(k=>k+1)}else{setNotice(v.new_count)}}}catch(e){if(active&&current===generation.current){if(isStaleSnapshotError(e)&&triggerSilentRefresh())return;fail(e)}}};const timer=setInterval(poll,10000);return()=>{active=false;clearInterval(timer)}},[date,connected,snapshot,refreshKey,initialCursor,authorityRevision,fail,triggerSilentRefresh]);
 const more=useCallback(async()=>{if(!next||paging.current)return;paging.current=true;const current=generation.current;setPending(true);try{const v=await request({kind:'timeline_page',date,cursor:next});if(current===generation.current&&v.kind==='timeline'){setItems(old=>{const ids=new Set(old.map(i=>i.id));return [...old,...v.items.filter(i=>!ids.has(i.id))]});setNext(v.next_cursor);setCoverage(v.coverage)}}catch(e){if(current===generation.current){if(isStaleSnapshotError(e)&&triggerSilentRefresh())return;fail(e)}}finally{paging.current=false;if(current===generation.current)setPending(false)}},[date,next,fail,triggerSilentRefresh]);
 return{items,coverage,next,notice,pending,error,more,withdrawn,unavailable,refresh:()=>{autoRefreshAttempts.current=0;manualRefresh.current=true;setRefreshKey(v=>v+1)}};
}

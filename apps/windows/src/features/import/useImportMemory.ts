import {useEffect,useState} from 'react';
import {request,type ImportMemoryJob} from '../../bridge';
export const memoryStateLabel:Record<ImportMemoryJob['state'],string>={queued:'记忆整理排队中',waiting_model:'等待可用的Agent和模型',waiting_permission:'等待开启自动整理',running:'正在整理记忆',completed:'记忆整理完成',partial:'记忆整理部分完成',failed:'记忆整理失败，可重试',cancelled:'记忆整理已停止'};
export function useImportMemory(batch:string|null,connected:boolean){
 const [items,setItems]=useState<ImportMemoryJob[]>([]),[error,setError]=useState('');
 useEffect(()=>{setItems([]);setError('');if(!batch||!connected)return;let live=true,busy=false;async function update(){if(busy)return;busy=true;try{const v=await request({kind:'get_import_memory_progress',batch:batch!});if(live&&v.kind==='import_memory_progress'&&v.batch===batch)setItems(v.items)}catch{if(live)setItems([])}finally{busy=false}}void update();const timer=setInterval(()=>void update(),1000);return()=>{live=false;clearInterval(timer)}},[batch,connected]);
 async function retry(){if(!batch)return;setError('');try{const v=await request({kind:'retry_import_memory',batch});if(v.kind==='import_memory_progress'&&v.batch===batch)setItems(v.items)}catch(e){setError((e as Error).message)}}
 return {items,error,retry};
}

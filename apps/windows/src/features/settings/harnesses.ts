import {useEffect,useRef,useState} from 'react';
import {request,type ExternalAgent,type ExternalBackend,type View} from '../../bridge';
import {getExternalAgentsCache,setExternalAgentsCache} from '../../lib/settingsCache';

export const harnesses = [
 {id:'codex',name:'Codex'},
 {id:'agy',name:'Antigravity CLI'},
 {id:'pi',name:'Pi CLI'},
 {id:'hermes',name:'Hermes Agent'},
 {id:'claude',name:'Claude Code'},
 {id:'dsh',name:'DSH'},
 {id:'opencode',name:'OpenCode'},
] as const;
export type Harness = (typeof harnesses)[number];
export const SUPPORTED_EXTERNAL_BACKENDS: readonly ExternalBackend[] = ['codex','agy','pi','hermes'];
export function isSupportedExternalBackend(id:string): id is ExternalBackend {
 return id==='codex'||id==='agy'||id==='pi'||id==='hermes';
}
export const supportedHarnesses = harnesses.slice(0,4);
export const otherModelHarnesses = harnesses.slice(4);
export const REASONING_OPTIONS = [
 {value:'',label:'默认'},
 {value:'off',label:'关闭 (off)'},
 {value:'low',label:'低 (low)'},
 {value:'medium',label:'中 (medium)'},
 {value:'high',label:'高 (high)'},
 {value:'xhigh',label:'极高 (xhigh)'},
] as const;
export function normalizeReasoning(value?:string|null):string{
 if(!value)return '';
 const v=value.trim().toLowerCase();
 return v==='none'?'off':v;
}
export function reasoningLabel(value?:string|null):string{
 const norm=normalizeReasoning(value);
 if(!norm)return '默认';
 const hit=REASONING_OPTIONS.find(o=>o.value===norm);
 return hit?hit.label:norm;
}
export function harnessLabel(backend:string){
 if(backend==='agy')return 'Antigravity CLI';
 if(backend==='codex')return 'Codex';
 if(backend==='pi')return 'Pi CLI';
 if(backend==='hermes')return 'Hermes Agent';
 return '外部代理';
}

export function harnessStatus(agent:ExternalAgent|undefined){
 if(!agent)return '等待检测本机程序';
 if(!agent.installed)return '本机未检测到程序';
 const state=agent.configuration==='configured'?'配置已核对'
  :agent.configuration==='missing_authentication'?'待登录'
   :agent.code==='incompatible_version'?'版本协议待适配'
    :agent.code==='incompatible_schema'?'协议结构不兼容'
     :agent.code==='adapter_not_verified'?'待接入适配'
      :agent.code==='metadata_probe_failed'?'配置核对未通过'
       :'配置待核对';
 return '已安装'+(agent.version?' · '+agent.version:'')+' · '+state;
}

export function useHarnessScan(connected:boolean){
 const [view,setView]=useState<Extract<View,{kind:'external_agents'}>|null>(()=>getExternalAgentsCache());
 const [starting,setStarting]=useState(false);
 const [error,setError]=useState('');
 const alive=useRef(false);
 useEffect(()=>{
  alive.current=connected;
  if(!connected)return;
  let live=true,reading=false;
  async function read(){
   if(reading)return;
   reading=true;
   try{
    const result=await request({kind:'get_external_agents'});
    if(live&&result.kind==='external_agents'){
     setView(prev=>{
      const merged=(!result.snapshot&&prev?.snapshot)?{...result,snapshot:prev.snapshot}:result;
      setExternalAgentsCache(merged);
      return merged;
     });
    }
   }catch{
    // keep last cached snapshot on transient poll errors
   }finally{reading=false}
  }
  void read();
  const timer=setInterval(()=>void read(),1500);
  return()=>{alive.current=false;live=false;clearInterval(timer)};
 },[connected]);

 const busy=starting||!!view?.scanning;
 async function scan(){
  if(!view?.runtime_ready||busy)return;
  setStarting(true);setError('');
  try{
   const result=await request({kind:'scan_external_agents'});
   if(alive.current&&result.kind==='external_agents'){
    setExternalAgentsCache(result);
    setView(result);
   }
  }catch(e){if(alive.current)setError((e as Error).message)}
  finally{if(alive.current)setStarting(false)}
 }
 async function cancel(){
  try{await request({kind:'cancel_external_agent_scan'})}
  catch(e){if(alive.current)setError((e as Error).message)}
 }
 return {view,busy,scan,cancel,error};
}

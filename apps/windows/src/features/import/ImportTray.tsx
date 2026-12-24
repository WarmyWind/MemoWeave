import {useEffect,useRef,useState} from 'react';
import {request} from '../../bridge';
import {InlineAlert} from '../../components/ui/InlineAlert';
import './import.css';
import {BatchImports} from './BatchImports';

export function ImportTray({
 connected,
 onChanged,
 onStartFolderImport,
}:{
 connected:boolean;
 memoryReady?:boolean;
 onChanged:()=>Promise<void>;
 refreshRevision?:number;
 onStartFolderImport?:()=>void;
}){
 const [ready,setReady]=useState(false),[error,setError]=useState('');
 const [imageText,setImageText]=useState('not_configured'),[speech,setSpeech]=useState('not_configured');
 const live=useRef(true);

 useEffect(()=>{
  live.current=true;
  if(connected)request({kind:'get_import_status'}).then(v=>{
   if(live.current&&v.kind==='import_status'){
    setReady(v.parser_ready);
    setImageText(v.image_text_state);
    setSpeech(v.speech_state);
   }
  }).catch(e=>live.current&&setError(e.message));
  return()=>{live.current=false};
 },[connected]);

 useEffect(()=>{
  if(imageText!=='checking'&&speech!=='checking')return;
  const timer=setInterval(()=>{
   void request({kind:'get_import_status'}).then(v=>{
    if(v.kind==='import_status'){setImageText(v.image_text_state);setSpeech(v.speech_state)}
   }).catch(()=>{});
  },1000);
  return()=>clearInterval(timer);
 },[imageText,speech]);

 return <section className="import-tray" aria-labelledby="import-tray-title">
  <BatchImports
   connected={connected}
   ready={ready}
   onChanged={onChanged}
   onStartFolderImport={onStartFolderImport}
   headerTitle="导入本地资料"
   headerDescription="选择工作文件夹进入对话式分层整理（自动识别项目、知识、归并跨目录同名与过滤杂项），或选择单个/多个本地文件直接导入。"
   headerAlerts={
    <>
     {!ready&&<InlineAlert tone="warning" message="本地资料解析组件尚未配置，暂不能读取资料。"/>}
     {error&&<InlineAlert message={error} onDismiss={()=>setError('')}/>}
    </>
   }
  />
  <details className="settings-disclosure"><summary>查看本机识别能力状态（图片：{imageText==='ready'?'已就绪':imageText==='checking'?'准备中':'未就绪'} · 语音：{speech==='ready'?'已就绪':speech==='checking'?'准备中':'未就绪'}）</summary><div className="settings-disclosure-body">
   <p>{imageText==='ready'?'图片文字识别已就绪，所选图片将在本机识别。':imageText==='checking'?'正在准备本机图片文字识别组件。':imageText==='failed'?'图片文字识别组件未能验证，原件仍可接收。':'图片文字识别尚未配置，图片暂只接收原件。'}</p>
   <p>{speech==='ready'?'语音识别已就绪，所选音频将在本机转写。转写原话仍需核对，不代表已确认事实。':speech==='checking'?'正在准备本机语音识别组件。':speech==='failed'?'语音识别组件未能验证，音频仍可接收并保留识别缺口。':'语音识别尚未配置，音频暂只接收原件。'}</p>
  </div></details>
 </section>;
}

import {useState} from 'react';
import {request,type BuiltinSession} from '../../bridge';
import {ChatApprovalCard,describeApprovalPrompt} from './ChatComposerPrimitives';
export function BuiltinToolApproval({session,onUpdated,onError}:{session:BuiltinSession;onUpdated:(s:BuiltinSession)=>void;onError:(s:string)=>void}){
 const [busy,setBusy]=useState(false);const pending=session.approval;if(!pending)return null;
 const prompt=describeApprovalPrompt(pending.tool==='act_on_window_control'?'window_control':'new_file',pending.tool);
 async function decide(approve:boolean){if(!pending||busy)return;setBusy(true);try{const v=await request({kind:'decide_builtin_tool',session:session.id,ticket:pending.ticket,approve});if(v.kind==='builtin_session')onUpdated(v.session)}catch(e){onError((e as Error).message)}finally{setBusy(false)}}
 return <ChatApprovalCard ariaLabel={prompt.ariaLabel} heading={prompt.heading} subtitle={pending.name} hint={prompt.hint} details={pending.preview} busy={busy} approveLabel={prompt.approveLabel} rejectLabel={prompt.rejectLabel} actionsClassName="import-actions" buttonClasses={false} onApprove={()=>void decide(true)} onReject={()=>void decide(false)}/>;
}
export function BuiltinGeneratedFiles({session,onError,onExampleRegistered}:{session:BuiltinSession;onError:(s:string)=>void;onExampleRegistered:()=>void}){
 const [recording,setRecording]=useState(false),[recorded,setRecorded]=useState<string[]>([]);
 const files=session.artifacts||[];
 if(!files.length)return null;
 async function record(event:string){
  if(recording)return;
  setRecording(true);
  try{
   const result=await request({kind:'record_preparation_example',event});
   if(result.kind!=='preparation_example_recorded')throw Error('准备实例的回执无法核对。');
   setRecorded(previous=>[...previous,event]);
   onExampleRegistered();
  }catch(error){onError((error as Error).message)}
  finally{setRecording(false)}
 }
 return <div className="builtin-generated-files"><h3>已保存的文件</h3>{files.map(file=>{
  const publication=file.publication;
  const event=publication?.state==='saved_copy'&&!publication.temporary?publication.work_event:null;
  return <div key={file.id}><p>{file.name}</p><p className="muted">已独立回读 · {file.bytes} 字节 · SHA256 {file.sha256.slice(0,12)}…</p>
   {publication&&<p className="muted" role="status">{publication.state==='saved_copy'?publication.temporary?'已记录保存副本，阶段记录仅保留于本次会话。':'已记录保存副本。':'文件已验证，工作阶段尚未确认。'} 保存副本不代表已发送或验收。</p>}
   <div className="import-actions">
    <button onClick={()=>void request({kind:'open_builtin_artifact',session:session.id,artifact:file.id}).catch(e=>onError((e as Error).message))}>打开已核对文件</button>
    {event&&<button type="button" disabled={recording||session.busy||recorded.includes(event)} onClick={()=>void record(event)}>
     {recorded.includes(event)?'已登记实例':'记为方法实例'}
    </button>}
   </div>
  </div>;
 })}</div>;
}

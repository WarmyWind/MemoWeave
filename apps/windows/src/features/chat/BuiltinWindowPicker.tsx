import {useEffect,useRef,useState} from 'react';
import {request,type BuiltinSession} from '../../bridge';
import './BuiltinWindowPicker.css';
type Catalog={revision:number;model_revision:number;requires_external_consent:boolean;model:string;options:{id:string;label:string}[]};
export function BuiltinWindowPicker({session,onUpdated,onError,onClose}:{session:BuiltinSession;onUpdated:(s:BuiltinSession)=>void;onError:(e:string)=>void;onClose?:()=>void}){
 const [catalog,setCatalog]=useState<Catalog|null>(null),[selection,setSelection]=useState(''),[allow,setAllow]=useState(false),[control,setControl]=useState(false),[pending,setPending]=useState(false);
 const alive=useRef(true),generation=useRef(0);
 useEffect(()=>{alive.current=true;return()=>{alive.current=false;generation.current++}},[]);
 useEffect(()=>{generation.current++;setCatalog(null);setSelection('');setAllow(false);setControl(false)},[session.id,session.window?.revision]);
 const scope=session.window;
 if(!scope)return null;
 async function list(){
  if(pending)return;setPending(true);const token=++generation.current;
  try{const v=await request({kind:'list_builtin_windows',session:session.id});if(alive.current&&token===generation.current&&v.kind==='builtin_windows'&&v.session===session.id){setCatalog(v);setSelection('');setAllow(false);setControl(false)}}
  catch(e){if(alive.current&&token===generation.current)onError((e as Error).message)}finally{if(alive.current)setPending(false)}
 }
 async function choose(){
  if(!catalog||!selection||pending)return;setPending(true);const token=generation.current;
  try{const v=await request({kind:'select_builtin_window',session:session.id,selection,expected_revision:catalog.revision,expected_model_revision:catalog.model_revision,allow_external:allow,allow_control:control});if(alive.current&&token===generation.current&&v.kind==='builtin_session')onUpdated(v.session)}
  catch(e){if(alive.current&&token===generation.current)onError((e as Error).message)}finally{if(alive.current)setPending(false)}
 }
 async function withdraw(){
  if(!scope||pending)return;setPending(true);const token=++generation.current;setCatalog(null);
  try{const v=await request({kind:'withdraw_builtin_window',session:session.id,expected_revision:scope.revision});if(alive.current&&token===generation.current&&v.kind==='builtin_session')onUpdated(v.session)}
  catch(e){if(alive.current&&token===generation.current)onError((e as Error).message)}finally{if(alive.current)setPending(false)}
 }
 return <section className="builtin-window-scope" aria-label="本次会话窗口"><div className="builtin-window-actions"><span>{scope.selected_label?`已授权窗口：${scope.selected_label}`:'选择本次会话授权读取的工作窗口'}</span><button type="button" disabled={!scope.ready||pending||session.busy} onClick={()=>void list()}>{scope.selected_label?'更换会话窗口':'选择窗口'}</button>{scope.selected_label&&<button type="button" disabled={pending} onClick={()=>void withdraw()}>撤回授权</button>}{onClose&&!scope.selected_label&&<button type="button" onClick={onClose}>收起</button>}</div>
  {!scope.ready&&<p className="muted">本地窗口组件尚未就绪。</p>}
  {scope.selected_label&&<p className="muted">{scope.control_allowed?'已允许本次会话操作此窗口，仍按当前会话权限批准。':'本次会话仅获准读取窗口。'}</p>}
  {scope.control_blocked&&<p role="status">上次操作结果尚未核实。请检查实际窗口，再重新选择并授权；当前已停止后续操作。</p>}
  {catalog&&<div className="builtin-window-options">
   <label>允许读取的窗口<select aria-label="允许读取的窗口" value={selection} disabled={pending||session.busy} onChange={e=>setSelection(e.target.value)}><option value="">请选择一个窗口</option>{catalog.options.map(o=><option key={o.id} value={o.id}>{o.label}</option>)}</select></label>
   <p className="muted">只在本次会话中读取所选窗口的可见文字。请求读取或操作时会从织记切到该窗口；你切到其他应用后会停止。更换或撤回会清除旧回答和引用。</p>
   {scope.control_ready&&<label><input aria-label="允许操作本次窗口控件" type="checkbox" checked={control} disabled={pending||session.busy} onChange={e=>setControl(e.target.checked)}/>允许在此窗口调用按钮、填写和滚动，仍按会话权限批准</label>}
   {catalog.requires_external_consent&&<label><input aria-label="允许发送本次窗口文字给所选模型" type="checkbox" checked={allow} disabled={pending||session.busy} onChange={e=>setAllow(e.target.checked)}/>允许将本次窗口文字发送给 {catalog.model}</label>}
   <button type="button" disabled={pending||session.busy||!selection||catalog.requires_external_consent&&!allow} onClick={()=>void choose()}>{control?'授权本次会话操作窗口':'授权本次会话读取窗口'}</button><button type="button" disabled={pending} onClick={()=>setCatalog(null)}>收起窗口选择</button>
  </div>}
 </section>
}

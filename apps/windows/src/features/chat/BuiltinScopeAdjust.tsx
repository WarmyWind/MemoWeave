import {useEffect,useRef,useState} from 'react';
import {request,type BuiltinScopeChoice,type BuiltinSession,type BuiltinTurn,type DetailPerson} from '../../bridge';

export function BuiltinQuestionScope({session,turn,onUpdated,onError}:{session:BuiltinSession;turn:BuiltinTurn;onUpdated:(s:BuiltinSession)=>void;onError:(s:string)=>void}){
 const [open,setOpen]=useState(false);const scope=turn.query_scope;
 useEffect(()=>{if(session.busy||!scope?.can_adjust)setOpen(false)},[session.busy,scope?.can_adjust]);
 if(!scope)return null;
 return <><div className="builtin-question-scope"><span>{scope.label} · {turn.state==='checking_intent'?'正在核对本次要求':scope.read_only?'本次仅回答与读取':'按会话权限处理本次工作'}</span><button type="button" disabled={session.busy||!scope.can_adjust} onClick={()=>setOpen(true)}>调整本次关联范围</button></div>
  {scope.events.length>0&&<p className="builtin-quoted-events">引用：{scope.events.map(e=>e.label).join('；')}</p>}
  {open&&<BuiltinScopeDialog session={session} turn={turn} onClose={()=>setOpen(false)} onUpdated={onUpdated} onError={onError}/>}
 </>;
}
function BuiltinScopeDialog({session,turn,onClose,onUpdated,onError}:{session:BuiltinSession;turn:BuiltinTurn;onClose:()=>void;onUpdated:(s:BuiltinSession)=>void;onError:(s:string)=>void}){
 const [choice,setChoice]=useState<BuiltinScopeChoice>(turn.query_scope!.choice),[name,setName]=useState(''),[options,setOptions]=useState<DetailPerson[]>([]),[busy,setBusy]=useState(false),[error,setError]=useState('');
 const dialog=useRef<HTMLDivElement>(null),alive=useRef(true);
 useEffect(()=>{alive.current=true;const previous=document.activeElement as HTMLElement|null;dialog.current?.querySelector<HTMLInputElement>('input')?.focus();return()=>{alive.current=false;previous?.focus()}},[]);
 async function search(){if(!name.trim()||busy)return;setBusy(true);setError('');try{const v=await request({kind:'search_projects',name:name.trim()});if(v.kind!=='project_options')throw Error('项目查询回执无法核对。');if(alive.current){setOptions(v.options);if(!v.options.length)setError('没有找到这个项目，请核对名称。')}}catch(e){if(alive.current)setError((e as Error).message)}finally{if(alive.current)setBusy(false)}}
 async function apply(){if(busy||!turn.query_scope)return;setBusy(true);setError('');try{const v=await request({kind:'requery_builtin_message',session:session.id,turn:turn.id,expected_revision:turn.query_scope.revision,scope:choice});if(v.kind!=='builtin_session')throw Error('本次范围的回执无法核对。');if(alive.current){onUpdated(v.session);onClose()}}catch(e){if(alive.current){const m=(e as Error).message;setError(m);onError(m)}}finally{if(alive.current)setBusy(false)}}
 return <div className="chat-scope-backdrop" onClick={e=>{if(e.target===e.currentTarget&&!busy)onClose()}}><div className="chat-scope" ref={dialog} role="dialog" aria-modal="true" aria-labelledby="builtin-scope-title" onKeyDown={e=>{if(e.key==='Escape'&&!busy){e.stopPropagation();onClose()}if(e.key==='Tab'){const nodes=Array.from(dialog.current?.querySelectorAll<HTMLElement>('button:not(:disabled),input:not(:disabled)')||[]),first=nodes[0],last=nodes.at(-1);if(e.shiftKey&&document.activeElement===first){e.preventDefault();last?.focus()}else if(!e.shiftKey&&document.activeElement===last){e.preventDefault();first?.focus()}}}}>
  <header><h2 id="builtin-scope-title">调整本次关联范围</h2><button aria-label="关闭关联范围" disabled={busy} onClick={onClose}>×</button></header>
  <p>当前：{turn.query_scope?.label}</p><p className="muted">仅重新回答这一个问题，不复制消息、不改工作历史，也不重复保存文件或执行操作。</p>
  <label className="chat-scope-option"><input type="radio" name="builtin-query-scope" checked={choice.kind==='automatic'} onChange={()=>setChoice({kind:'automatic'})}/>自动关联获准背景</label>
  <label className="chat-scope-option"><input type="radio" name="builtin-query-scope" checked={choice.kind==='general'} onChange={()=>setChoice({kind:'general'})}/>仅问题与通用背景，不读取记忆、附件或窗口</label>
  <label htmlFor="builtin-project-name">指定项目</label><div className="chat-scope-search"><input id="builtin-project-name" placeholder="项目完整名称或别名" value={name} maxLength={256} onChange={e=>{setName(e.target.value);setOptions([])}} onKeyDown={e=>{if(e.key==='Enter'){e.preventDefault();void search()}}}/><button disabled={busy||!name.trim()} onClick={()=>void search()}>查找项目</button></div>
  <div className="chat-scope-options">{options.map(p=><label className="chat-scope-option" key={p.id}><input type="radio" name="builtin-query-scope" checked={choice.kind==='project'&&choice.project===p.id} onChange={()=>setChoice({kind:'project',project:p.id})}/>{p.name}</label>)}</div>
  {choice.kind==='project'&&<p className="muted">仅核对此项目已建立关联的获准记忆，以及你主动补充的会话资料。</p>}
  {error&&<p role="alert" className="chat-error">{error}</p>}
  <footer><button disabled={busy} onClick={onClose}>取消</button><button disabled={busy} onClick={()=>void apply()}>{busy?'正在重新查询':'按此范围重新查询'}</button></footer>
 </div></div>;
}

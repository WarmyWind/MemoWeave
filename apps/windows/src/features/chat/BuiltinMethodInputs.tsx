import {useState, type FormEvent} from 'react';
import {
 request, type BuiltinDocument, type BuiltinMethodCondition, type BuiltinMethodInput,
 type BuiltinMethodOption, type BuiltinMethodParameter, type BuiltinMethodValue,
 type BuiltinSession, type DetailPerson,
} from '../../bridge';

function text(fields:FormData,key:string){
 const value=fields.get(key);
 return typeof value==='string'?value.trim():'';
}

function timeMark(date:string){
 const local=new Date(`${date}T00:00:00`);
 return {utc:local.toISOString(),original_timezone:Intl.DateTimeFormat().resolvedOptions().timeZone,uncertainty_ms:0};
}

function value(fields:FormData,parameter:BuiltinMethodParameter):BuiltinMethodValue|undefined{
 const key=`parameter:${parameter.key}`;
 const raw=text(fields,key);
 switch(parameter.value_type){
  case 'period':{
   const start=text(fields,`${key}:start`),end=text(fields,`${key}:end`);
   if(!start&&!end)return;
   if(!start||!end||end<=start)throw Error(`${parameter.label}的结束日期必须晚于开始日期。`);
   return {kind:'period',value:{start:timeMark(start),end:timeMark(end)}};
  }
  case 'file_reference':case 'document_version':return raw?{kind:'document',value:raw}:undefined;
  case 'entity':return raw?{kind:'entity',value:raw}:undefined;
  case 'boolean':return raw?{kind:'boolean',value:raw==='true'}:undefined;
  default:return raw?{kind:'text',value:raw}:undefined;
 }
}

function Parameter({parameter,documents,project}:{parameter:BuiltinMethodParameter;documents:BuiltinDocument[];project:DetailPerson|null}){
 const name=`parameter:${parameter.key}`;
 const label=parameter.required?`${parameter.label}（必需）`:parameter.label;
 switch(parameter.value_type){
  case 'period':return <fieldset><legend>{label}</legend><div className="builtin-method-period">
   <label>开始日期<input name={`${name}:start`} type="date"/></label>
   <label>结束日期（不含）<input name={`${name}:end`} type="date"/></label>
  </div></fieldset>;
  case 'file_reference':case 'document_version':return <label>{label}
   <select name={name} defaultValue=""><option value="">选择已授权的会话资料</option>
    {documents.map(document=><option key={document.id} value={document.id}>{document.name}</option>)}
   </select>
  </label>;
  case 'boolean':return <label>{label}
   <select name={name} defaultValue=""><option value="">请选择</option><option value="true">是</option><option value="false">否</option></select>
  </label>;
  case 'entity':return parameter.key==='project'?null:<label>{label}
   <input name={name} list={`${name}-entities`} placeholder="选择本次项目或填入对象标识"/>
   <datalist id={`${name}-entities`}>{project&&<option value={project.id}>{project.name}</option>}</datalist>
  </label>;
  default:return <label>{label}<input name={name} maxLength={parameter.value_type==='text'?4096:256}
   inputMode={parameter.value_type==='integer'?'numeric':parameter.value_type==='decimal'?'decimal':'text'}/></label>;
 }
}

function Conditions({title,prefix,conditions}:{title:string;prefix:string;conditions:BuiltinMethodCondition[]}){
 if(!conditions.length)return null;
 return <fieldset><legend>{title}</legend>{conditions.map(condition=><label key={condition.key}>{condition.label}
  <select name={`${prefix}:${condition.key}`} defaultValue=""><option value="">尚未核对</option>
   <option value="true">是</option><option value="false">否</option>
  </select>
 </label>)}</fieldset>;
}

function checks(fields:FormData,prefix:string,conditions:BuiltinMethodCondition[]){
 return conditions.flatMap(condition=>{
  const answer=text(fields,`${prefix}:${condition.key}`);
  return answer?[{key:condition.key,confirmed:answer==='true'}]:[];
 });
}

function MethodForm({option,session,question,onUpdated}:{option:BuiltinMethodOption;session:BuiltinSession;question:string;onUpdated:(s:BuiltinSession)=>void}){
 const [name,setName]=useState(''),[projects,setProjects]=useState<DetailPerson[]>([]),[project,setProject]=useState<DetailPerson|null>(null);
 const [searching,setSearching]=useState(false),[busy,setBusy]=useState(false),[failure,setFailure]=useState('');
 async function search(){
  if(searching||!name.trim())return;
  setSearching(true);setFailure('');
  try{
   const view=await request({kind:'search_projects',name:name.trim()});
   if(view.kind!=='project_options')throw Error('项目查询回执无法核对。');
   setProjects(view.options);
   if(!view.options.length)setFailure('没有找到本次项目，请核对名称。');
  }catch(error){setFailure((error as Error).message)}
  finally{setSearching(false)}
 }
 async function submit(event:FormEvent<HTMLFormElement>){
  event.preventDefault();
  if(busy||searching||session.busy)return;
  const fields=new FormData(event.currentTarget);
  setBusy(true);setFailure('');
  try{
   const input:BuiltinMethodInput={
    option:option.id,project:project?.id||null,audience:text(fields,'audience')||null,
    parameters:option.parameters.flatMap(parameter=>{
     const current=value(fields,parameter);
     return current?[{key:parameter.key,value:current}]:[];
    }),
    prerequisites:checks(fields,'prerequisite',option.prerequisites),
    exceptions:checks(fields,'exception',option.exceptions),
    component_versions:Object.fromEntries(option.components.flatMap(component=>{
     const current=text(fields,`component:${component}`);
     return current?[[component,current]]:[];
    })),
   };
   const view=await request({kind:'send_builtin_method',session:session.id,text:question,input});
   if(view.kind!=='builtin_session')throw Error('方法复用回执无法核对。');
   onUpdated(view.session);
  }catch(error){setFailure((error as Error).message)}
  finally{setBusy(false)}
 }
 return <form className="builtin-method-form" onSubmit={event=>void submit(event)}>
  <p className="muted">{option.purpose}</p>
  <fieldset><legend>本次项目</legend>
   <div className="chat-scope-search"><input aria-label="项目名称" value={name} maxLength={256}
    onChange={event=>{setName(event.target.value);setProjects([]);setProject(null)}}
    onKeyDown={event=>{if(event.key==='Enter'&&!event.nativeEvent.isComposing){event.preventDefault();void search()}}}/>
    <button type="button" disabled={searching||!name.trim()} onClick={()=>void search()}>查找项目</button>
   </div>
   {projects.map(entry=><label className="chat-scope-option" key={entry.id}>
    <input type="radio" name="method-project" checked={project?.id===entry.id} onChange={()=>setProject(entry)}/>{entry.name}
   </label>)}
  </fieldset>
  {option.audience&&<label>本次受众 <small>适用范围为 {option.audience}</small><input name="audience" maxLength={256}/></label>}
  {option.parameters.map(parameter=><Parameter key={parameter.key} parameter={parameter} project={project} documents={session.documents||[]}/>)}
  <Conditions title="本次前提是否满足" prefix="prerequisite" conditions={option.prerequisites}/>
  <Conditions title="本次是否出现以下例外" prefix="exception" conditions={option.exceptions}/>
  {option.components.map(component=><label key={component}>{component} 当前版本<input name={`component:${component}`} maxLength={128}/></label>)}
  {failure&&<p role="alert" className="chat-error">{failure}</p>}
  <button type="submit" disabled={busy||searching||!question.trim()}>{busy?'正在核对':'按本次输入准备'}</button>
 </form>;
}

export function BuiltinMethodInputs({session,question,onUpdated}:{session:BuiltinSession;question:string;onUpdated:(s:BuiltinSession)=>void}){
 const [selected,setSelected]=useState('');
 const last=session.turns.at(-1);
 if(!session.method_options?.length||last?.state!=='completed')return null;
 const option=session.method_options.find(method=>method.id===selected);
 return <section className="builtin-method-inputs" aria-label="复用已确认方法">
  <label>要复用的方法<select value={option?.id||''} onChange={event=>setSelected(event.target.value)}>
   <option value="">选择已确认方法</option>
   {session.method_options.map(method=><option key={method.id} value={method.id}>{method.title}</option>)}
  </select></label>
  {option&&<MethodForm key={option.id} option={option} session={session} question={question.trim()||last.question} onUpdated={onUpdated}/>}
 </section>;
}

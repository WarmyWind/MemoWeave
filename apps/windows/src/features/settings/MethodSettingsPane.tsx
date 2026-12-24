import {useEffect,useState,type FormEvent,type ReactNode} from 'react';
import {RefreshCw} from 'lucide-react';
import {
 request,type BuiltinMethodParameter,type BuiltinMethodParameterType,type DetailPerson,type MethodDefinition,
 type MethodEntry,type View,
} from '../../bridge';
import {UiSelect} from '../../components/ui/Select';
import {exampleLabel,MethodExamplePicker} from './MethodExamplePicker';
import './settings.css';

const fieldTypes:Record<BuiltinMethodParameterType,string>={
 text:'文字',entity:'对象',period:'期间',document_version:'资料版本',
 file_reference:'文件',audience:'受众',integer:'整数',decimal:'小数',boolean:'是／否',
};
const states:Record<MethodEntry['state'],string>={
 candidate:'候选',awaiting_review:'待核对',confirmed:'已确认',needs_revalidation:'需重验',disabled:'已停用',
};
type Library=Extract<View,{kind:'builtin_method_library'}>;
type Editor={entry:MethodEntry|null;operation:string};
const emptyDefinition=():MethodDefinition=>({
 title:'',purpose:'',project:null,audience:null,parameters:[],
 steps:[{instruction:'',verification:''}],prerequisites:[],exceptions:[],versions:[],
});

function Rows<T>({title,items,max,blank,minimum=0,onChange,render}:{
 title:string;items:T[];max:number;blank:()=>T;minimum?:number;
 onChange:(items:T[])=>void;render:(value:T,update:(value:T)=>void)=>ReactNode;
}){
 return <fieldset><legend>{title}</legend>
  {items.map((value,index)=><div className="method-editor-row" key={index}>
   {render(value,next=>onChange(items.map((item,i)=>i===index?next:item)))}
   {items.length>minimum&&<button type="button" onClick={()=>onChange(items.filter((_,i)=>i!==index))}>移除</button>}
  </div>)}
  <button type="button" disabled={items.length>=max} onClick={()=>onChange([...items,blank()])}>添加{title}</button>
 </fieldset>;
}

function DefinitionEditor({editor,busy,onSave,onCancel}:{editor:Editor;busy:boolean;onSave:(definition:MethodDefinition)=>Promise<void>;onCancel:()=>void}){
 const [value,setValue]=useState(()=>editor.entry?.definition||emptyDefinition());
 const [search,setSearch]=useState(''),[projects,setProjects]=useState<DetailPerson[]>([]),[searching,setSearching]=useState(false),[error,setError]=useState('');
 function set<K extends keyof MethodDefinition>(key:K,next:MethodDefinition[K]){
  setValue(current=>({...current,[key]:next}));
 }
 async function searchProjects(){
  if(!search.trim()||searching)return;
  setSearching(true);setError('');
  try{
   const view=await request({kind:'search_projects',name:search.trim()});
   if(view.kind!=='project_options')throw Error('未能核对项目查询结果。');
   setProjects(view.options);
   if(!view.options.length)setError('没有找到匹配的项目。');
  }catch(failure){setError((failure as Error).message)}
  finally{setSearching(false)}
 }
 function submit(event:FormEvent<HTMLFormElement>){
  event.preventDefault();
  if(!busy&&!searching)void onSave(value);
 }
 return <form className="method-editor" onSubmit={submit}>
  <label>方法名称<input value={value.title} maxLength={256} required onChange={e=>set('title',e.target.value)}/></label>
  <label>适用工作<input value={value.purpose} maxLength={1024} required onChange={e=>set('purpose',e.target.value)}/></label>
  <fieldset><legend>适用项目</legend>
   <label className="method-check"><input type="radio" name="method-scope" checked={!value.project} onChange={()=>set('project',null)}/>通用方法</label>
   <div className="method-actions">
    <input aria-label="适用项目名称" value={search} maxLength={256} onChange={e=>setSearch(e.target.value)} onKeyDown={e=>{
     if(e.key==='Enter'&&!e.nativeEvent.isComposing){e.preventDefault();void searchProjects()}
    }}/>
    <button type="button" disabled={searching||!search.trim()} onClick={()=>void searchProjects()}>查找项目</button>
   </div>
   {value.project&&!projects.some(p=>p.id===value.project)&&<p>{editor.entry?.project_label||'已保留当前选定的项目。'}</p>}
   {projects.map(project=><label className="method-check" key={project.id}>
    <input type="radio" name="method-scope" checked={value.project===project.id} onChange={()=>set('project',project.id)}/>{project.name}
   </label>)}
  </fieldset>
  <label>适用受众<input value={value.audience||''} maxLength={256} onChange={e=>set('audience',e.target.value||null)}/></label>
  <Rows<BuiltinMethodParameter> title="变量" items={value.parameters} max={32} onChange={rows=>set('parameters',rows)}
   blank={()=>({key:'',label:'',value_type:'text',required:true})} render={(row,update)=><>
    <label>变量名<input value={row.key} required pattern="[a-z0-9_]+" maxLength={64} onChange={e=>update({...row,key:e.target.value})}/></label>
    <label>显示名称<input value={row.label} required maxLength={256} onChange={e=>update({...row,label:e.target.value})}/></label>
    <label>类型<UiSelect ariaLabel="变量类型" value={row.value_type} onValueChange={v=>update({...row,value_type:v as BuiltinMethodParameterType})} options={Object.entries(fieldTypes).map(([type,label])=>({value:type,label}))}/></label>
    <label className="method-check"><input type="checkbox" checked={row.required} onChange={e=>update({...row,required:e.target.checked})}/>复用时需要填写</label>
   </>}/>
  <p className="muted">步骤可用 <code>{'${project}'}</code> 这类写法引用已声明的必需变量。</p>
  <Rows title="步骤" items={value.steps} max={64} minimum={1} onChange={rows=>set('steps',rows)}
   blank={()=>({instruction:'',verification:''})} render={(row,update)=><>
    <label>做法<textarea value={row.instruction} required rows={2} maxLength={4096} onChange={e=>update({...row,instruction:e.target.value})}/></label>
    <label>怎样核对结果<textarea value={row.verification} required rows={2} maxLength={2048} onChange={e=>update({...row,verification:e.target.value})}/></label>
   </>}/>
  <Rows title="前提" items={value.prerequisites} max={32} onChange={rows=>set('prerequisites',rows)}
   blank={()=>''} render={(row,update)=><label>开始前要核对<input value={row} required maxLength={2048} onChange={e=>update(e.target.value)}/></label>}/>
  <Rows title="例外" items={value.exceptions} max={32} onChange={rows=>set('exceptions',rows)}
   blank={()=>({condition:'',response:''})} render={(row,update)=><>
    <label>什么情况下出现<input value={row.condition} required maxLength={2048} onChange={e=>update({...row,condition:e.target.value})}/></label>
    <label>怎样处理<textarea value={row.response} required rows={2} maxLength={2048} onChange={e=>update({...row,response:e.target.value})}/></label>
   </>}/>
  <Rows title="版本约束" items={value.versions} max={32} onChange={rows=>set('versions',rows)}
   blank={()=>({component:'',version:''})} render={(row,update)=><>
    <label>模板或组件<input value={row.component} required maxLength={128} onChange={e=>update({...row,component:e.target.value})}/></label>
    <label>适用的版本<input value={row.version} required maxLength={128} onChange={e=>update({...row,version:e.target.value})}/></label>
   </>}/>
  {error&&<p className="settings-error" role="alert">{error}</p>}
  <div className="method-actions">
   <button type="button" disabled={busy} onClick={onCancel}>取消</button>
   <button type="submit" disabled={busy||searching}>{busy?'正在保存':'保存待核对版本'}</button>
  </div>
 </form>;
}

function MethodReview({definition,project_label,provenance,state}:MethodEntry){
 const sourceText=(entries:NonNullable<MethodEntry['provenance']>['steps'][number]|undefined)=>
  !!entries?.length&&<small className="method-source muted">出处 · {entries.map(exampleLabel).join('；')}</small>;
 return <div className="method-definition">
  <p>{definition.purpose}</p>
  <p>{definition.project?(project_label||'指定项目'):'通用方法'}{definition.audience&&` · 受众 ${definition.audience}`}</p>
  {provenance&&<p className="muted">提炼模型 · {provenance.model}</p>}
  {!!definition.parameters.length&&<ul>{definition.parameters.map(field=><li key={field.key}>{field.label} · {fieldTypes[field.value_type]}{field.required?' · 必需':''} · <code>{field.key}</code></li>)}</ul>}
  <ol>{definition.steps.map((step,index)=><li key={index}>
   <p>{step.instruction}</p>{sourceText(provenance?.steps[index])}
   <p className="muted">{state==='candidate'&&'建议核对 · '}{step.verification}</p>
  </li>)}</ol>
  {!!definition.prerequisites.length&&<><h3>开始前核对</h3><ul>{definition.prerequisites.map((condition,index)=><li key={index}>{condition}</li>)}</ul></>}
  {!!definition.exceptions.length&&<><h3>例外</h3><dl>{definition.exceptions.map((exception,index)=><div key={index}>
   <dt>{exception.condition}</dt><dd>{sourceText(provenance?.exceptions[index])}{state==='candidate'&&'建议处理 · '}{exception.response}</dd>
  </div>)}</dl></>}
  {!!definition.versions.length&&<><h3>适用版本</h3><ul>{definition.versions.map(version=><li key={version.component}>{version.component} · {version.version}</li>)}</ul></>}
  {!!provenance?.unknowns.length&&state==='candidate'&&<ul className="muted">{provenance.unknowns.map(unknown=><li key={unknown}>{unknown}</li>)}</ul>}
 </div>;
}

export function MethodSettingsPane({connected,refreshRevision,onChanged}:{connected:boolean;refreshRevision:number;onChanged:()=>Promise<void>}){
 const [library,setLibrary]=useState<Library|null>(null),[editor,setEditor]=useState<Editor|null>(null);
 const [busy,setBusy]=useState(false),[error,setError]=useState(''),[selected,setSelected]=useState('');
 const [picking,setPicking]=useState(false);
 useEffect(()=>{
  if(!connected)return;
  let active=true;
  request({kind:'get_builtin_methods',after:null}).then(view=>{
   if(active&&view.kind==='builtin_method_library')setLibrary(view);
  }).catch(failure=>{if(active)setError(failure.message)});
  return()=>{active=false};
 },[connected,refreshRevision]);
 async function load(after:string|null){
  if(busy)return;
  setBusy(true);setError('');
  try{
   const view=await request({kind:'get_builtin_methods',after});
   if(view.kind!=='builtin_method_library')throw Error('方法列表的回执无法核对。');
   setLibrary(previous=>after&&previous?.policy_revision===view.policy_revision
    ?{...view,methods:[...previous.methods,...view.methods.filter(entry=>!previous.methods.some(m=>m.revision.entity_id===entry.revision.entity_id))]}
    :view);
  }catch(failure){setError((failure as Error).message)}
  finally{setBusy(false)}
 }
 async function mutate(action:Parameters<typeof request>[0]){
  if(busy)return;
  setBusy(true);setError('');
  try{
   const view=await request(action);
   if(view.kind!=='builtin_method_changed')throw Error('方法变更的回执无法核对。');
   const key=view.method.revision.entity_id;
   setEditor(null);setPicking(false);setSelected(key);
   setLibrary(previous=>previous&&({...previous,policy_revision:view.policy_revision,
    methods:[view.method,...previous.methods.filter(entry=>entry.revision.entity_id!==key)],
   }));
   await onChanged();
  }catch(failure){setError((failure as Error).message)}
  finally{setBusy(false)}
 }
 return <section className="memory-settings work-method-settings" aria-labelledby="methods-title">
  <div className="settings-card-head">
   <div>
    <h2 id="methods-title">工作方法</h2>
    <p>记录你自己的做法和核对规则；确认版本后可在对话中按此准备工作。</p>
   </div>
   <div className="setting-row-right">
    <button type="button" className="btn-primary" disabled={!connected||!library?.memory_enabled||busy||!!editor||picking} onClick={()=>setEditor({entry:null,operation:crypto.randomUUID()})}>登记方法</button>
    <button type="button" className="btn-secondary" disabled={!connected||!library?.memory_enabled||busy||!!editor||picking} onClick={()=>{setError('');setPicking(true)}}>从实例提炼</button>
    {connected&&<button type="button" className="btn-ghost btn-refresh-icon" aria-label="刷新工作方法列表" title="刷新工作方法列表" disabled={busy} onClick={()=>void load(null)}><RefreshCw size={15} strokeWidth={1.75} aria-hidden="true"/></button>}
   </div>
  </div>
  {connected&&library&&!library.memory_enabled&&<p className="muted">开启本机工作记忆后可登记和确认方法。</p>}
  {error&&<p role="alert" className="settings-error">{error}</p>}
  {connected&&picking&&library?.memory_enabled&&<MethodExamplePicker busy={busy} onExtract={mutate}
   onCancel={()=>{setError('');setPicking(false)}}/>}
  {editor&&library?.memory_enabled&&<DefinitionEditor key={editor.operation} editor={editor} busy={busy}
   onSave={definition=>mutate({kind:'save_builtin_method',operation:editor.operation,expected:editor.entry?.revision||null,
    expected_policy:library.policy_revision,definition})} onCancel={()=>setEditor(null)}/>}
  {connected&&library?.methods.map(entry=><details className="work-method-entry" key={entry.revision.entity_id}
   open={selected===entry.revision.entity_id} onToggle={event=>{
    if(event.currentTarget.open)setSelected(entry.revision.entity_id);
    else setSelected(current=>current===entry.revision.entity_id?'':current);
   }}>
   <summary>{entry.definition.title} · {states[entry.state]}</summary>
   <MethodReview {...entry}/>
   {entry.state!=='disabled'&&<div className="method-actions">
    <button disabled={!library.memory_enabled||busy||!!editor||picking} onClick={()=>setEditor({entry,operation:crypto.randomUUID()})}>编辑方法</button>
    {entry.state!=='confirmed'&&<button disabled={!library.memory_enabled||busy||!!editor||picking} onClick={()=>void mutate({
     kind:'review_builtin_method',expected:entry.revision,expected_policy:library.policy_revision,review:'confirm',
    })}>确认这个版本</button>}
    <button disabled={!library.memory_enabled||busy||!!editor||picking} onClick={()=>void mutate({
     kind:'review_builtin_method',expected:entry.revision,expected_policy:library.policy_revision,review:'disable',
    })}>停用方法</button>
   </div>}
  </details>)}
  {connected&&library?.next&&<button onClick={()=>void load(library.next)} disabled={busy}>加载更多</button>}
 </section>;
}

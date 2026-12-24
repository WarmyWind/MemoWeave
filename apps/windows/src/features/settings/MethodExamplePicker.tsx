import {useEffect,useState,type FormEvent} from 'react';
import {request,type MethodExtractionAction,type PreparationExample,type View} from '../../bridge';

type Examples=Extract<View,{kind:'preparation_example_library'}>;

function exampleTime(example:PreparationExample){
 const format=(utc:string)=>new Date(utc).toLocaleString('zh-CN',{hour12:false});
 switch(example.occurred.kind){
  case 'known':return format(example.occurred.at.utc);
  case 'interval':return `${format(example.occurred.range.start.utc)} 至 ${format(example.occurred.range.end.utc)}`;
  case 'unknown':return '时间未知';
 }
}

export function exampleLabel(example:PreparationExample){
 return [example.label,example.project_label,exampleTime(example)].filter(Boolean).join(' · ');
}

export function MethodExamplePicker({busy,onExtract,onCancel}:{
 busy:boolean;onExtract:(action:MethodExtractionAction)=>Promise<void>;onCancel:()=>void;
}){
 const [view,setView]=useState<Examples|null>(null);
 const [loading,setLoading]=useState(true),[error,setError]=useState('');
 const [selected,setSelected]=useState<string[]>([]);
 const [purpose,setPurpose]=useState('准备工作材料');
 const [operation,setOperation]=useState(()=>crypto.randomUUID());

 useEffect(()=>{
  let active=true;
  request({kind:'get_preparation_examples',after:null}).then(snapshot=>{
   if(snapshot.kind!=='preparation_example_library')throw Error('未能核对实例列表。');
   if(active)setView(snapshot);
  }).catch(failure=>{if(active)setError(failure.message)})
   .finally(()=>{if(active)setLoading(false)});
  return()=>{active=false};
 },[]);

 async function load(after:string|null){
  if(loading||busy)return;
  setLoading(true);setError('');
  try{
   const snapshot=await request({kind:'get_preparation_examples',after});
   if(snapshot.kind!=='preparation_example_library')throw Error('未能核对实例列表。');
   const sameContext=view?.policy_revision===snapshot.policy_revision
    &&view.model?.agent_revision===snapshot.model?.agent_revision
    &&view.model?.model_revision===snapshot.model?.model_revision;
   if(after&&sameContext&&view){
    setView({...snapshot,examples:[...view.examples,...snapshot.examples]});
   }else{
    setSelected([]);setOperation(crypto.randomUUID());setView(snapshot);
   }
  }catch(failure){setError((failure as Error).message)}
  finally{setLoading(false)}
 }

 const model=view?.model;
 const chosen=view?.examples.filter(example=>selected.includes(example.id))||[];
 const normals=chosen.filter(example=>example.kind==='executed_normal').length;
 const exceptions=chosen.length-normals;
 const ready=!!model&&normals>=2&&exceptions>=1&&!!purpose.trim();

 function submit(event:FormEvent){
  event.preventDefault();
  if(!view||!model||!ready||loading||busy)return;
  void onExtract({kind:'extract_builtin_method',input:{
   operation,examples:selected,purpose:purpose.trim(),expected_policy:view.policy_revision,
   expected_agent:model.agent_revision,expected_model:model.model_revision,
  }});
 }

 return <form className="method-editor method-examples" onSubmit={submit} aria-busy={loading||busy}>
  <h3>从实例提炼</h3>
  <p>选择至少两个常规实例和一个例外，最多选八个。提炼后可以逐条核对候选步骤的出处。</p>
  {model&&<p className="muted">{model.external
   ? `所选实例的操作记录将发至 ${model.provider} 的 ${model.name}，候选保存在本机。`
   : `当前 Pi 模型 ${model.name} 将提炼所选实例。`}</p>}
  {view&&!model&&<p className="muted">在代理设置中选用内置 Pi，配置模型并允许其使用工作记忆后即可提炼。</p>}
  <label>方法用途<input value={purpose} maxLength={256} required disabled={busy}
   onChange={event=>{setPurpose(event.target.value);setOperation(crypto.randomUUID())}}/></label>
  <fieldset disabled={busy||loading||!model}><legend>已登记实例</legend>
   {view?.examples.map(example=><label key={example.id} className="method-example-option">
    <input type="checkbox" checked={selected.includes(example.id)}
     disabled={selected.length>=8&&!selected.includes(example.id)}
     onChange={event=>{
      const checked=event.currentTarget.checked;
      setSelected(current=>checked?[...current,example.id]:current.filter(id=>id!==example.id));
      setOperation(crypto.randomUUID());
     }}/>
    <span>{example.kind==='executed_normal'?'常规':'例外'} · {exampleLabel(example)}</span>
   </label>)}
   {view&&!view.examples.length&&!loading&&<p className="muted">可在已保存回读的草稿副本或已核对的缺文件提示中登记实例。</p>}
  </fieldset>
  {error&&<p role="alert" className="settings-error">{error}</p>}
  <p role="status" className="muted">{busy?'正在由当前 Pi 模型提炼候选…':`已选 ${normals} 个常规实例和 ${exceptions} 个例外`}</p>
  <div className="method-actions">
   <button type="submit" disabled={!ready||busy||loading}>生成待核对候选</button>
   {view?.next&&<button type="button" disabled={loading||busy} onClick={()=>void load(view.next)}>更多实例</button>}
   <button type="button" disabled={loading||busy} onClick={()=>void load(null)}>刷新实例</button>
   <button type="button" disabled={busy} onClick={onCancel}>关闭</button>
  </div>
 </form>;
}

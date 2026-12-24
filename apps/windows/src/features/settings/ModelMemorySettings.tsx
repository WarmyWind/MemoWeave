import {useEffect,useState} from 'react';
import {request,type View} from '../../bridge';
import {UiSwitch} from '../../components/ui/Switch';

type Permissions = {
 related:Extract<View,{kind:'builtin_memory_consent'}>;
 imports:Extract<View,{kind:'import_memory_settings'}>;
};
type Props = {
 connected:boolean;
 memoryEnabled:boolean;
 refreshRevision:number;
 expectedModelRevision?:number;
 disabled?:boolean;
 onChanged:()=>void;
 onOpenMemory?:()=>void;
 onOpenModel?:()=>void;
};

async function readPermissions():Promise<Permissions|null>{
 const [model,related,imports]=await Promise.all([
  request({kind:'get_llm_settings'}),
  request({kind:'get_builtin_memory_consent'}),
  request({kind:'get_import_memory_settings'}),
 ]);
 if(model.kind!=='llm_settings'||related.kind!=='builtin_memory_consent'||imports.kind!=='import_memory_settings'
   ||model.settings.revision!==imports.model_revision)throw Error('请刷新已保存的模型和记忆授权。');
 return model.settings.choice?{related,imports}:null;
}

export function ModelMemorySettings({
 connected,memoryEnabled,refreshRevision,expectedModelRevision,disabled,onChanged,onOpenMemory,onOpenModel,
}:Props){
 const [value,setValue]=useState<Permissions|null>();
 const [saving,setSaving]=useState(false);
 const [error,setError]=useState('');

 useEffect(()=>{
  let live=true;
  setValue(undefined);
  setError('');
  if(connected&&memoryEnabled)void readPermissions()
   .then(next=>{if(live)setValue(next)})
   .catch(e=>{if(live)setError((e as Error).message)});
  return()=>{live=false};
 },[connected,memoryEnabled,refreshRevision,expectedModelRevision]);

 async function change(permission:'related'|'imports',enabled:boolean){
  if(!value||!memoryEnabled||disabled||saving)return;
  setSaving(true);
  setError('');
  try{
   const memory=await request({kind:'get_memory_settings'});
   if(memory.kind!=='memory_settings'||!memory.settings.enabled)throw Error('请先开启工作记忆。');
   const consent={enabled,expected_policy:memory.settings.policy_revision,expected_model_revision:value.imports.model_revision};
   const view=await request(permission==='related'
    ?{kind:'set_builtin_memory_consent',...consent}
    :{kind:'set_import_memory_settings',...consent});
   if(view.kind==='builtin_memory_consent')setValue(current=>current?{...current,related:view}:current);
   else if(view.kind==='import_memory_settings')setValue(current=>current?{...current,imports:view}:current);
   else throw Error('记忆授权回执无法核对。');
   onChanged();
  }catch(e){setError((e as Error).message)}
  finally{setSaving(false)}
 }

 const locked=disabled||saving||!connected||
  (expectedModelRevision!==undefined&&expectedModelRevision!==value?.imports.model_revision);
 return <section className="model-memory-settings" aria-labelledby="model-memory-title">
  <h3 id="model-memory-title">模型与记忆授权</h3>
  {!memoryEnabled?<div className="settings-group-card"><div className="setting-row-block"><div><strong>工作记忆未开启</strong><small>开启工作记忆后可分别授权模型访问权限。</small></div>{onOpenMemory&&<button type="button" className="btn-ghost" onClick={onOpenMemory}>前往开启</button>}</div></div>
   :value===null?<div className="settings-group-card"><div className="setting-row-block"><div><strong>尚未保存模型</strong><small>先保存上方模型连接配置，再选择各项授权。</small></div>{onOpenModel&&<button type="button" className="btn-ghost" onClick={onOpenModel}>配置模型</button>}</div></div>
   :value?<div className="settings-group-card">
    {value.related.requires_external&&<div className="setting-row-block">
     <div><strong>允许此模型使用相关长期记忆</strong><small>对话和手动分析按本轮范围发送已授权片段。</small></div>
     <UiSwitch
      checked={value.related.enabled}
      onCheckedChange={checked => void change('related', checked)}
      disabled={locked}
      ariaLabel="允许此模型使用相关长期记忆"
     />
    </div>}
    <div className="setting-row-block">
     <div><strong>自动整理导入资料</strong><small>{value.imports.requires_external?'在后台把已加入的资料文字发送给当前模型，整理带来源的记忆候选。':'在后台使用当前模型整理已加入的资料，保留可核对的来源。'}更换模型后需重新开启。</small></div>
     <UiSwitch
      checked={value.imports.enabled}
      onCheckedChange={checked => void change('imports', checked)}
      disabled={locked}
      ariaLabel="自动整理导入资料"
     />
    </div>
   </div>:!error&&<p className="muted" role="status">正在读取记忆授权…</p>}
  {error&&<p role="alert" className="settings-error">{error}</p>}
 </section>;
}

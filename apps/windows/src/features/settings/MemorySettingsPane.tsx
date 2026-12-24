import {useEffect,useState} from 'react';
import {request,type MemorySettings} from '../../bridge';
import {UiSwitch} from '../../components/ui/Switch';
import './settings.css';

export function MemorySettingsPane({connected,onChanged,refreshRevision=0}:{connected:boolean;onChanged:()=>Promise<void>;refreshRevision?:number}){
 const [value,setValue]=useState<MemorySettings|null>(null),[busy,setBusy]=useState(false),[error,setError]=useState('');
 async function reload(){
  const view=await request({kind:'get_memory_settings'});
  if(view.kind!=='memory_settings')throw new Error('未能读取记忆设置。');
  setValue(view.settings);
 }
 useEffect(()=>{let active=true;if(connected)request({kind:'get_memory_settings'}).then(v=>{if(active&&v.kind==='memory_settings')setValue(v.settings)}).catch(e=>active&&setError(e.message));return()=>{active=false}},[connected,refreshRevision]);
 async function change(){
  if(!value||busy)return;
  setBusy(true);setError('');
  try{
   const view=await request({kind:'set_memory_settings',enabled:!value.enabled,expected_policy:value.policy_revision});
   if(view.kind!=='memory_settings')throw new Error('请刷新并核对当前设置。');
   setValue(view.settings);
   await onChanged();
  }catch(e){setError((e as Error).message);await reload().catch(()=>setValue(null));await onChanged().catch(()=>{});}
  finally{setBusy(false)}
 }
 const statusText=!connected?'工作服务尚未连接':value?(value.enabled?'工作记忆已开启':'工作记忆已关闭'):'正在读取设置';
 return <section className="memory-settings" aria-labelledby="memory-settings-title">
  <div className="settings-card-head">
   <div>
    <h2 id="memory-settings-title">本机工作记忆</h2>
    <p>保存、整理与检索获准记录，普通文字默认保留 {value?.work_days??180} 天。</p>
   </div>
   <div className="setting-row-right">
    <span className="settings-pill" data-tone={value?.enabled?'positive':'warning'} role="status">{statusText}</span>
    <UiSwitch
     checked={!!value?.enabled}
     onCheckedChange={() => void change()}
     disabled={!connected||!value||busy}
     ariaLabel={value?.enabled?'关闭工作记忆':'开启工作记忆'}
     title={value?.enabled?'点击关闭工作记忆':'点击开启工作记忆'}
    />
   </div>
  </div>
  {value?.cleanup_pending&&<p role="status" className="muted">旧处理正在退出，当前结果不会继续写入。</p>}
  <details className="settings-disclosure"><summary>隐私与授权说明</summary><div className="settings-disclosure-body"><p>开启后，可在各来源单独获准的范围内保存、整理和读取工作记录。麦克风、窗口、手机及 Agent 需要分别设置。关闭工作记忆会停止相关处理并隐藏记录；已有资料仍按保留期限管理，可另行删除。</p></div></details>
  {error&&<p className="settings-error" role="alert">{error}<button disabled={busy} onClick={()=>{setError('');reload().catch(e=>setError(e.message))}}>刷新设置</button></p>}
 </section>;
}

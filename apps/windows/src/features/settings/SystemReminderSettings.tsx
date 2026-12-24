import {useEffect,useRef,useState} from 'react';
import {request,type SystemReminderStatus} from '../../bridge';
import {UiSwitch} from '../../components/ui/Switch';
export const notificationPermissions:Record<string,string>={not_requested:'尚未开启系统提醒',enabled:'Windows 允许通知，勿扰模式可能隐藏横幅',disabled_for_application:'Windows 已关闭织记通知，提醒仍保留在应用内',disabled_for_user:'Windows 已关闭系统通知，提醒仍保留在应用内',disabled_by_group_policy:'Windows 的组织策略禁止通知，提醒仍保留在应用内',disabled_by_manifest:'当前安装方式未能提供系统通知，提醒仍保留在应用内',unavailable:'系统通知暂不可用，请在应用内核对提醒'};
export function SystemReminderSettings({connected,refreshRevision=0}:{connected:boolean;refreshRevision?:number}){
 const [status,setStatus]=useState<SystemReminderStatus|null>(null),[busy,setBusy]=useState(false),[error,setError]=useState('');
 const generation=useRef(0);
 useEffect(()=>{const g=++generation.current;setStatus(null);setError('');setBusy(false);if(connected)void request({kind:'get_system_reminders',list:false}).then(v=>{if(g===generation.current&&v.kind==='system_reminders')setStatus(v.status)}).catch(e=>g===generation.current&&setError(e.message));return()=>{generation.current++}},[connected,refreshRevision]);
 async function change(probe=false){if(!status||busy)return;const g=generation.current;setBusy(true);setError('');try{
  const v=await request(probe?{kind:'probe_system_notifications'}:{kind:'set_system_reminders',enabled:!status.enabled,expected_revision:status.revision});
  if(g!==generation.current)return;if(v.kind!=='system_reminders')throw Error('提醒设置回执无法核对。');setStatus(v.status);
 }catch(e){if(g===generation.current){setError((e as Error).message);const latest=await request({kind:'get_system_reminders',list:false}).catch(()=>null);if(g===generation.current&&latest?.kind==='system_reminders')setStatus(latest.status)}}finally{if(g===generation.current)setBusy(false)}}
 return <section className="memory-settings" aria-labelledby="system-reminders-title">
  <div className="settings-card-head">
   <div>
    <h2 id="system-reminders-title">到期与系统提醒</h2>
    <p>{status?notificationPermissions[status.permission]??notificationPermissions.unavailable:connected?'正在读取提醒设置…':'工作服务尚未连接'}</p>
   </div>
   <div className="setting-row-right">
    <span className="settings-pill" data-tone={status?.enabled&&status.registration_ready?'positive':'warning'} role="status">{status?.enabled?(status.registration_ready?'通知已开启':'仅应用内提醒'):'未开启'}</span>
    {status?.enabled&&<button type="button" className="btn-ghost" disabled={busy} onClick={()=>void change(true)}>测试通知</button>}
    <UiSwitch
     checked={!!status?.enabled}
     onCheckedChange={() => void change()}
     disabled={!connected||!status||busy}
     ariaLabel={status?.enabled?'关闭到期与系统提醒':'开启到期与系统提醒'}
    />
   </div>
  </div>
  {status?.permission==='disabled_for_application'&&<p className="muted">可在 Windows 设置的“系统 → 通知”中允许织记。</p>}
  <details className="settings-disclosure"><summary>提醒机制说明</summary><div className="settings-disclosure-body"><p>仅指定日期的任务按其时区当天 09:00 提醒，不补写截止钟点。精确钟点有 5 分钟补发窗口；错过窗口不自动重放。系统通知只展示简短提示，具体内容请在织记内核对。</p></div></details>
  {error&&<p role="alert" className="settings-error">{error}</p>}
 </section>;
}

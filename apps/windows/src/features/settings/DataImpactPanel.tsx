import type {DataChangeProgress,DataImpactPreview,DataRetentionDevice} from '../../bridge';
const owners:Record<string,string>={ING:'来源资料',MEM:'工作记忆',IDN:'人物与称谓',UND:'工作理解',RET:'检索索引',TSK:'任务',RPT:'汇报',EXE:'执行记录',PRC:'方法'};

function RetentionPhones({devices, preview}: {devices?: DataRetentionDevice[]; preview: boolean}) {
 if (!devices?.length) return null;
 return <>
  {preview && <p>将核对已登记手机上的电脑事件和待办缓存。离线手机在重连后应用新期限。</p>}
  <ul aria-label={preview ? '本次涉及的手机缓存' : '手机保留期回执'}>
   {devices.map(device => <li key={device.device + ':' + device.trust_generation}>
    手机 {device.device.slice(0, 8)}{device.unpaired && ' · 已解绑'}
    {preview ? ' · 电脑事件、待办' :
      ' · 电脑事件' + (device.timeline_confirmed ? '已确认' : '待确认') +
      ' · 待办' + (device.tasks_confirmed ? '已确认' : '待确认')}
   </li>)}
  </ul>
 </>;
}

export function DataImpactPanel({preview,progress,busy,error,onApply,onClose,onRefresh}:{preview:DataImpactPreview|null;progress:DataChangeProgress|null;busy:boolean;error:string;onApply:()=>void;onClose:()=>void;onRefresh:()=>void}){
 if(!preview&&!progress)return null;
 return <section className="data-impact" aria-label="数据影响核对" aria-busy={busy}>
  <h3>{progress?'数据处理状态':preview?.label}</h3>
  {!progress&&preview&&<>
   {preview.kind==='backup'?<p>备份包含 {preview.source_count} 份已授权来源的可迁移记录，以及 {preview.original_count??0} 份原件。归档的来源文字或原件到期或被删除后，这份备份的本机密钥会失效。</p>:preview.kind==='retention'?<p>业务文字和记录将从保留 {preview.current_work_days} 天缩短为 {preview.next_work_days} 天。现在将到期 {preview.due_records} 条记录，涉及 {preview.source_count} 份来源；其他资料之后按新期限到期。单独授权的固定原件保留自己的期限。</p>:<p>此次范围涉及 {preview.source_count} 份来源。依赖这些来源的记忆、任务和汇报会按实际影响重新核对或清理。</p>}
   {!!preview.samples.length&&<ul>{preview.samples.map(s=><li key={`${s.source.device_id}:${s.source.stream_id}:${s.source.sequence}`}>{s.label}</li>)}</ul>}
   {preview.more_sources&&<p>以上列出前 {preview.samples.length} 份，完整范围为 {preview.source_count} 份来源。</p>}
   {preview.kind!=='backup'&&<p>已登记 {preview.independent_files} 份相关独立文件。织记不会自动追回或删除原始文件、已导出的独立文件。</p>}
   {!!preview.device_copies?.length&&<ul aria-label="本次涉及的手机">{preview.device_copies.map(copy=><li key={copy.device}>手机 {copy.device.slice(0,8)} · {copy.target_count} 项待核对{copy.unpaired?' · 已解绑':''}</li>)}</ul>}
   <RetentionPhones devices={preview.retention_devices} preview={true}/>
   {preview.kind!=='backup'&&!preview.remote_inventory_available&&<p>{preview.device_copies?.length||preview.retention_devices?.length?'其余设备的副本范围待核对。':'尚未取得其他设备的副本清单与处理回执，不能确认手机已处理。'}</p>}
   {!!preview.backup_copies?.length&&<p>{preview.backup_copies.length} 份本机备份包含所选资料，处理会使这些备份的恢复密钥失效。</p>}
   {!preview.backup_inventory_available&&<p>{preview.backup_copies?.length?'其余备份副本的处理待核对。':'备份副本的处理尚未确认。'}</p>}
   <div className="data-impact-actions"><button disabled={busy} onClick={onClose}>返回设置</button><button disabled={busy} onClick={onApply}>{busy?'正在应用':preview.kind==='backup'?'确认建立加密备份':preview.kind==='retention'?'确认缩短保留期限':'确认处理所选范围'}</button></div>
  </>}
  {progress&&<>
   <p role="status">{progress.read_restricted?'所选范围的读取限制已生效。':'读取限制尚未确认。'}{progress.kind==='retention'?'本次预览范围的':''}{progress.local_cleanup_complete?'本机清理已确认。':'本机清理仍待确认。'}</p>
   {progress.kind==='retention'&&<p>本次将业务文字和记录的保留期限缩短为 {progress.work_days} 天。</p>}
   {!!progress.pending.length&&<p>仍待核对：{progress.pending.map(s=>owners[s]??s).join('、')}。</p>}
   {!!progress.completed_local.length&&<p>已返回本机清理回执的组件包括 {progress.completed_local.map(owner=>owners[owner]??owner).join('、')}。</p>}
   <p>{progress.independent_files} 份已登记独立文件不在本机自动清理范围内；原始文件和已导出文件请自行管理。</p>
   {!!progress.device_copies?.length&&<ul aria-label="手机清理回执">{progress.device_copies.map(copy=><li key={copy.device}>手机 {copy.device.slice(0,8)} · 已确认 {copy.confirmed_targets}／{copy.target_count} 项{copy.unpaired?' · 已解绑':''}</li>)}</ul>}
   <RetentionPhones devices={progress.retention_devices} preview={false}/>
   {!progress.remote_inventory_available&&<p>{progress.device_copies?.length||progress.retention_devices?.length?'其余设备处理仍待核对。':'其他设备处理仍未确认。'}</p>}
   {progress.pending_devices>0&&<p>{progress.kind==='retention'?progress.pending_devices+' 台已登记手机仍待缓存回执。':progress.pending_devices+' 份已登记设备副本仍待确认。'}</p>}
   {!!progress.backup_copies?.length&&<ul aria-label="本机备份处理回执">{progress.backup_copies.map(copy=><li key={copy.backup_id}>备份 {copy.backup_id.slice(0,8)} · {copy.key_invalidated?'恢复密钥已失效':'恢复密钥失效待确认'}</li>)}</ul>}
   {!progress.backup_inventory_available&&<p>{progress.backup_copies?.length?'其余备份副本处理待核对。':'备份副本处理仍未确认。'}</p>}
   {progress.pending_backups>0&&<p>{progress.pending_backups} 份已登记备份仍待清理或失效。</p>}
   <div className="data-impact-actions"><button disabled={busy} onClick={onClose}>关闭状态</button>{(!progress.local_cleanup_complete||progress.pending_devices>0||progress.pending_backups>0)&&<button disabled={busy} onClick={onRefresh}>继续核对清理状态</button>}</div>
  </>}
  {error&&<p className="settings-error" role="alert">{error}</p>}
 </section>
}

import {useEffect,useRef,useState} from 'react';
import {request,type BackupRecoveryReview,type DataControlSettings,type DataDeletionSelection,type DataImpactPreview,type DataChangeProgress} from '../../bridge';
import {InlineAlert} from '../../components/ui/InlineAlert';
import {UiSelect} from '../../components/ui/Select';
import {UiSwitch} from '../../components/ui/Switch';
import {DataImpactPanel} from './DataImpactPanel';
import './settings.css';
function key(source:DataControlSettings['sources'][number]['source']){return `${source.device_id}:${source.stream_id}:${source.sequence}`}
export function DataSettingsPane({connected,refreshRevision=0,hideLegacyBackup=false,onChanged}:{connected:boolean;refreshRevision?:number;hideLegacyBackup?:boolean;onChanged:()=>Promise<void>}){
 const [settings,setSettings]=useState<DataControlSettings|null>(null),[selected,setSelected]=useState(''),[originalOnly,setOriginalOnly]=useState(false),[days,setDays]=useState(''),[audioDays,setAudioDays]=useState(''),[preview,setPreview]=useState<DataImpactPreview|null>(null),[previewAnchor,setPreviewAnchor]=useState<'retention'|'source'|'backup'|null>(null),[progress,setProgress]=useState<DataChangeProgress|null>(null),[busy,setBusy]=useState(false),[error,setError]=useState('');
 const generation=useRef(0),operation=useRef(0),readRevision=useRef(0),pendingPreview=useRef<DataImpactPreview|null>(null),applied=useRef(false);
 const [backupOriginals,setBackupOriginals]=useState(false),[backupNotice,setBackupNotice]=useState(''),[backupReview,setBackupReview]=useState<BackupRecoveryReview|null>(null);
 async function load(append=false){const g=generation.current,r=++readRevision.current;const v=await request({kind:'get_data_settings',after:append?settings?.next??null:null});if(g!==generation.current||r!==readRevision.current)return;if(v.kind!=='data_settings')throw Error('数据设置尚未核对。');setSettings(old=>append&&old?{...v.settings,sources:[...old.sources,...v.settings.sources]}:v.settings)}
 useEffect(()=>{generation.current++;setSettings(null);setPreview(null);setProgress(null);setSelected('');setError('');setBusy(false);setBackupNotice('');setBackupReview(null);applied.current=false;pendingPreview.current=null;if(connected)void load().catch(e=>setError((e as Error).message));return()=>{generation.current++;operation.current++;const p=pendingPreview.current;if(p&&!applied.current)void request({kind:'discard_data_preview',token:p.token}).catch(()=>{})}},[connected]);
 useEffect(()=>{if(connected)void load().catch(e=>setError((e as Error).message))},[refreshRevision]);
 async function run(work:()=>Promise<void>){if(!connected||busy)return;const g=generation.current,op=++operation.current;setBusy(true);setError('');setBackupNotice('');setBackupReview(null);try{await work()}catch(e){if(g===generation.current&&op===operation.current)setError((e as Error).message)}finally{if(g===generation.current&&op===operation.current)setBusy(false)}}
 async function reviewBackup(backupId:string){
  const g=generation.current;
  const result=await request({kind:'review_managed_backup',backup_id:backupId});
  if(g!==generation.current)return;
  if(result.kind!=='backup_recovery_review'||result.backup_id!==backupId||result.status!=='awaiting_current_control')throw Error('备份核对尚未完成。');
  setBackupReview(result);
 }
 async function createPreview(selection?:DataDeletionSelection,backup=false){const g=generation.current;const count=Number(days);if(!backup&&!selection&&(!Number.isInteger(count)||count<1||!settings||count>=settings.work_days))throw Error('请输入小于当前保留期限的正整数天数。');
  const previous=pendingPreview.current;if(previous&&!applied.current)await request({kind:'discard_data_preview',token:previous.token});if(g!==generation.current)return;
  const v=await request(backup?{kind:'preview_managed_backup',include_originals:backupOriginals}:selection?{kind:'preview_data_deletion',selection}:{kind:'preview_work_retention',work_days:count});if(g!==generation.current)return;if(v.kind!=='data_preview')throw Error('影响预览尚未核对。');pendingPreview.current=v.preview;applied.current=false;setPreview(v.preview);setPreviewAnchor(backup?'backup':selection?'source':'retention');setProgress(null);
 }
 async function apply(){const p=pendingPreview.current;if(!p)return;const g=generation.current;applied.current=true;const v=await request({kind:'apply_data_change',token:p.token});if(g!==generation.current)return;
  if(v.kind==='managed_backup'&&v.backup.operation===p.token){pendingPreview.current=null;setPreview(null);setBackupNotice(`本机加密备份已建立，包含 ${v.backup.source_count} 份来源。`);await load();return;}
  if(v.kind!=='data_progress'||v.progress.token!==p.token)throw Error('数据处理状态尚未核对。');setProgress(v.progress);await load();await onChanged()
 }
 async function refreshProgress(){if(!progress)return;const g=generation.current;const v=await request({kind:'retry_data_cleanup',token:progress.token});if(g!==generation.current)return;if(v.kind!=='data_progress'||v.progress.token!==progress.token)throw Error('清理状态尚未核对。');setProgress(v.progress);await onChanged()}
 async function showPrevious(change:DataChangeProgress){
  const current=generation.current, previous=pendingPreview.current;
  if(previous&&!applied.current)await request({kind:'discard_data_preview',token:previous.token});
  const view=await request({kind:'get_data_change',token:change.token});
  if(current!==generation.current)return;
  if(view.kind!=='data_progress'||view.progress.token!==change.token)throw Error('清理状态尚未核对。');
  pendingPreview.current=null;setPreview(null);setPreviewAnchor(change.kind==='retention'?'retention':'source');setProgress(view.progress);
 }
 async function close(){const p=pendingPreview.current;if(p&&!applied.current)await request({kind:'discard_data_preview',token:p.token});pendingPreview.current=null;setPreview(null);setPreviewAnchor(null);setProgress(null);setError('');await load()}
 const impactPanel=(anchor:'retention'|'source'|'backup')=>((preview||progress)&&previewAnchor===anchor)?<div className="data-impact-inline"><DataImpactPanel preview={preview} progress={progress} busy={busy} error={error} onApply={()=>void run(apply)} onClose={()=>void run(close)} onRefresh={()=>void run(refreshProgress)}/></div>:null;
 return <section className="data-settings" aria-labelledby="data-settings-title">
  <div className="settings-card-head">
   <div>
    <h2 id="data-settings-title">保留期限与删除</h2>
    <p>原件、文字与执行记录分别设置保留天数；调整或删除前可先核对影响范围。</p>
   </div>
   {settings&&<span className="settings-pill">文字 {settings.work_days} 天 · 原音 {settings.audio_days} 天</span>}
  </div>
  <div className="settings-group-card">
   <div className="setting-row-block">
    <div>
     <strong>音频原音保留期限</strong>
     <small>当前录音原音保留 {settings?.audio_days??30} 天（范围 1–365 天），调整后立即持久化生效。</small>
    </div>
    <div className="settings-inline-input">
     <input type="number" aria-label="音频原音保留天数" placeholder={String(settings?.audio_days??30)} min="1" max="365" value={audioDays} disabled={!connected||busy} onChange={e=>setAudioDays(e.target.value)}/>
     <button type="button" className="btn-secondary" disabled={!connected||!settings||busy||!audioDays.trim()} onClick={()=>void run(async()=>{const count=Number(audioDays);if(!Number.isInteger(count)||count<1||count>365)throw Error('请输入 1–365 之间的整数天数。');const v=await request({kind:'set_retention_days',audio_days:count});if(v.kind!=='data_settings')throw Error('音频保留期限回执无法核对。');setSettings(v.settings);setAudioDays('');setBackupNotice(`音频原音保留期限已更新为 ${v.settings.audio_days} 天。`);await onChanged()})}>保存原音期限</button>
    </div>
   </div>
   <div className="setting-row-block">
    <div>
     <strong>缩短保留天数</strong>
     <small>业务文字与记录当前保留 {settings?.work_days??180} 天，可输入更小正整数预览影响。</small>
    </div>
    <div className="settings-inline-input">
     <input type="number" aria-label="业务文字与记录保留天数" placeholder="天数" min="1" max={settings?Math.max(1,settings.work_days-1):3650} value={days} disabled={!connected||busy} onChange={e=>setDays(e.target.value)}/>
     <button type="button" className="btn-secondary" disabled={!connected||!settings||busy||settings.work_days<=1} onClick={()=>void run(()=>createPreview())}>预览缩短影响</button>
    </div>
   </div>
   {impactPanel('retention')}
   <div className="setting-row-block setting-row-source-cleanup">
    <div className="setting-row-desc">
     <strong>按来源清理</strong>
     <small>选择特定文件、窗口或录音流并预览删除影响。</small>
    </div>
    <div className="setting-row-right setting-row-source-controls">
     <UiSelect className="setting-source-select" ariaLabel="要处理的来源" value={selected} disabled={!connected||busy||!settings?.sources.length} onValueChange={setSelected} placeholder="请选择来源" options={[{value:'',label:'请选择来源'},...(settings?.sources.map(s=>({value:key(s.source),label:s.label}))??[])]}/>
     <button type="button" className="btn-secondary" disabled={!connected||busy||!selected} onClick={()=>void run(async()=>{const source=settings?.sources.find(s=>key(s.source)===selected);if(!source)throw Error('请重新选择来源。');await createPreview({kind:'source',source:source.source,original_only:originalOnly})})}>预览所选来源</button>
     {settings?.next&&<button type="button" className="btn-ghost" disabled={busy} onClick={()=>void run(()=>load(true))}>加载更多 ({settings.sources.length}/{settings.source_count})</button>}
    </div>
   </div>
   {impactPanel('source')}
   <div className="setting-row-block">
    <div>
     <strong>只删除原件，保留已保存的文字</strong>
     <small>清理原始录音或文件副本，继续保留已识别的可检索文字。</small>
    </div>
    <UiSwitch checked={originalOnly} disabled={!connected||busy} ariaLabel="只删除原件，保留已保存的文字" onCheckedChange={setOriginalOnly}/>
   </div>
   {!hideLegacyBackup&&settings?.backup_inventory_available&&<>
    <div className="setting-row-block">
     <div>
      <strong>本机加密备份</strong>
      <small>创建带恢复密钥验证的本机加密备份，用于迁移或离线留存。</small>
     </div>
     <button type="button" className="btn-secondary" disabled={!connected||busy||settings.source_count===0} onClick={()=>void run(()=>createPreview(undefined,true))}>预览加密备份</button>
    </div>
    {impactPanel('backup')}
    <div className="setting-row-block">
     <div>
      <strong>备份包含已授权的原件</strong>
      <small>勾选后同时将原始文件与音频纳入本机加密备份清单。</small>
     </div>
     <UiSwitch checked={backupOriginals} disabled={busy} ariaLabel="备份包含已授权的原件" onCheckedChange={setBackupOriginals}/>
    </div>
   </>}
  </div>
  {(preview||progress)&&!previewAnchor&&<DataImpactPanel preview={preview} progress={progress} busy={busy} error={error} onApply={()=>void run(apply)} onClose={()=>void run(close)} onRefresh={()=>void run(refreshProgress)}/>}
  {backupNotice&&<p role="status" className="muted" style={{marginTop:10}}>{backupNotice}</p>}
  {settings&&<details className="settings-disclosure"><summary>各类型保留规则与历史操作记录</summary><div className="settings-disclosure-body"><p>原音 {settings.audio_days} 天；业务文字和记录 {settings.work_days} 天；执行记录 {settings.execution_days} 天；诊断记录 {settings.diagnostic_days} 天。普通截图最多五分钟。</p></div></details>}
  {!!settings?.managed_backups?.length&&<details className="settings-disclosure"><summary>本机加密备份（{settings.managed_backups.length}）</summary><ul className="settings-disclosure-list">{settings.managed_backups.map(backup=><li key={backup.backup_id}>
   <span>
    备份 {backup.backup_id.slice(0,8)} · {new Date(backup.created_at).toLocaleString()} · {backup.source_count} 份来源、{backup.original_count} 份原件 · {backup.key_invalidated?'恢复密钥已失效':backup.invalidation_pending?'恢复密钥失效待确认':'本机密钥已保存'}
    {!backup.key_invalidated&&!backup.invalidation_pending&&backup.read_until&&<> · 最迟可读至 {new Date(backup.read_until).toLocaleString()}</>}
    {backupReview?.backup_id===backup.backup_id&&!backup.key_invalidated&&!backup.invalidation_pending&&<><br/><small className="muted">已认证 {backupReview.staged_objects} 条记录和 {backupReview.staged_originals} 份原件。恢复前需要核对当前的删除和授权账本。</small></>}
   </span>
   <button type="button" className="btn-secondary" disabled={!connected||busy||backup.key_invalidated||backup.invalidation_pending} onClick={()=>void run(()=>reviewBackup(backup.backup_id))}>核对备份</button>
  </li>)}</ul></details>}
  {!!settings?.recent_retentions?.length&&<details className="settings-disclosure"><summary>最近的保留期限调整（{settings.recent_retentions.length}）</summary><ul className="settings-disclosure-list">{settings.recent_retentions.map(change=><li key={change.token}><span>缩短为 {change.work_days} 天 · {change.local_cleanup_complete?'本机清理已确认':'本机清理待确认'}</span><button type="button" className="btn-ghost" disabled={busy} onClick={()=>void run(()=>showPrevious(change))}>查看详情</button></li>)}</ul></details>}
  {!!settings?.recent_deletions.length&&<details className="settings-disclosure"><summary>最近的删除记录（{settings.recent_deletions.length}）</summary><ul className="settings-disclosure-list">{settings.recent_deletions.map((change,index)=><li key={change.token}><span>{index===0?'最近一项':`更早的第 ${index+1} 项`} · {change.local_cleanup_complete?'本机清理已确认':'本机清理待确认'}</span><button type="button" className="btn-ghost" disabled={busy} onClick={()=>void run(()=>showPrevious(change))}>查看详情</button></li>)}</ul></details>}
  {!preview&&!progress&&error&&<div style={{marginTop:10}}><InlineAlert message={error} onDismiss={()=>setError('')}/></div>}
 </section>
}

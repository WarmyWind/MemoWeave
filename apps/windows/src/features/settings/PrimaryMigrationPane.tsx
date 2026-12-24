import {useEffect, useState} from 'react';
import {request, type PrimaryExchangeStep, type PrimaryMigrationCommand, type PrimaryMigrationView} from '../../bridge';
import {InlineAlert} from '../../components/ui/InlineAlert';
import {UiSelect} from '../../components/ui/Select';

const instructions: Record<PrimaryExchangeStep, {message: string; button?: string}> = {
 request_controls: {message: '在接收电脑核对加密备份并生成请求。', button: '生成现行控制请求'},
 waiting_for_request: {message: '将加密交接目录交给接收电脑，并通过另一条可信渠道传递交接码。'},
 write_controls: {message: '旧主将按当前授权和删除账本签发控制证明。', button: '签发现行控制证明'},
 waiting_for_controls: {message: '将交接目录带回旧主，签发现行控制证明。'},
 confirm_receiver: {message: '按旧主当前许可和保留期限恢复获准来源，并授权这些来源在本机工作记忆中读取。', button: '确认恢复范围并请求停写'},
 waiting_for_stop_request: {message: '将包含控制证明的交接目录交给接收电脑核对。'},
 stop_source: {message: '确认后，旧主永久停写。请核对接收设备，再将生成的停写回执带回接收电脑。', button: '确认旧主停写'},
 waiting_for_receipt: {message: '将停写请求带回旧主。收到停写回执后可准备接管。'},
 source_stopped: {message: '停写回执已保存。请把交接目录交给接收电脑。'},
 prepare_receiver: {message: '核对旧主停写回执，在加密副本中重建资料和本机检索索引。', button: '准备接管资料库'},
 publish_receiver: {message: '核对准备结果后，将这个资料库设为本机工作区。', button: '确认启用接管资料库'},
 receiver_published: {message: '本机已接管。返回工作区后，可在手机同步设置中重新配对。'},
};

export function PrimaryMigrationPane({available, onChanged}: {available: boolean; onChanged: () => Promise<void>}) {
 const [view, setView] = useState<PrimaryMigrationView|null>(null);
 const [busy, setBusy] = useState(false);
 const [failure, setFailure] = useState('');
 const [selection, setSelection] = useState('');
 const [inputCode, setInputCode] = useState('');
 const [outputCode, setOutputCode] = useState('');

 useEffect(() => {
  if (!available) return;
  let live = true;
  void request({kind:'primary_migration',command:{kind:'status'}}).then(result => {
   if (live && result.kind === 'primary_migration') setView(result.migration);
  }).catch(() => {});
  return () => {live = false};
 }, [available]);

 async function send(command: PrimaryMigrationCommand) {
  if (busy) return;
  setBusy(true);
  setFailure('');
  try {
   const result = await request({kind:'primary_migration',command});
   if (result.kind !== 'primary_migration') throw Error('接管回执无法核对。');
   setView(result.migration);
   if (result.migration.code) setOutputCode(result.migration.code);
   if (command.kind === 'open') {
    setInputCode('');
    setOutputCode('');
   }
   if (command.kind === 'leave') setOutputCode('');
   if (command.kind === 'enter' || command.kind === 'leave') await onChanged();
  } catch (error) {
   setFailure((error as Error).message);
  } finally {
   setBusy(false);
  }
 }

 if (!available || !view) return null;
 const progress = view.progress;
 const step = progress ? instructions[progress.step] : null;
 return <section className="data-settings" aria-labelledby="primary-migration-title">
  <div className="settings-card-head">
   <div>
    <h2 id="primary-migration-title">换机迁移</h2>
    <p>将加密资料库从旧电脑交接到新电脑；需先在旧电脑创建加密备份，迁移期间暂停工作服务。</p>
   </div>
   {!view.active && <button type="button" className="btn-secondary" disabled={busy} onClick={() => void send({kind:'enter'})}>开始换机迁移</button>}
  </div>
  {view.active && <>
   <p className="muted">接收电脑需先开启工作记忆；每一步完成后，在对应电脑打开同一份加密交接目录。</p>
   <div className="settings-group-card">
    {!progress && view.backups.length > 0 && <div className="setting-row-block">
     <div><strong>选择旧主加密备份</strong><small>基于现有备份生成加密交接目录。</small></div>
     <div className="setting-row-right">
      <UiSelect ariaLabel="旧主的加密备份" value={selection} disabled={busy} onValueChange={setSelection} placeholder="请选择备份" options={[
       {value: '', label: '请选择备份'},
       ...view.backups.map(backup => ({
        value: backup.backup_id,
        label: `${new Date(backup.created_at).toLocaleString('zh-CN')} · ${backup.source_count} 个来源 · ${backup.original_count} 件原件`,
       })),
      ]}/>
      <button type="button" className="btn-secondary" disabled={busy || !selection} onClick={() => void send({kind:'create',backup_id:selection})}>生成交接目录</button>
     </div>
    </div>}
    <div className="setting-row-block">
     <div><strong>打开交接目录</strong><small>输入另一台设备传递的口令码并选择交接目录。</small></div>
     <div className="settings-inline-input">
      <input type="password" aria-label="交接码" placeholder="输入交接码" value={inputCode} autoComplete="off" maxLength={96}
       disabled={busy} onChange={event => setInputCode(event.target.value)}/>
      <button type="button" className="btn-secondary" disabled={busy || !inputCode.trim()} onClick={() => void send({kind:'open',code:inputCode.trim()})}>选择交接目录</button>
     </div>
    </div>
    {outputCode && <div className="setting-row-block">
     <div><strong>发送给接收电脑的交接码</strong><small>请通过另一条可信渠道传递并保留至接管完成。</small></div>
     <div className="settings-inline-input">
      <input aria-label="发送给接收电脑的交接码" readOnly value={outputCode} onFocus={event => event.currentTarget.select()}/>
     </div>
    </div>}
   </div>
   {progress && <div className="capture-status-card" role="region" aria-label="当前交接">
    <div className="capture-status-head">
     <div className="capture-status-title">
      <strong>{view.folder_name}</strong>
      <span className="settings-pill">归档 {progress.objects} 项 · 原件 {progress.originals} 件</span>
     </div>
     <div className="capture-status-actions">
      {step?.button && <button type="button" className="btn-primary" disabled={busy} onClick={() => void send({kind:'advance',step:progress.step})}>{step.button}</button>}
      {progress.step === 'publish_receiver' &&
       <button type="button" className="btn-secondary" disabled={busy} onClick={() => void send({kind:'advance',step:'prepare_receiver'})}>重新准备</button>}
     </div>
    </div>
    <p className="capture-status-meta">旧主 <code>{progress.source}</code>{progress.destination && <> → 接收设备 <code>{progress.destination}</code></>}{progress.prepared_sources !== null && ` · 已准备 ${progress.prepared_sources} 个来源`}</p>
    <p className="capture-status-meta" role="status">{step?.message}</p>
   </div>}
   <div className="import-actions">
    {progress && <button type="button" className="btn-secondary" disabled={busy} onClick={() => void send({kind:'status'})}>刷新交接状态</button>}
    <button type="button" className="btn-ghost" disabled={busy} onClick={() => void send({kind:'leave'})}>离开接管流程</button>
   </div>
  </>}
  {busy && <p className="muted" role="status">正在核对接管步骤…</p>}
  {failure && <div style={{marginTop:10}}><InlineAlert message={failure} onDismiss={() => setFailure('')}/></div>}
 </section>;
}

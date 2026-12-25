import type {BuiltinSession} from '../../bridge';

const formatName=(format:string)=>format==='docx'?'Word':'Markdown';

export function BuiltinPreparation({session,onTask,onRetry,retrying}:{session:BuiltinSession;onTask:(id:string)=>void;onRetry:()=>void;retrying:boolean}){
 const plan=session.preparation;
 if(!plan)return null;
 const formats=plan.formats.map(f=>`${formatName(f)} ${plan.verified_formats.includes(f)?'已核验':plan.retry_format===f?'待补做':'待核验'}`).join(' · ');
 const messages:Record<typeof plan.state,string>={
  awaiting_acceptance:'所需副本已核验，任务已更新为待验收。',
  stage_pending:'文件结果已保留，任务阶段尚未确认。',
  partial:'本次准备尚未完全就绪，任务阶段暂未更新。',
  output_unknown:'文件保存状态待核对，请查看已保存的副本。',
  preparing:'正在准备，所有所需副本核验后会更新任务阶段。',
 };
 return <section aria-label="本次准备任务" className="builtin-preparation">
  <h3>本次准备</h3><p>{plan.title}</p>
  <p className="muted">{formats} · 已核验 {plan.verified_formats.length}/{plan.formats.length} 种格式</p>
  <p role="status">{messages[plan.state]}</p>
  {plan.retry_format&&<button type="button" className="evidence-action" disabled={session.busy||retrying} onClick={onRetry}>补做 {formatName(plan.retry_format)}</button>}
  <button type="button" className="evidence-action" onClick={()=>onTask(plan.task)}>查看这项待办</button>
 </section>;
}

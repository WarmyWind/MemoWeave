"""Archive TSK-004 stage and at-most-once local-notice state machine evidence."""
from pathlib import Path
import hashlib
import json
ROOT=Path(__file__).resolve().parents[2]
def filtered(name):return '\n'.join(line for line in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in line and 'linker stdout:' not in line)+'\n'
def payload(name,start):
    raw=(ROOT/'.local'/name).read_text(encoding='utf8',errors='replace');index=raw.find('\n'+start)
    return json.loads(raw[index+1:] if index>=0 else raw)
def main():
    logs={name:filtered(name) for name in ['task-verification-tests.log','outcomes-consumer-tests.log','workspace-task-verification-tests.log','task-verification-clippy.log']}
    for name,body in logs.items():assert 'error:' not in body and 'test result: FAILED' not in body,name
    assert '9 passed; 0 failed' in logs['task-verification-tests.log'] and 'TASK_COMPLETION_MATRIX cases=11 unsupported_completion=0' in logs['task-verification-tests.log']
    assert '7 passed; 0 failed' in logs['outcomes-consumer-tests.log'] and 'Doc-tests memoweave_tasks' in logs['workspace-task-verification-tests.log'] and 'Finished' in logs['task-verification-clippy.log']
    schema=payload('outcome-scope-schema.log','{');assert schema['title']=='WorkEventRecord'
    (ROOT/'specs/understanding/outcomes.schema.json').write_text(json.dumps(schema,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    transitions=payload('task-verification-transitions.log','[')
    assert any(row['from']=='pending' and row['to']=='awaiting_acceptance' and row['guard']=='completion_evidence' for row in transitions)
    (ROOT/'specs/tasks/transitions.json').write_text(json.dumps(transitions,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    dest=ROOT/'docs/交付记录/TSK-004';evidence=dest/'evidence';evidence.mkdir(parents=True,exist_ok=True)
    for name,body in logs.items():(evidence/name).write_text(body,encoding='utf8')
    files=list((ROOT/'crates/tasks/src').rglob('*.rs'))+list((ROOT/'crates/tasks/migrations').glob('*.sql'))+[ROOT/'crates/tasks/tests/cases/verification_reminders.rs',ROOT/'crates/understanding/src/outcomes.rs',ROOT/'crates/understanding/tests/outcomes.rs']
    (evidence/'source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in files},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text('''# TSK-004 阶段核验、到期提醒与重放保护

模块及最小真实文件→UND→TSK组合验证完成。实施、自审：Codex，外部独立人工审核未进行。规范：[阶段核验与提醒](../../../specs/tasks/verification-and-reminders.md)。原生系统通知展示、自由对话用户意图、后台调度和最终Root/UI仍待后续卡；MVP Goal保持active。

V1：9项新增集成/状态测试中有11组完成标准组合全部通过，unsupported completion 0。文件hash不等于正文核验、初稿/整项覆盖独立、用户交付不冒称工具交付、用户验收不冒称工具验收、未指定标准不自动完成。相同操作/事件十次重投不重复修订；任务绑定/最后撤权拒绝，人工暂停不被初稿覆盖。实际EXE保存/独立回读DOCX的不可反序列化证明，经元数据受控登记→ING→片段→UND→TSK仅进入AwaitingAcceptance，outcome_known保持false。资料均为虚构测试，不是新模型调用或实际发送。

UND提供方增量保留verification_scope并绑定版本2指纹，7项提供方回归通过；旧版本1记录仍可读历史SavedCopy，但scope为空，不能静默授予正文核验。用户可明确设置完成标准、标记完成及稍后处理，均复用可信用户确认端口，模型不能赋予自己用户身份。更改真实完成标准会重新要求验收。

V2：虚拟时钟下改期取消旧Scheduled，仅新期限通知；十次服务重建/重投仅一次领取，两个并发服务实例也仅一次。持久幂等回执的replayed标志参与领取判定，避免两个调用都拿到展示令牌。日期未知具体时刻时用09:00提醒偏好并带date_only，不编造18:00截止。精确时刻/失败展示回执/Snooze/重新授权/过窗与原期限恢复通过；旧Claimed在没有展示ACK时保留不确定，不自动重送。测试的Shown回执是受控适配器替身，不是实际Windows toast或Android通知成功声明。

V3：原发生时间比收到时间早31天、期限已过的资料，十次恢复均0提醒；保留Pending和outcome_known=false，不写“确认未完成”。R1阶段和提醒SQL零行、memory_seq不增加，结束后不可读。源/身份变更及最终通知序列化前再次核对，旧epochs令牌不复活。

工作区all-features、严格Clippy和三语言契约回归通过；真实模型ignored没有算通过。物理来源删除、通知系统接线、跨模块清理与完整应用性能仍待后续。上游OpenSSL PDB长警告行从归档摘要过滤，完整日志保留.local。
''',encoding='utf8')
    print(json.dumps({'card':'TSK-004','focused_tests':9,'completion_cases':11,'mvp_complete':False}))
if __name__=='__main__':main()

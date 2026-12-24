"""Record TSK-003 date truth and real stored state-command checks."""
import json
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]


def filtered(name):
    return '\n'.join(line for line in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in line and 'linker stdout:' not in line)+'\n'


def main():
    focused=filtered('task-command-tests.log');module=filtered('task-dates-states-tests.log');workspace=filtered('workspace-task-dates-tests.log');lint=filtered('workspace-task-dates-clippy.log')
    assert 'test result: ok. 4 passed;' in focused and 'test result: FAILED' not in focused
    assert 'command_cases::twenty_two_calendar_truths' in module and 'test result: FAILED' not in module and 'error:' not in module
    assert 'test result: FAILED' not in workspace and 'error:' not in workspace and 'Doc-tests memoweave_understanding' in workspace
    assert 'error:' not in lint and 'Finished' in lint
    dest=ROOT/'docs/交付记录/TSK-003';evidence=dest/'evidence';evidence.mkdir(parents=True,exist_ok=True)
    for name,body in [('focused-cases.log',focused),('module-tests.log',module),('workspace-tests.log',workspace),('workspace-clippy.log',lint)]:
        (evidence/name).write_text(body,encoding='utf8')
    cases=json.loads((ROOT/'evals/fixtures/lighthouse/date-cases.json').read_text(encoding='utf8'))
    (evidence/'date-case-inputs.json').write_text(json.dumps(cases,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text('''# TSK-003 原发生时间日期、依赖与用户状态命令

模块实现和当前验证完成。用户 UI/语音身份意图与 Core 的真实许可/上下文仍待装配；完成核验与通知由 TSK-004 实现。实施、自审为 Codex，没有外部独立审核声明。

V1：22 个冻结真值逐项通过，覆盖跨日/月/年、闰年、上海/纽约、夏令时、区间、月份、否定改期、尽快/开会前、非法日期、未知原日期和迟到旧录音。已知字段解析与未知结果合计22/22，不按导入日推算未知原日期。另验证明确指定纽约时区相对原UTC瞬间解析、来源时区保持不变，以及“本周五下班前”不填18:00。日历适配使用FND确定性解析，不用模型自评分。

V2：真实任务库中用户明确记录等待客户确认，依赖初始None、接受Unknown、结果未知、期限仍未知；None不冒称确认不满足。显式确认false保持WaitingOthers，确认true才能回Pending。等待时不能直接开始，继续仍缺条件也保持WaitingOthers。周五可能讨论/建议不成为明确交办的提案与存储回归另由UND-003/TSK-002的240开发场景覆盖，不伪称本卡新跑语言模型。

V3：开始→用户暂停Blocked→等待他人→确认条件→Pending→进行中→取消→显式重开的真实SQLCipher状态链通过；全部沿原ID增加修订、保留证据，不能把取消当完成，也不能用普通开始隐式重开终态。用户确认期限被标记保护，十次重投只返回原回执，后续模型复算保留用户确认日；篡改确认文本被拒绝。临时命令不写用户操作/任务SQL，结束不可读。提交最后一刻撤权不改变任务也不留操作回执。

4个聚焦测试（含22个日期真值和额外边界）、任务模块全测试、工作区all-features测试和严格Clippy通过。测试证明模块日期规则、真实存储/状态/保护与门禁，受控用户证据不是自然语音或完整UI/Core已经可用的声明。来源、任务与记忆的物理生命周期及跨范围只读收窄仍须后续完成。规范：[日期与状态](../../../specs/tasks/dates-and-state.md)。MVP Goal继续active。
''',encoding='utf8')
    print(json.dumps({'card':'TSK-003','focused_tests':4,'date_truths':len(cases),'mvp_complete':False}))


if __name__=='__main__':main()

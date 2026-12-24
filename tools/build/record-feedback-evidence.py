"""Archive actual MEM feedback, Root dispatch and consumer evidence."""
import hashlib
import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

def clean(name):
    return '\n'.join(l for l in (ROOT/'.local'/name).read_text(encoding='utf8', errors='replace').splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n'

def main():
    tests = clean('memory-feedback-final-tests.log')
    lint = clean('memory-feedback-final-clippy.log')
    root = clean('root-feedback-adapter-layout-tests.log')
    assert all(s in tests for s in ['twenty_actual_scoped_corrections_survive_reopen', 'run_only_feedback_stays_volatile', 'fact_correction_and_real_business_change', 'local_identity_reassessment_updates_unconfirmed', 'actual_root_feedback_handler_binds_payload_cancellation_and_identity_commit'])
    assert '4 passed; 0 failed' in tests and 'ROOT_FEEDBACK' in root and 'Finished' in lint
    assert all('test result: FAILED' not in s and 'error[' not in s and '\nerror:' not in s for s in [tests, lint, root])
    total = sum(int(x) for x in re.findall(r'test result: ok\. (\d+) passed;', tests))
    out = ROOT/'docs/交付记录/MEM-005'
    ev = out/'evidence'
    ev.mkdir(parents=True, exist_ok=True)
    for name, body in [('module-consumer-root-tests.log', tests), ('clippy.log', lint), ('actual-root-dispatch.log', root), ('initial-root-missing-layout-failure.log', clean('root-feedback-adapter-first-tests.log'))]:
        (ev/name).write_text(body, encoding='utf8')
    paths = [ROOT/p for p in ['crates/memory/src/feedback.rs', 'crates/memory/src/repository.rs', 'crates/memory/src/rules.rs', 'crates/memory/tests/feedback.rs', 'crates/identity/src/revisions.rs', 'crates/tasks/tests/cases/identity_feedback.rs', 'crates/app-runtime/src/feedback_dispatch.rs', 'crates/app-runtime/tests/cases/feedback_dispatch.rs', 'specs/memory/feedback.schema.json']]
    (ev/'source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix(): hashlib.sha256(p.read_bytes()).hexdigest() for p in paths}, indent=2)+'\n', encoding='utf8')
    (out/'交付记录.md').write_text(f'''# MEM-005 反馈影响分析与跨会话复用

实施/自审：Codex，2026-11-14；Windows11、Rust1.99.1、实际SQLCipher/ING/MEM/IDN/UND验证器/TSK仓储及Root类型适配器。公开接口与最终提交门约束见[规范](../../../specs/memory/feedback.md)，传输Schema由实际编译DTO生成。

| 指标 | 实际输入与操作 | 结果 |
| --- | --- | --- |
| V1 | 人工身份修正，未确认/人工确认交办人各一场景；实际IDN→UND验证→TSK重评估 | 未确认更新，已确认保持并生成冲突候选；不全局改姓名。Root实际身份适配器另测取消无写入、真实提交、旧预览拒绝 |
| V2 | 10组表达各有2个项目含义，共20条限定作用域修正；200次旧提案覆盖；关闭所有仓储/数据库后重开 | 20/20正确复用=100%，旧提案覆盖0/200，跨项目污染0，无通用范围回退 |
| V3 | 撤销一个项目反馈，重读当前规则/修订；原事实、纠错和后续真实变化分不同known/valid时间查询 | 前一有效含义恢复，另一项目不变；过去当时所知、现在对过去的纠错、未来真实变更均保留独立结果 |

MEM四个新增场景组全部通过；IDN/TSK/Root/LIF与MEM普通回归合计{total}项通过，ignored未计作执行，严格Clippy通过。完整日志、首次Root因音频布局缺失失败及修复后的实际适配器证据、源SHA见[evidence](evidence)。初始身份/任务角色/规则含义为受控契约真值，不作为自然语言理解或认人准确率。R1测试先关闭Root运行门再清除RAM，无持久化业务写入、旧反馈不能重放；全局关闭登记由LIF/Root继续装配。

反馈类型分类、真实依赖预览、命令SHA和期望修订校验已实现；MEM规则/事实实际写入，Root已安装IDN与TSK实际命令适配器。ING/UND/PRC完整交互和全部反馈界面的生产装配仍归Root/UI后续卡，不借分类接口宣称已上线。身份自动识别质量失败仍由IDN-003保留；本卡没有放行该质量门。模块验收V1/V2/V3通过，MVP仍未完成。
''', encoding='utf8')
    print(json.dumps({'card':'MEM-005', 'actual_regression_tests':total, 'scoped_corrections':20, 'old_extraction_attempts':200, 'MVP':'incomplete'}))

if __name__ == '__main__':
    main()

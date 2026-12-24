"""Record TSK-002 real database adoption and explicit module/test limits."""
import json
from pathlib import Path

ROOT=Path(__file__).resolve().parents[2]


def filtered(name):
    return '\n'.join(line for line in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in line and 'linker stdout:' not in line)+'\n'


def main():
    quality=json.loads((ROOT/'artifacts/tasks/recorded-local-adoption-quality.json').read_text(encoding='utf8'))
    tests=filtered('task-assignment-tests.log');actual=filtered('task-full-recorded-adoption.log');workspace=filtered('workspace-tasks-adoption-tests.log');lint=filtered('workspace-tasks-adoption-clippy.log')
    assert 'test result: ok. 11 passed;' in tests and 'test result: FAILED' not in tests
    assert 'test result: ok. 1 passed;' in actual and 'test result: FAILED' not in actual
    assert 'test result: FAILED' not in workspace and 'error:' not in workspace and 'Doc-tests memoweave_understanding' in workspace
    assert 'Finished' in lint and 'error:' not in lint
    assert quality['actual_task_rows']==82 and quality['all']['correct_tasks']==82 and quality['all']['false_created_negative_cases']==0
    dest=ROOT/'docs/交付记录/TSK-002';evidence=dest/'evidence';evidence.mkdir(parents=True,exist_ok=True)
    (evidence/'actual-database-adoption.json').write_text(json.dumps(quality,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    for name,body in [('module-tests.log',tests),('recorded-model-real-adoption.log',actual),('workspace-tests.log',workspace),('workspace-clippy.log',lint)]:
        (evidence/name).write_text(body,encoding='utf8')
    metrics=quality['all'];rows=''
    for key,label in [('repeated_development_templates','200 条重复模板实例'),('individually_authored_counterexamples','40 条逐条编写反例')]:
        m=quality['groups'][key];rows+=f"| {label} | {m['correct_tasks']}/{m['created_tasks']} | {m['correct_tasks']}/{m['expected_tasks']} | {m['false_created_negative_cases']}/{m['negative_cases']} |\n"
    (dest/'交付记录.md').write_text(f'''# TSK-002 持续任务写入、去重和变更

任务仓库实现完成，使用真实 SQLCipher/单写/CAS；Root 组合、人工命令 UI、期限/依赖策略、完成核验和通知仍由后续卡实现。实施、自审为 Codex，无独立人工审核声明。

## V1：提案进入任务表

复用 UND-003 已记录的 240 条真实本地 Qwen 预测，在新来源与实体目录上重新运行当前 UND 校验，再经正式 TaskRepository 写入真实数据库。该次没有重新调用模型；模型的独立推理证据在 UND-003。输入只有原文及已给定的仿真角色/目录/时间，预期标签在写入完成后才用于评分。

| 场景组 | 精确率分子/分母 | 明确交办召回分子/分母 | 误建非创建场景/分母 |
| --- | --- | --- | --- |
{rows}

合计实际任务表 82 行、正确任务 82/82、非创建误建 0/169；另有 75 条待确认候选，候选不算本人活跃待办。真实读回检查执行人、项目、Pending 初始状态、Unknown 接受状态及 outcome_known=false。工程开发集包含重复模板且参与过调试，外部独立人工复核与自然工作泛化未验证；该结果不是音频/身份识别端到端准确率。

## V2：重复与可逆关联

11 项默认测试包含同一操作 100 次重投、同来源新操作 100 次复算只保留一任务/一创建事件，以及重复条件提案复用一候选 ID。两个已获 ING 同源证明的合成设备观察复用同一任务并增加来源；后识别同源时两条既有 Pending 任务保留一逻辑 ID、旧 ID 重定向，100 次重放不再写新任务或执行/提醒。

来源明确拆分，未被后续修改的任务恢复原 ID 与内容并继续增加修订；若期间改过期限，返回复核而不覆盖变更。拆合在 LongTerm 和 RunOnly 均验证；超过两条既有任务、非 Pending/人工保护/字段冲突保留待核对。音频布局是明确的合成契约输入，不声称实际手机双端或声学质量通过。真实双端与系统调度仍由后续门禁验收。

## V3：改原任务而不猜目标

任务变更必须有当前 TaskChangeBinding/修订及有效证据，由 Core gate 验证明确引用或时效情境，不能凭模型 UUID、同项目唯一记录或数组序号取得权限。测试中两个竞争任务保持分开；未绑定提案进入待确认；明确绑定只改原 task_id，另一任务不变；旧修订再次提交发生冲突。转录同目标修订更新原 ID 与未保护字段，目标改变则待复核，不创建第二个活跃任务。

临时任务/来源只在内存，不落任务、历史、操作或 outbox 行，无法以 LongTerm 读取，结束后不可读。最终提交门禁切断时持久化/临时批次都不留下业务行；存储实际重启后任务、来源与幂等回执仍可读。这里只验收模块必需 Gate，不把测试中的受控角色/许可替身当成完整 Core 授权已接线。

## 性能和范围

240 条真实数据库写入流程中位数 {metrics['adoption_ms']['median']:.3f}ms、p95 {metrics['adoption_ms']['p95']:.3f}ms、最长 {metrics['adoption_ms']['maximum']:.3f}ms。计时是 debug、小规模热 SQLCipher 图，不含原模型推理和材料导入，也不替代大规模记忆、整机负载或耐久门禁。

默认测试、额外记录预测到真实任务表评测、工作区 all-features 测试与严格 Clippy 通过，22 模块/47 条生产依赖边界通过。原文正文仅在 TSK 自有任务/候选/历史/拆合备份中，STO 操作回执只有 ID/效果；这些自有表的物理生命周期清理仍须 LIF 接线。规范见 [持续任务写入](../../../specs/tasks/adoption.md)。MVP Goal 保持 active。
''',encoding='utf8')
    print(json.dumps({'card':'TSK-002','default_tests':11,'database_tasks':82,'recorded_model_cases':240,'mvp_complete':False}))


if __name__=='__main__':main()

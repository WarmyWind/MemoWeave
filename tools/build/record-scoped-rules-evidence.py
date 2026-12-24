"""Archive MEM-004 deterministic scoped learning and encrypted restart evidence."""
from pathlib import Path
import hashlib,json
ROOT=Path(__file__).resolve().parents[2]
def filtered(name):return '\n'.join(l for l in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n'
def main():
    names=['scoped-rules-tests.log','scoped-rules-clippy.log'];logs={name:filtered(name) for name in names}
    for name,body in logs.items():assert 'error:' not in body and 'test result: FAILED' not in body,name
    assert '5 passed; 0 failed' in logs[names[0]] and 'SCOPED_TERM_TRUTH cases=20 cross_scope_uses=0 reopened=true' in logs[names[0]] and 'PREFERENCE_INTENT feedback_replays=50 accidental_persist=0 run_only_sql_writes=0' in logs[names[0]]
    assert 'Doc-tests memoweave_memory' in logs[names[0]] and 'Finished' in logs[names[1]]
    raw=(ROOT/'.local/scoped-rules-schema.log').read_text(encoding='utf8',errors='replace');schema=json.loads(raw[raw.index('\n{')+1:] if '\n{' in raw else raw);assert schema['title']=='RuleWrite'
    (ROOT/'specs/memory/rules.schema.json').write_text(json.dumps(schema,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    dest=ROOT/'docs/交付记录/MEM-004';evidence=dest/'evidence';evidence.mkdir(parents=True,exist_ok=True)
    for name,body in logs.items():(evidence/name).write_text(body,encoding='utf8')
    files=[ROOT/p for p in ['crates/memory/src/rules.rs','crates/memory/src/terminology.rs','crates/memory/src/preferences.rs','crates/memory/src/proposal_gate.rs','crates/memory/tests/scoped_rules.rs','specs/memory/rules.schema.json']]
    (evidence/'source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in files},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text('''# MEM-004 术语、临时约束与明确长期偏好

完成模块实现和真实SQLCipher持久化/重启验证。实施、自审：Codex，未进行外部独立人工复核。规范：[作用域规则](../../../specs/memory/scoped-rules.md)，结构：[RuleWrite Schema](../../../specs/memory/rules.schema.json)。MVP Goal保持active，Core自然语言交互、跨模块反馈和UI接线仍待后续。

V1：20组明确编写的A/B项目×业务有效时间术语真值，数据库实际关闭再打开后全部复用正确，跨项目串用0。项目内“评审材料”与别的项目“安装程序”和通用软件候选分别保留；无项目时不默认某项目。合并别名解析、组织/人物/受众合取、相同范围不同解释的ambiguity均通过。

V2：ThisRun一页要求只在R1，业务SQL零写入、水位不增加、end_run后不可读；明确未来给某人物的工作报告结构进入对应LTM范围。email及未知任务类型不使用报告偏好；把ThisRun改成LongTerm被拒。查看/采用一次/拒绝一次/沉默/点击各重复10次，总计50次零永久化，模型直接提交scoped_rule被拒。来源须为完整命令所绑定的可信UserCorrection，不能从导入资料自授用户确认。

V3：修正之后独立编辑，撤销旧修正预览返回Conflict；预览已经生成但提交前发生后续修改，提交也被CAS拒绝。撤销当前编辑恢复前版、停用后不再适用、历史知识点仍返回旧值、撤销停用恢复。依据被删除时对应读取拒绝，不把通用词义冒称原项目词义。

5项新增集成测试及MEM全模块回归通过，工作区全部target/all-features严格Clippy通过，包含所有消费者编译。复用既有MEM修订/依赖/确认表，无新迁移。没有把完整工作区功能重测、模型准确率或系统门禁计作本卡新增成绩；这些规则开发真值不代表自然工作泛化。物理清理与历史LTM→R1操作范围适配由后续卡完成。上游OpenSSL PDB长警告仅从归档摘要过滤，完整日志保留.local。
''',encoding='utf8')
    print(json.dumps({'card':'MEM-004','new_integration_tests':5,'scoped_term_cases':20,'incidental_feedback_replays':50,'mvp_complete':False}))
if __name__=='__main__':main()

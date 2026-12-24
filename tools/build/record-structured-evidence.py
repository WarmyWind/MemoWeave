"""Archive RET-004 real provider/consumer checks and pinned public replay."""
from pathlib import Path
import hashlib,json
ROOT=Path(__file__).resolve().parents[2]
def filtered(name):return '\n'.join(l for l in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n'
def main():
    names=['structured-public-tests.log','structured-provider-tests.log','workspace-structured-tests.log','structured-clippy.log']
    logs={name:filtered(name) for name in names}
    for name,body in logs.items():assert 'error:' not in body and 'test result: FAILED' not in body,name
    assert '6 passed; 0 failed' in logs[names[0]]
    assert '2 passed; 0 failed' in logs[names[1]] and '26 passed; 0 failed; 1 ignored' in logs[names[1]]
    assert 'Doc-tests memoweave_retrieval' in logs[names[2]] and 'Finished' in logs[names[3]]
    report=json.loads((ROOT/'artifacts/retrieval/period-results.json').read_text(encoding='utf8'))
    assert report['corpus']=='pinned-public-kubernetes-zh' and report['expected_ids']==report['returned_ids']==778 and report['duplicate_ids']==0 and report['pages']==11 and report['late']==7
    dest=ROOT/'docs/交付记录/RET-004';evidence=dest/'evidence';evidence.mkdir(parents=True,exist_ok=True)
    for name,body in logs.items():(evidence/name).write_text(body,encoding='utf8')
    (evidence/'period-results.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    files=[ROOT/p for p in ['crates/retrieval/src/hybrid.rs','crates/retrieval/src/period_scan.rs','crates/retrieval/tests/structured.rs','crates/retrieval/tests/cases/hybrid_fusion.rs','crates/memory/src/scan.rs','crates/memory/src/conflicts.rs','crates/memory/tests/conflicts.rs','crates/tasks/src/snapshots.rs','crates/tasks/tests/cases/snapshots.rs','crates/understanding/src/outcomes.rs','evals/fixtures/public/retrieval-docs.lock.json']]
    (evidence/'source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in files},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text('''# RET-004 时态混合检索与期间完整枚举

完成模块及实际SQLCipher提供方/消费者验证。实施、自审：Codex，外部独立人工复核未进行。规范：[结构与时态检索](../../../specs/retrieval/structured.md)，接口增量：[提供方公共端口](../../../specs/retrieval/structured-ports.md)。MVP Goal仍active，完整Core/采集覆盖、报告和应用尚未完成。

V1：固定公开Kubernetes中文文档30份，逐一SHA256核对锁文件后回放。777个仿真发生事件+1条跨边界区间，期间候选778按73/页分11页全部返回，ID集合完全相同，重复0、迟到7；3条未知原发生时间单列，区间不确定1，缺口共4。原发生边界半开，建立扫描后的新写入不混入；旧游标/错作用域拒绝。发生日期是明确仿真，原文时间不冒称已知。每页含复核/序列化P50约594.76ms，P95约2491.60ms，debug构建；11页小样本，非整机性能门禁。

V2：已改期的业务有效点、当时知识点与当前模式分别返回正确版本，权限按现在检查。TSK新增明确修订知识时间，真实提供方记录Pending→InProgress→Cancelled，RET按旧知识截点取Pending；缺少旧时间的记录报缺口，不伪造历史。原来源排除/删除使既有结果失效，主事实不可用不会复活旧期限。

V3：冲突候选有独立ID及明确争议目标，不修改原head、确认保护或默认事实；10次重放一条，裁决后当前关闭、当时仍可见。验证过的模型候选不能获得用户确认。混合查询保留冲突组，排名Top-K不隐藏冲突。需求→行动→产物正反两向两跳均命中；三个事件和重复索引键同属一个源时独立支持数仍1。RRF经过真实FTS/语义索引适配器组合验证，向量提供方为确定性替身，仅验证组合逻辑，不计作新本地模型质量。真实BGE质量/性能已在RET-003单独执行。

6项RET集成、2项MEM提供方及2项TSK新用例通过；TSK全部26项通过、1项真实模型测试未在本卡重跑。完整工作区all-features和严格Clippy通过。早先页的来源后来删除，末页仍可完成ID枚举但evidence_complete=false；R1零业务SQL/水位不变、结束后不可读。默认测试跳过的真实设备/模型项不计为通过。

覆盖范围仅为捕获事件集合，不等于所有工作或持续开机。跨页最终报告还须复核所有引用；历史LTM→R1临时使用适配、跨模块物理清理、前台情境/自由目标/输出上下文预算及系统级性能待后续。上游OpenSSL PDB长警告行仅在归档摘要过滤，完整日志保留.local。
''',encoding='utf8')
    print(json.dumps({'card':'RET-004','public_candidates':778,'duplicate_ids':0,'mvp_complete':False}))
if __name__=='__main__':main()

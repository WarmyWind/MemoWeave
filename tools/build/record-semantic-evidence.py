"""Archive actual BGE relevance, generation recovery and honest scale limits."""
from pathlib import Path
import hashlib
import json
ROOT=Path(__file__).resolve().parents[2]
def filtered(name):return '\n'.join(line for line in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in line and 'linker stdout:' not in line)+'\n'
def main():
    names=['semantic-tests.log','semantic-public-test.log','semantic-scale.log','semantic-scale-baseline.log','semantic-query-plan-before.log','semantic-query-plan-after.log','workspace-semantic-tests.log','semantic-clippy.log']
    logs={name:filtered(name) for name in names}
    for name,body in logs.items():assert 'error:' not in body and 'test result: FAILED' not in body,name
    assert '7 passed; 0 failed; 2 ignored' in logs['semantic-tests.log']
    assert '1 passed; 0 failed' in logs['semantic-public-test.log'] and '1 passed; 0 failed' in logs['semantic-scale.log']
    assert 'TEMP B-TREE' in logs['semantic-query-plan-before.log'] and 'TEMP B-TREE' not in logs['semantic-query-plan-after.log']
    assert 'Doc-tests memoweave_retrieval' in logs['workspace-semantic-tests.log'] and 'Finished' in logs['semantic-clippy.log']
    report=json.loads((ROOT/'artifacts/retrieval/semantic-public-results.json').read_text(encoding='utf8'))
    scale=json.loads((ROOT/'artifacts/retrieval/semantic-scale-results.json').read_text(encoding='utf8'))
    baseline=json.loads((ROOT/'artifacts/retrieval/semantic-scale-baseline.json').read_text(encoding='utf8'))
    assert report['documents']==report['queries']==30 and report['correct_at_20']>=27 and report['dimension']==512
    assert scale['vectors']==100000 and scale['selected_project_vectors_compared']==50000 and scale['after_source_denial_compared']==25000 and scale['distinct_sources']==4 and scale['samples']==12
    raw=(ROOT/'.local/semantic-schema.log').read_text(encoding='utf8',errors='replace');start=raw.find('\n{');schema=json.loads(raw[start+1:] if start>=0 else raw);assert schema['title']=='SemanticContract'
    (ROOT/'specs/retrieval/semantic.schema.json').write_text(json.dumps(schema,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    dest=ROOT/'docs/交付记录/RET-003';evidence=dest/'evidence';evidence.mkdir(parents=True,exist_ok=True)
    for name,body in logs.items():(evidence/name).write_text(body,encoding='utf8')
    for name in ['semantic-public-results.json','semantic-scale-results.json','semantic-scale-baseline.json']:(evidence/name).write_bytes((ROOT/'artifacts/retrieval'/name).read_bytes())
    files=list((ROOT/'crates/retrieval/src').rglob('*.rs'))+list((ROOT/'crates/retrieval/migrations').glob('*.sql'))+list((ROOT/'crates/retrieval/tests').rglob('*.rs'))
    (evidence/'source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in files},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text(f'''# RET-003 本地语义索引与代次重建

模块、实际本地模型及受控向量压力验证完成。实施、自审：Codex；无独立人工留出评审。规范：[语义索引](../../../specs/retrieval/semantic.md)。正式Root/LIF组合和混合/期间检索仍待后续，MVP Goal保持active。

V1：固定本地BGE small zh v1.5（实际manifest身份{report['model_identity']}），CPU4/AppContainer无网络进程，经JobBoundModelProvider业务端口、实际SourceStore与SQLCipher处理30份中文运维文档。固定Kubernetes commit fe0b20298483501236ad25c02c4271b876144d03、CC-BY-4.0署名/许可hash与Git blob校对，719396原字节/591343 scalar生成{report['vectors']}向量。30个逐条编写的中文操作目标，目标文档Recall@20={report['correct_at_20']}/30；90次含真实模型/最终序列化查询P50 {report['serialized_query']['p50_ms']:.2f}ms、P95 {report['serialized_query']['p95_ms']:.2f}ms。逐文档含模型索引P95 {report['index']['p95_ms']:.2f}ms，含不同长度、首次worker启动/权重验证等，不当作单片延迟。

该指标为开发集文档定位，未逐句判定答案与所有关键事实，不能宣称一般工作领域/留出集90%或业务理解准确率。源原发生时间保持Unknown，时间仿真另列；只处理文档字节，没有执行其中kubectl或脚本。长Unicode边界/重叠覆盖在有实际断言的模块测试验证；截断批次丢弃并缩小，绝不保存截断向量，未知警告拒绝。

V2：7个默认测试（6个实质案例+进程故障helper），另2个真实/压力测试默认ignored并单独执行。完整代次计数/manifest、空间不混、旧provider拒绝、来源Deleted后新代次不能启用且当前比较不包含该源、R1不写SQL/结束不可读均通过。实际子进程退出77后部分代次不可见，重新打开库只继续缺失文档，不重embed已提交项。缓存不缓存权限或正文，按generation/当前epochs失效，并有显式Root/LIF清理钩子；新查询仍核对当前Source和项目，旧授权不靠缓存复活。跨范围LongTerm→RunOnly历史只读收窄尚待适配。

V3：100000×512维有限单位向量、4个合成来源/2项目，真实SQLCipher/筛选/精确比较。项目范围实际比较50000条，来源限制后25000条；未限定项目100000条。旧SQL每页临时排序导致P95 {baseline['p95_ms']:.2f}ms；EXPLAIN与修复后的有序游标访问均归档。最后Release热缓存项目内12次P50 {scale['p50_ms']:.2f}ms、P95 {scale['p95_ms']:.2f}ms，全范围热P95 {scale['unrestricted_warm_p95_ms']:.2f}ms，来源限制查询{scale['source_denial_query_ms']:.2f}ms；单独冷缓存装载{scale['cold_query_ms']:.2f}ms。进程峰值RSS {scale['process_memory_bytes']['peak_rss']/1048576:.2f}MiB。

冷装载约5秒仍是限制，未隐藏在热统计中；启动/闲时预热与联合资源由OPS/VAL验证。压力向量为合成one-hot，模型推理未计时，只有4个来源；不能冒称十万真实语义推理、十万独立来源权限、180天实机或多模型联合预算。384MiB派生缓存预算及Root失效/排空钩子尚须最终装配，物理清理由LIF完成。

工作区all-features、严格Clippy通过，原始PDB长警告在归档摘要中过滤。开发中一轮真实测试曾在撤权后错误创建测试问题而失败，修正测试顺序后真实模型全链重跑通过；不计该失败轮为成功质量记录。
''',encoding='utf8')
    print(json.dumps({'card':'RET-003','actual_documents':30,'vectors':report['vectors'],'scale_vectors':100000,'mvp_complete':False}))
if __name__=='__main__':main()

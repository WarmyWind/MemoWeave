"""Archive transitive egress admission repair and a fully permitted live case."""
from pathlib import Path
import hashlib,json,re,shutil,zipfile
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/EXE/evidence-progress/upstream-egress'
def clean(name):return '\n'.join(s for s in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in s and 'linker stdout:' not in s)+'\n'
tests=clean('upstream-egress-accepted-tests.log');nested=clean('upstream-egress-nested-tests.log');lint=clean('upstream-egress-accepted-clippy.log');actual_log=clean('upstream-egress-actual-positive.log');perf=clean('upstream-egress-closure-performance.log');before=clean('upstream-egress-before-fix.log')
for log in [tests,nested,lint,actual_log,perf]:assert 'test result: FAILED' not in log and '\nerror:' not in log and 'error[' not in log
assert 'derived question bypassed upstream cloud permission' in before and 'FAILED' in before
assert 'derived_question_cannot_hide_an_upstream_source' in tests and 'clarification_dependency_closure' in tests
assert 'nested_dependency_inputs' in nested and 'Finished' in lint
assert 'actual_codex=true local_meter=true files=2' in actual_log
metrics=json.loads(re.search(r'SCOPED_INPUT_CLOSURE_PERF (\{[^\n]+\})',perf)[1])
actual_dir=ROOT/'.local/full-context-preparation/derived'
actual=json.loads((actual_dir/'actual.json').read_text(encoding='utf8'))
assert len(actual['upstream_inputs'])==1 and actual['input_count']==3 and not actual['externally_delivered']
assert '825100.80' in json.dumps(actual['model_ast'],ensure_ascii=False)
binary=json.loads((ROOT/'.local/upstream-egress-binary.json').read_text(encoding='utf8'))
assert hashlib.sha256((ROOT/binary['binary_file']).read_bytes()).hexdigest()==binary['sha256']
OUT.mkdir(parents=True,exist_ok=True)
for name,log in [('tests.log',tests),('nested-tests.log',nested),('clippy.log',lint),('actual-positive.log',actual_log),('performance.log',perf),('before-fix.log',before)]: (OUT/name).write_text(log,encoding='utf8')
(OUT/'actual.json').write_text(json.dumps(actual,ensure_ascii=False,indent=2)+'\n',encoding='utf8');(OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8');(OUT/'binary-provenance.json').write_text(json.dumps(binary,indent=2)+'\n',encoding='utf8')
files=OUT/'files';files.mkdir(exist_ok=True)
for receipt in actual['file_receipts']:
    path=actual_dir/receipt['leaf_name'];assert hashlib.sha256(path.read_bytes()).hexdigest()==receipt['sha256']
    if receipt['format']=='docx':
        with zipfile.ZipFile(path) as z:assert b'825100.80' in z.read('word/document.xml')
    shutil.copyfile(path,files/path.name)
paths=['crates/ingestion/src/evidence_dependencies.rs','crates/ingestion/src/source_store.rs','crates/ingestion/tests/source_store.rs','crates/retrieval/src/context_builder.rs','crates/app-runtime/src/codex_dispatch.rs','crates/app-runtime/tests/cases/context_egress.rs','specs/ingestion/evidence-dependencies.md']
(OUT/'source-sha256.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
passed=sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',tests)))+sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',nested)))
(OUT.parent.parent/'upstream-egress-progress.md').write_text(f'''# 派生资料的上游外发权限修复

2026-11-14，Codex 实施与自审。[提供方与消费者规则](../../../specs/ingestion/evidence-dependencies.md)。真实 ING/RET/网关集成的负例先复现：派生问题 B 可外发、其金额源头 A 仅获准本地读取，旧准入仍可准备请求。复现只调用 prepare，不调用 send 或模型；控制文本为编写的公开虚构数据，不能说曾发生真实私密资料泄露。

修复后 ING 返回完整存储用途闭包，RET 原始输入与澄清补充均整体计量、绑定上游，Codex transport 再验完整性，旧准备端口拒绝派生输入降级。无 Cloud 的上游让准入拒绝，桥接启动与支出均为 0；本地历史引用继续按原始不可变位置读取，当前撤权仍拒绝；多层/共享上游去重、数量上限拒绝部分闭包均经过实际 SQLCipher 测试。

本轮普通执行 {passed} 次通过，包含重复 example 与子进程守卫，ignored 不作通过。严格 Clippy 通过。另有 1 条实际 Codex 正例：3 个上下文证据输入、完整资源授权，本地实际词表计量，目标未含金额，模型从上游保留 825100.80 及“尚未核对/尚未提交或验收”，引用上游 S1 后生成 DOCX/Markdown，两份均独立回读并登记 SavedCopy。没有外部交付。生成及保存约 {actual['elapsed_seconds']:.2f} 秒，测试另含计量冷启动和并行回归负载，不作启动 SLA。

独立性能样本为 9 个实际 SQLCipher 输入、200 次完整闭包读取，debug p50 {metrics['p50_ms']:.2f} ms、p95 {metrics['p95_ms']:.2f} ms、p99 {metrics['p99_ms']:.2f} ms，无写入/模型调用。数据为范围合同控制输入，不冒充真实工作语料质量或复杂深链性能验收。原失败、源码/实际正例二进制 SHA、指标及真实文件见 [evidence-progress/upstream-egress](evidence-progress/upstream-egress)。

时钟、角色/语义和权限是明确控制的集成夹具；实际 Codex、实际本地计量、SQLCipher、文件及回读无替身。默认应用尚未配置 Agent、采集或手机，完整生命周期参与者仍待完成；这次修复没有完成 EXE-004、系统门禁或 MVP，Goal 保持 active。
''',encoding='utf8')
print(json.dumps({'ordinary_test_executions':passed,'actual_codex_positive_scenarios':1,'verified_files':2,'closure_p95_ms':metrics['p95_ms'],'MVP_complete':False}))

"""Freeze real preparation/clarification files and scope-dependency evidence."""
from pathlib import Path
import hashlib
import json
import re
import shutil
import zipfile

ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/EXE/evidence-progress/context-preparation'

def clean(name):
    return '\n'.join(line for line in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in line and 'linker stdout:' not in line)+'\n'

tests=clean('context-preparation-final-tests.log')
lint=clean('context-preparation-clippy-accepted.log')
one=clean('actual-context-preparation-one-turn.log')
two=clean('actual-clarification-first.log')
perf=clean('scoped-derived-performance-isolated.log')
for log in [tests,lint,one,two,perf]:
    assert 'test result: FAILED' not in log and '\nerror:' not in log and 'error[' not in log
assert 'Finished' in lint
assert 'clarified=false' in one and 'clarified=true' in two
assert 'root_clarification_binds_actual_user_proof' in tests and 'clarified_context_changes_only_after_accepted_response' in tests
metrics=json.loads(re.search(r'SCOPED_DEPENDENCY_PERF (\{[^\n]+\})',perf)[1])
OUT.mkdir(parents=True,exist_ok=True)
for name,content in [('tests.log',tests),('clippy.log',lint),('actual-one-turn.log',one),('actual-two-turn.log',two),('performance.log',perf),('initial-registration-failure.log',clean('context-preparation-actual-first.log')),('dependency-before-fix.log',clean('scoped-derived-before-fix.log')),('initial-borrow-check.log',clean('clarified-context-first-check.log')),('initial-clippy.log',clean('context-preparation-final-clippy.log')),('initial-helper-scope-failure.log',clean('root-clarification-second-tests.log'))]:
    (OUT/name).write_text(content,encoding='utf8')
files=[]
for variant in ['one-turn','clarified']:
    source=ROOT/'.local/full-context-preparation'/variant
    actual=json.loads((source/'actual.json').read_text(encoding='utf8'))
    assert actual['actual_codex'] and actual['actual_local_token_meter'] and not actual['externally_delivered']
    assert len(actual['registered'])==2 and len(actual['file_receipts'])==2
    destination=OUT/'files'/variant
    destination.mkdir(parents=True,exist_ok=True)
    (destination/'actual.json').write_text(json.dumps(actual,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    for receipt in actual['file_receipts']:
        path=source/receipt['leaf_name'];data=path.read_bytes()
        assert hashlib.sha256(data).hexdigest()==receipt['sha256'] and len(data)==receipt['bytes']
        if receipt['format']=='docx':
            with zipfile.ZipFile(path) as doc:
                assert 'word/document.xml' in doc.namelist()
                text=doc.read('word/document.xml').decode('utf8')
                assert '1200.50' in text
                if variant=='clarified':assert '2026-11-18' in text
        shutil.copyfile(path,destination/path.name)
        files.append({'path':str((destination/path.name).relative_to(ROOT)).replace('\\','/'),'bytes':len(data),'sha256':receipt['sha256']})
(OUT/'metrics.json').write_text(json.dumps({'scoped_dependency_read':metrics,'files':files},ensure_ascii=False,indent=2)+'\n',encoding='utf8')
paths=['crates/app-runtime/src/codex_dispatch.rs','crates/app-runtime/src/preparation_context.rs','crates/app-runtime/src/artifact_registration.rs','crates/app-runtime/tests/cases/context_egress.rs','crates/execution/src/run_state.rs','crates/execution/tests/run_state.rs','crates/retrieval/src/cache.rs','crates/retrieval/src/context_builder.rs','crates/ingestion/src/source_store.rs','crates/ingestion/tests/source_store.rs','specs/execution/context-continuation.md']
(OUT/'source-sha256.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
binary=ROOT/'target/debug/deps/artifact_handoff-6eb0afc82fb4a957.exe'
(OUT/'binary-provenance.json').write_text(json.dumps({'current_one_turn_test_binary_sha256':hashlib.sha256(binary.read_bytes()).hexdigest(),'two_turn_binary_sha256_captured':False,'note':'Two-turn run preceded two Clippy slice-style corrections in unrelated contract tests; production source unchanged. Do not label the later binary hash as the earlier two-turn binary.'},indent=2)+'\n',encoding='utf8')
passed=sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',tests)))
(OUT.parent.parent/'context-preparation-progress.md').write_text(f'''# 完整上下文准备与澄清续跑

2026-11-14，Codex 实施与自审。[接口与范围约定](../../../specs/execution/context-continuation.md)。真实 ING/RET/EXE/UND 端口、本地 SQLCipher、受控 ReportAST、实际文件与回读接通；默认桌面启动器尚未组合这些服务。

普通回归 {passed} 次执行通过，包含 example 重复及子进程守卫，ignored 不当通过。覆盖篡改上下文、缺失/跨会话/未绑定回答、撤权、同运行续跑、旧句柄失效、原背景保留、真实输出依赖、旧回答修订失效，以及撤回回答后托管原件/文字同时拒绝。严格 Clippy 通过，初次失败与修正后日志都保留。

另外实际运行了两个公开虚构目标的 Codex 用例：一轮准备产生 DOCX/Markdown；两轮用例先仅询问核对日期，再保持同一 run 与已有术语背景，将回答日期 2026-11-18、金额 1200.50 和“尚未核对/未提交”写入真实文件。四份文件逐字节 SHA 对应验证回执，归档在 [evidence-progress/context-preparation/files](evidence-progress/context-preparation/files)。均登记为 SavedCopy/AgentAssisted，没有对外发送或宣称验收；本地计量使用实际本地词表，不称为 Codex 供应商精确计费。生成/续跑耗时约 20.4 秒和 30.4 秒，整个测试约 75.1 秒和 85.5 秒，冷启动/计量不混进生成耗时。样本仅两条，不能宣称整体质量验收。

首轮真实生成已有文件，但临时产物依赖长期依据的登记失败。提供方合同用例复现 PermissionDenied 后，ING 增加严格单向的派生依赖解析；保留直接 API 的精确范围，并验证禁止提升到长期、禁止跨 R1、嵌套权限和仅上游撤回。Root 原件读取使用同一依赖门。

独立 debug 性能样本：1 个临时派生对象依赖 8 个真实 SQLCipher 长期来源，1000 次完整 view 读取，p50 {metrics['p50_ms']:.3f} ms、p95 {metrics['p95_ms']:.3f} ms、p99 {metrics['p99_ms']:.3f} ms，读取无写入。文本是编写的范围合同控制输入，没有模型调用；不是长期全库、语音感知或真实工作语料质量指标。

语义目录、授权与时钟在此集成夹具中明确控制；真实 Codex、网关、计量、文件 I/O 和回读没有替身。实际产物回执的 2026-11-13 时间也是夹具时钟，不冒充物理保存时间。执行 UI、实际当前工作绑定、默认应用组合、LIF 全局取消/等待和到期调度仍待完成，EXE-004 与 MVP 保持未完成。两轮运行的二进制 SHA 当时未冻结，后续一轮的二进制 SHA 不替代它；源码与该限制单列归档。
''',encoding='utf8')
print(json.dumps({'ordinary_test_executions':passed,'actual_codex_scenarios':2,'verified_files':len(files),'performance':metrics,'MVP_complete':False}))

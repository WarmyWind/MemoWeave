"""Archive a real excluded export port and schema-consumer regression."""
from pathlib import Path
import hashlib,json,re
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/LIF/evidence-progress/portable-index'
def clean(name):
    return '\n'.join(s for s in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in s and 'linker stdout:' not in s)+'\n'
tests=clean('portable-index-final-tests.log');lint=clean('portable-index-final-clippy.log')
assert 'RET_PORTABLE actual_sqlcipher_index=true explicit_rebuildable_exclusion=true' in tests
assert 'ROOT_PROFILE actual_dpapi=true actual_sqlcipher=true' in tests and 'LIF_SCHEMA accepted_portable_v2_preserved=true' in tests
assert all('test result: FAILED' not in s and '\nerror:' not in s and 'error[' not in s for s in [tests,lint])
assert 'Finished' in lint
passed=sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',tests)))
OUT.mkdir(parents=True,exist_ok=True)
(OUT/'tests.log').write_text(tests,encoding='utf8');(OUT/'clippy.log').write_text(lint,encoding='utf8')
(OUT/'initial-missing-function-delimiter.log').write_text(clean('portable-index-first-test.log'),encoding='utf8')
paths=['crates/retrieval/src/lifecycle.rs','crates/retrieval/src/fulltext_lifecycle.rs','crates/lifecycle/tests/actual_pipeline.rs','crates/app-runtime/src/schema.rs','specs/retrieval/lifecycle-cleanup.md','specs/lifecycle/export-backup.md']
(OUT/'source-sha256.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
(ROOT/'evals/modules/LIF/portable-index-progress.md').write_text(f'''# 可重建索引导出排除与Root迁移补全

2026-11-14，Codex实施/自审。RET新增明确export实现，实际核对Export动作、页/游标、来源范围及当前ING访问后排除可重建索引，返回0业务对象，无导出写入。词项、全文缓存、模型向量和索引配置不混入可迁移业务DTO；恢复仍需从获准来源重建。此实现替代原先缺失的export钩子，非将Unsupported静默转成空结果。

实际SQLCipher词法索引、真实ING/LIF撤回门和FND ParticipantRegistry消费者通过：完整端口允许登记索引类型；越界范围、错误动作、额外游标和撤回来源拒绝，memory_seq不因导出变化。许可/时钟是明确控制的集成夹具，不作为生产Root授权已接线或语义模型质量。索引模型未调用，不伪造模型导出性能。

统一Root Schema另补入已存在的MEM清理迁移4和RPT清理迁移2；未靠建表宣称业务端口/来源已就绪。Root/RET/LIF本轮{passed}次普通执行通过，含重复example及子进程守卫，ignored未当实际执行；严格Clippy通过。首轮语法括号错误及修正后结果均留档，见[evidence-progress/portable-index](evidence-progress/portable-index)。

仍缺ING重评估钩子、UND业务导出、TSK/PRC完整生命周期与生产组合，IDN公共端口版本也需按真实消费者审计。根据信息完整性继续关闭未支持的持久化能力；LIF-003、OPS-002及MVP没有因此完成，Goal保持active。
''',encoding='utf8')
print(json.dumps({'ordinary_test_executions':passed,'explicit_excluded_index_export_objects':0,'all_persistent_types_ready':False,'MVP_complete':False}))

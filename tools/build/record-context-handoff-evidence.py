"""Archive RET-005 real context/EXE seam, local metering and scoped regressions."""
from pathlib import Path
import hashlib,json
ROOT=Path(__file__).resolve().parents[2]
def filtered(name):return '\n'.join(l for l in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n'
def schema(name):
    raw=(ROOT/'.local'/name).read_text(encoding='utf8',errors='replace');return json.loads(raw[raw.index('\n{')+1:] if '\n{' in raw else raw)
def main():
    names=['workspace-context-builder-tests.log','context-builder-clippy.log','context-task-provider.log','context-handoff-release.log','token-meter-real.log']
    logs={name:filtered(name) for name in names}
    for name,body in logs.items():assert 'error:' not in body and 'test result: FAILED' not in body,name
    workspace=logs[names[0]];assert '18 passed; 0 failed; 1 ignored' in workspace and 'context_handoff::actual_execution_runtime_rechecks_opaque_context_before_dispatching ... ok' in workspace and 'Doc-tests memoweave_retrieval' in workspace
    assert 'semantic_scope::a_run_only_query_can_read_ltm_index_while_its_embedding_job_remains_run_only ... ok' in workspace and 'snapshot_cases::real_context_package_tracks_task_revision_changes_inside_its_lifetime ... ok' in workspace
    assert 'Finished' in logs[names[1]] and '1 passed; 0 failed' in logs[names[3]] and 'TOKEN_METER_REAL cases=6 revoked_rejected=1 cancelled_rejected=1' in logs[names[4]]
    context=schema('context-package-schema.log');semantic=schema('context-semantic-schema.log');assert context['title']=='ContextPackage' and 'temporal_basis' in context['properties'] and 'work_events' in context['properties'];assert 'operation_use_scope' in semantic['definitions']['SemanticQuery']['properties']
    (ROOT/'specs/retrieval/context-package.schema.json').write_text(json.dumps(context,ensure_ascii=False,indent=2)+'\n',encoding='utf8');(ROOT/'specs/retrieval/semantic.schema.json').write_text(json.dumps(semantic,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    report=json.loads((ROOT/'artifacts/retrieval/context-meter-results.json').read_text(encoding='utf8'));assert report['n']==12 and report['profile']=='release' and report['utf8_wire_bytes']<=report['budget']==10000 and report['actual_meter_token_range'][1]<=10000 and report['remote_calls']==0 and report['critical_values_preserved_per_package']==5
    dest=ROOT/'docs/交付记录/RET-005';evidence=dest/'evidence';evidence.mkdir(parents=True,exist_ok=True)
    for name,body in logs.items():(evidence/name).write_text(body,encoding='utf8')
    for name in ['context-meter-results.json','token-meter-results.json']:(evidence/name).write_bytes((ROOT/'artifacts/retrieval'/name).read_bytes())
    (evidence/'token-meter-manifest.json').write_bytes((ROOT/'data/models/token_meter/manifest.json').read_bytes())
    files=[ROOT/p for p in ['crates/retrieval/src/context_builder.rs','crates/retrieval/src/cache.rs','crates/retrieval/src/hybrid.rs','crates/retrieval/src/semantic.rs','crates/retrieval/src/contracts.rs','crates/retrieval/tests/cases/context_handoff.rs','crates/retrieval/tests/cases/semantic_scope.rs','crates/model-gateway/src/token_meter.rs','crates/model-gateway/src/job_provider.rs','workers/inference/host/tokenizer_broker.py','crates/understanding/src/context.rs','crates/memory/src/scan.rs','crates/memory/src/rules.rs','crates/tasks/src/snapshots.rs','crates/tasks/tests/cases/snapshots.rs','crates/execution/src/run_state.rs']]
    (evidence/'source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in files},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text(f'''# RET-005 预算内上下文、范围覆盖与失效

完成模块及实际SQLCipher提供方/EXE消费者接线验证。实施、自审：Codex；外部独立人工复核未进行。规范：[上下文交接](../../../specs/retrieval/context-handoff.md)，[提供方增量](../../../specs/retrieval/context-ports.md)。MVP Goal仍active，原生采集/最终Core/UI/Android/系统性能未完成。

V1：无事件引用或附件的自由目标，由当前有效情境自动取项目/任务/对象进行真实检索；无有效指向才关键澄清。12项新增RET上下文用例通过；另有语义三作用域收窄与任务提供方实际修订消费者用例。旧情境不授予文件能力，未知人物和Reported事件不冒称本人完成。不是自然语言泛化或真实桌面全链路成绩。

V2：20份带明确测试前缀的固定公开Kubernetes文档分片、人工标注的期限/金额/否定/冲突，在最终序列化JSON中逐项保留5个关键值。完整强制单元放不下则分阶段、分词和交接0次；可选整单元省略有缺口。真正本地Qwen词表/llama-tokenize在AppContainer计量；Codex交接使用单独标明的字节预算，不冒称该后端精确tokenizer。6组实际分词及撤权/取消拒绝单独通过。

Release下12个不同query_id绕过缓存实测：每包约{report['utf8_wire_bytes']}字节、实际本地词表{report['actual_meter_token_range'][0]}–{report['actual_meter_token_range'][1]} token，预算10000。包含实际分词、读取/包装/序列化与最终检查的P50约{report['p50_ms']:.2f}ms、P95约{report['p95_ms']:.2f}ms；固定模型文件校验启动另计约{report['model_manifest_verify_startup_ms']:.2f}ms。见JSON原始样本。仅12个开发场景，非整机/180天/长期耐久。

V3：源撤权、MEM head/规则变更、TSK在包期限内变更、前台代次/删除epoch及TTL使旧包失效。MEM同一快照捕获head，选择到物化之间的变化拒绝。真实EXE ExecutionRuntime可prepare有效包；同ID篡改被拒；prepare后删唯一事实依据，start拒绝且受控dispatcher为0。未执行新的Codex外发，不能把该dispatcher替身算实际后端推理。完整工作区all-features及严格Clippy通过，真实模型ignored未算默认通过。

V4：本次项目覆盖保持问题ID、推进检索版本，历史事件/记忆归属不变；旧包/旧审批不能复用。R1历史读取保留原存储作用域、零业务SQL；临时术语优先但不改LTM解释。因R1无LTM水位推进，暂不读其查询缓存。受众/任务类型不匹配时不混入偏好。

显式as-known查询只用有知识时间的版本化记录；当前原文索引未追溯解析获知时间时明确省略，防止带入后来校订文字。Core仍须将真实窗口/近期指代、POL、全部依赖、生命周期清理与正式出口装配到这些端口。物理清理和真实整机门禁仍待LIF/OPS/VAL。上游OpenSSL PDB长警告仅从归档摘要过滤，完整日志保留.local。
''',encoding='utf8')
    print(json.dumps({'card':'RET-005','context_cases':12,'actual_meter_samples':12,'p95_ms':report['p95_ms'],'mvp_complete':False}))
if __name__=='__main__':main()

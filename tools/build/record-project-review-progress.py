"""Archive actual project feedback, current-cache and as-known consumers."""
from pathlib import Path
import hashlib,json,re
ROOT=Path(__file__).resolve().parents[2]
def clean(name):return '\n'.join(l for l in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n'
tests=clean('project-review-consumer-final-tests.log');lint=clean('project-feedback-ui-clippy.log')
required=['PROJECT_FEEDBACK actual_unified_feedback_service=true','PROJECT_REVIEW actual_sqlcipher=true','PROJECT_ROOT_UI actual_docx_source=true','PROJECT_R1 actual_sqlcipher_business_writes=0','PROJECT_RET actual_hybrid_stale_after_review=true','PROJECT_CONTEXT actual_context_builder=true','PROJECT_REPORT actual_report_engine=true']
assert all(x in tests for x in required) and 'Finished' in lint
assert all('test result: FAILED' not in s and 'error[' not in s and '\nerror:' not in s for s in [tests,lint])
passed=sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',tests)))
native=json.loads((ROOT/'artifacts/desktop/events-native.json').read_text(encoding='utf8'));assert len(native['checks'])==6 and all(c['passed'] for c in native['checks']);assert hashlib.sha256((ROOT/native['binary_file']).read_bytes()).hexdigest()==native['binary_sha256']
ev=ROOT/'evals/modules/UIW/evidence-progress/project-review';ev.mkdir(parents=True,exist_ok=True)
for name,body in [('module-and-consumer-tests.log',tests),('clippy.log',lint),('initial-reopen-fixture-failure.log',clean('project-review-tests-first.log')),('initial-r1-channel-failure.log',clean('project-review-tests-second.log')),('initial-history-cut-mismatch.log',clean('project-review-ret-tests-second.log'))]:(ev/name).write_text(body,encoding='utf8')
(ev/'native-project-review.json').write_text(json.dumps(native,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
for name in ['project-native-preview.png','project-native-confirmed.png','events-native-reader.png']:(ev/name).write_bytes((ROOT/'artifacts/desktop'/name).read_bytes())
paths=[ROOT/p for p in ['crates/understanding/src/project_reviews.rs','crates/understanding/src/outcomes.rs','crates/understanding/src/outcome_lifecycle.rs','crates/retrieval/src/hybrid.rs','crates/retrieval/src/period_scan.rs','crates/retrieval/src/context_builder.rs','crates/reporting/src/fact_sheet.rs','crates/app-runtime/src/event_details.rs','crates/app-runtime/src/project_feedback.rs','crates/app-runtime/src/feedback_dispatch.rs','crates/app-runtime/tests/cases/event_details.rs','apps/windows/src-tauri/src/lib.rs','apps/windows/src/bridge.ts','specs/understanding/project-reviews.schema.json','specs/understanding/outcomes.schema.json']]+list((ROOT/'apps/windows/src/features/events').rglob('*.tsx'))
(ev/'source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
(ROOT/'evals/modules/UIW/project-review-progress.md').write_text(f'''# UIW-003 项目纠正主链路进展

2026-11-14，Codex实施/自审，Windows11/Rust1.99.1/SQLCipher/实际WebView2。已实现项目查找、预览、确认、解除关联入口；本卡仍in_progress，身份纠正界面、完整任务冲突复核、默认生产Root与即时全局失效待继续。

提供方增量为UND迁移3，[项目修订契约](../../../specs/understanding/project-reviews.md)；新增真实人工修订与当前token，原始事件指纹仍负责幂等。Root通过实际MEM反馈规划与ProjectFeedbackHandler提交UND，未跨表改项目。当前Root预览不写库，确认后才记录用户意图/实际修订，重复提交同一修订；事件ID、原始观察、草稿阶段保留。目录名/作用域/epochs变化拒绝旧token，项目反馈不创建EXE运行。反馈来源以结构化确认含义可查，关联任务只提示待复核，未宣称已经重评估。

原始SQLCipher测试覆盖三段known时间、数据库实际关闭重开、旧producer重放保留人工边界、取消发生在最终写门时无SQL提交、历史反馈撤回清旧修订而不删原观察、新明确反馈重确认、被擦除历史区间保持未知不恢复原归属，以及R1仅RAM与关闭后拒绝。RET实际Hybrid/ContextBuilder拒绝当前旧包；显式过去截点及期间枚举按当时归属选择。RPT实际ReportEngine旧知识截点仍有1条、新截点原项目0条，不改旧底稿。

本轮受影响模块与消费者普通测试{passed}次执行通过（含example中复用的同一测试，不计作独立场景），ignored未计运行；严格Clippy通过。此前全工作区414次普通执行通过作为回归基线，后续新增界面/提供方以本轮具体日志为准。语义、时钟、许可是明确编写的契约真值；真实数据层/文件层/协议使用真实适配器，不作为自然模型质量或用户现场数据。

6项最新原生检查通过：4项原生详情/来源/IPC回归，加实际项目选择→预览时原记录不变→确认更新同一事件并可查结构化来源，以及取消第二项目预览不改当前值。真实宿主产生并独立回读DOCX；明确演示许可/时钟/草稿，不是默认生产启动器，Agent/采集未启用。截图已查看，源SHA与宿主SHA归档于[evidence-progress/project-review](evidence-progress/project-review)。首次输出目录不可重复创建、R1导入通道、历史查询双known截点不一致的失败及修复后结果均保留。

正式Root仍须为新反馈来源安装实际POL许可、LIF期限登记与各参与者清理端口；目前不能将本测试宿主视为系统就绪。身份自动匹配失败仍在IDN-003，无质量门降低。MVP Goal保持active。
''',encoding='utf8')
print(json.dumps({'UIW-003':'in_progress','project_feedback_native_checks':6,'changed_module_test_executions':passed,'MVP':'incomplete'}))

"""Archive read-only UIW-003 progress without accepting missing feedback."""
import hashlib
import json
import re
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]
def clean(name):return '\n'.join(l for l in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n'
tests=clean('event-detail-final-tests.log');lint=clean('event-detail-final-clippy.log');provider=clean('event-detail-provider-ports-final.log')
assert 'EVENT_DETAIL actual_sqlcipher=true' in tests and '1 passed; 0 failed' in provider and 'Finished' in lint
assert all('test result: FAILED' not in s and '\nerror:' not in s and 'error[' not in s for s in [tests,lint,provider])
reports={name:json.loads((ROOT/'artifacts/desktop'/f'{name}.json').read_text(encoding='utf8')) for name in ['events-browser','events-native','calendar-browser','shell-browser']}
assert [len(reports[n]['checks']) for n in reports]==[5,4,8,7]
assert all(c['passed'] for r in reports.values() for c in r['checks'])
native=reports['events-native'];assert hashlib.sha256((ROOT/native['binary_file']).read_bytes()).hexdigest()==native['binary_sha256']
out=ROOT/'evals/modules/UIW/evidence-progress';out.mkdir(parents=True,exist_ok=True)
for name,body in [('detail-module-tests.log',tests),('detail-clippy.log',lint),('detail-owner-ports.log',provider),('failed-mixed-origin-contract.log',clean('event-detail-tests-second.log'))]:(out/name).write_text(body,encoding='utf8')
for name,report in reports.items():(out/f'{name}.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
for name in ['events-native-source.png','events-native-reader.png','events-browser-screen.png']:(out/name).write_bytes((ROOT/'artifacts/desktop'/name).read_bytes())
paths=[ROOT/p for p in ['crates/app-runtime/src/event_details.rs','crates/app-runtime/src/desktop_adapter.rs','crates/app-runtime/examples/timeline-desktop.rs','crates/app-runtime/tests/cases/event_details.rs','crates/identity/src/revisions.rs','crates/tasks/src/upsert.rs','crates/tasks/tests/cases/identity_feedback.rs','apps/windows/src/main.tsx','apps/windows/src/bridge.ts','apps/windows/src-tauri/src/lib.rs','apps/windows/src-tauri/tauri.conf.json']]+[p for folder in ['events','evidence'] for p in (ROOT/f'apps/windows/src/features/{folder}').rglob('*') if p.is_file()]
(out/'detail-source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
(ROOT/'evals/modules/UIW/event-details-progress.md').write_text('''# UIW-003 只读详情与来源查看进展

2026-11-14，Codex实施/自审。当前V1/V2的只读模块/消费者路径已验证；V3就地反馈、默认完整Root和UIW-007全局即时失效仍缺，UIW-003保持in_progress，不提交完成交付记录。[接口](../../../specs/desktop-ui/event-details.md)。

实际SQLCipher/ING/UND/Root测试：语音、屏幕、文档、双独立文档四类事件；实际生成有效WAV/PNG字节，转写/OCR/事件语义是编写的契约真值。未凭此声称自然声学/视觉质量或异构声画自动归并。原件过期仍保留合法文字，伪造/过期/撤权媒体句柄拒绝；稳定语义版本忽略每次生成的句柄ID。IDN与TSK新增只读端口在实际身份纠正/任务消费者中另测，未用目录姓名补出说话人。

5项浏览器受控数据交互通过：到期音频无假回听、截图放大、文档原文注入只显示文本、独立来源与错误媒体修订拒绝、复核失败清空正文/媒体。4项真实原生WebView2检查通过：真实EXE新建/回读DOCX的保存事件及完整解析段落；来源抽屉不显示不存在音轨/截图；未知ID/额外路径拒绝；刷新保留事件ID。测试宿主仍标明演示时钟/草稿，不是生产采集或默认启动器。

原生DOCX实际截图已检查；初始仅显示事件引用的标题段，改为查看获准文档的实际解析段落。首轮测试也误将Markdown的1200\\.50原始转义与渲染后1200.50直接比较，改为明确选择DOCX验证正文，没有篡改存储源文。源引文仍按实际字节/段落展示。首次异构引用违反UND单事件origin约束的失败保留；多来源契约改用两份真实独立文档，不放宽来源证明规则。后续异构关联须使用明确的线程/上下文关系。

原有8项日历/阅读位置、7项壳浏览器回归通过；返回对话后重新从Core核验详情，测试等候该实际异步响应再检查原选中事件与位置。Rust Root/UIW/IDN/TSK共72项普通测试通过，另1项新增提供方读取回归通过，ignored未计执行；严格Clippy通过，Web生产构建通过。原始报告/截图/源SHA见[evidence-progress](evidence-progress)。完整生产Root、媒体即时撤权推送、就地身份/项目修正与冲突显示仍待继续实现，不能以本次只读交付宣称MVP完成。
''',encoding='utf8')
print(json.dumps({'UIW-003':'in_progress','browser_checks':5,'native_checks':4,'calendar_regression':8,'shell_regression':7,'MVP':'incomplete'}))

"""Archive real chat integration separately from authored UI/codec fixtures."""
from pathlib import Path
import hashlib
import json
import re

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/UIW/evidence-progress/read-only-chat'


def clean(name):
    return '\n'.join(line for line in (ROOT / '.local' / name).read_text(encoding='utf8', errors='replace').splitlines() if 'LNK4099' not in line and 'linker stdout:' not in line) + '\n'


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


logs = {name: clean(name) for name in [
    'chat-final-module-tests.log', 'chat-sequential-module-tests.log',
    'chat-diagnostics-final-tests.log', 'chat-final-clippy.log',
    'context-gateway-actual-codex.log', 'chat-async-actual-codex.log',
    'chat-browser-regression.log', 'chat-calendar-regression.log',
    'chat-events-regression.log', 'chat-native-tests.log',
    'chat-native-tests-second.log', 'chat-native-final-tests.log',
]}
for name, body in logs.items():
    if name == 'chat-native-tests.log':
        assert 'assert(browser)' in body  # first debug startup observation timed out
        continue
    assert 'test result: FAILED' not in body and '\nerror:' not in body and 'error[' not in body, name
assert 'Finished' in logs['chat-final-clippy.log']
assert 'CONTEXT_ACTUAL_CODEX' in logs['context-gateway-actual-codex.log']
assert 'CHAT_ACTUAL_CODEX' in logs['chat-async-actual-codex.log']
assert 'expired_scope_swept=true' in logs['chat-diagnostics-final-tests.log']
assert 'CHAT_CANCEL actual_lif_gate=true deny_before_join=true' in logs['chat-diagnostics-final-tests.log']

native = json.loads((ROOT / 'artifacts/desktop/chat-native.json').read_text(encoding='utf8'))
browser = json.loads((ROOT / 'artifacts/desktop/chat-browser.json').read_text(encoding='utf8'))
assert len(native['checks']) == 4 and all(c['passed'] for c in native['checks'])
assert len(browser['checks']) == 7 and all(c['passed'] for c in browser['checks'])
assert sha(ROOT / native['binary_file']) == native['binary_sha256']
assert sha(ROOT / 'target/debug/examples/timeline-desktop.exe') == native['binary_sha256'], 'native result must match the final build'
executions = {name: sum(map(int, re.findall(r'test result: ok\. (\d+) passed;', body))) for name, body in logs.items() if 'module-tests' in name or name == 'chat-diagnostics-final-tests.log'}
metrics = {
    'test_executions': executions,
    'test_executions_are_repeated_not_distinct_cases': True,
    'parallel_sqlcipher_virtual_lock_warnings': logs['chat-final-module-tests.log'].count('VirtualLock() returned 0'),
    'serial_sqlcipher_virtual_lock_warnings': logs['chat-sequential-module-tests.log'].count('VirtualLock() returned 0'),
    'status_read_p95_ns': list(map(int, re.findall(r'status_p95_ns=(\d+)', logs['chat-diagnostics-final-tests.log']))),
    'status_benchmark_scope': '1000 actual service reads during an explicitly blocked byte-counter fixture; not model or whole-device latency',
    'native_checks': 4, 'browser_checks': 7,
    'debug_native_startup_ms': native['debug_fixture_startup_ms'],
    'startup_is_release_readiness_pass': False,
    'MVP_complete': False,
}
OUT.mkdir(parents=True, exist_ok=True)
for name, body in logs.items():
    (OUT / name).write_text(body, encoding='utf8')
for source in ['artifacts/execution/context-question.json', 'artifacts/execution/async-chat-question.json', 'artifacts/desktop/chat-native.json', 'artifacts/desktop/chat-browser.json']:
    value = json.loads((ROOT / source).read_text(encoding='utf8'))
    (OUT / Path(source).name).write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n', encoding='utf8')
for name in ['chat-native-pending.png', 'chat-native-answer.png', 'chat-browser-answer.png']:
    (OUT / name).write_bytes((ROOT / 'artifacts/desktop' / name).read_bytes())
paths = [
    'Cargo.toml', 'Cargo.lock', 'crates/app-runtime/Cargo.toml',
    'crates/app-runtime/src/chat.rs', 'crates/app-runtime/src/codex_dispatch.rs',
    'crates/app-runtime/src/desktop_adapter.rs', 'crates/app-runtime/tests/cases/context_egress.rs',
    'crates/app-runtime/tests/artifact_handoff.rs', 'crates/app-runtime/examples/timeline-desktop.rs',
    'crates/lifecycle/src/temporary_scope.rs', 'crates/retrieval/src/context_builder.rs',
    'crates/model-gateway/src/egress.rs', 'crates/model-gateway/src/token_meter.rs',
    'apps/windows/src-tauri/src/lib.rs', 'apps/windows/src/bridge.ts', 'apps/windows/src/main.tsx',
    'apps/windows/src/features/chat/ChatPane.tsx', 'apps/windows/src/features/chat/chat.css',
    'evals/modules/UIW/chat-browser.cjs', 'evals/modules/UIW/chat-native.cjs',
    'specs/desktop-ui/read-only-chat.md', 'specs/desktop-ui/ipc-allowlist.json',
    'workers/execution/bridge.py', 'workers/execution/codex_appserver.py',
]
(OUT / 'source-sha256.json').write_text(json.dumps({name: sha(ROOT / name) for name in paths}, indent=2) + '\n', encoding='utf8')
(OUT / 'metrics.json').write_text(json.dumps(metrics, ensure_ascii=False, indent=2) + '\n', encoding='utf8')
(ROOT / 'evals/modules/UIW/read-only-chat-progress.md').write_text(f'''# UIW-004 只读对话进展

2026-11-14，Codex实施/自审。UIW-004保持in_progress，MVP Goal保持active。已完成真实上下文外发绑定、异步只读对话、可选事件引用及来源查看；完整导入UI、同一问题关联范围调整、多轮澄清后准备、默认生产Root与全局即时失效仍待实施。

真实RET ContextHandle向本机Codex提供原问题、事实/任务/事件阶段、术语/偏好、冲突和缺口，所有来源逐条经过实际POL/MDL预算网关。整帧摘要与操作绑定阻止移除依赖后借问题权限外发C1、篡改正文、串操作、减少预算或使用已变更术语。负例额外断言本地桥启动计数为0，避免将伪描述符导致的驱动拒绝误当发送前拒绝。字节计数器仅用于协议/故障夹具，不作为真实分词或模型质量。

公开虚构项目“收口”定义经实际本地Qwen词表、真实Codex 0.169.0配置和外部OpenAI模型回答；一条问题重复执行是同一个质量场景。直接上下文调用及异步Root均实跑通过，任务/执行/工作事件与ING/MEM/RET业务表计数前后不变。Root异步接收约0.9ms的早期实测单独保存，不作整机上限。原生最终二进制SHA与源码SHA已归档，4项真实WebView2检查通过：空引用提交、推理中切换页面、实际回答与结构化确认依据、清除后实际临时范围关闭。源/许可/时钟为明确编写的公开夹具；模型、SQLCipher、ING/RET/LIF、协议和本机代理使用真实实现，未把此宿主当默认生产启动器。

Root限制32消息/2在途，实际LIF先invalidate拒读，再取消并等工作线程结束，最后close取得ING/RET回执。被阻塞计数器期间1000次实际状态读取的p95原始值为{metrics['status_read_p95_ns']}ns；这是服务读门基准，不是推理/整机性能。过期无打开视图的消息在Root sweep调用后实际关闭。默认定时接线仍缺，不声称自动物理清理已完成。

广回归执行次数为{executions}。两轮98次是相同用例重复验证，最终Root回归也包含example复用，不累计成不同覆盖场景；ignored未当普通运行。严格Clippy通过。7项浏览器协议检查、日历8项和来源抽屉5项回归通过，浏览器夹具不冒充模型/原生验证。原生首轮45秒等待不足已保留失败；调试版最终启动{metrics['debug_native_startup_ms']}ms，包含完整本地权重校验，未把延长测试观察时间当性能修复或发布就绪。既有Release权重校验基准另有记录，不混为本轮原生启动指标。

并行广回归出现{metrics['parallel_sqlcipher_virtual_lock_warnings']}条SQLCipher VirtualLock告警，同一用例串行重跑{metrics['serial_sqlcipher_virtual_lock_warnings']}条且通过。此对照支持并发资源压力的解释，尚未证明任何负载下都可锁定内存页；不影响已独立验证的磁盘加密结论，也不宣称该问题已修复。原始告警未过滤。

实现契约见[只读对话接口](../../../specs/desktop-ui/read-only-chat.md)，原始日志、输出、截图、设备/源码证据见[evidence-progress/read-only-chat](evidence-progress/read-only-chat)。物理手机/自然长期试用仍未替代，IDN质量未过仍保留失败。
''', encoding='utf8')
print(json.dumps({'UIW-004': 'in_progress', **metrics}, ensure_ascii=False))

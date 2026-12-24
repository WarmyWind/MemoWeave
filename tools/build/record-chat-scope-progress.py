"""Preserve query-only scope overrides and native two-project evidence."""
from pathlib import Path
import hashlib
import json
import re

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/UIW/evidence-progress/question-scope'


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def log(name):
    return '\n'.join(s for s in (ROOT / '.local' / name).read_text(encoding='utf8', errors='replace').splitlines() if 'LNK4099' not in s and 'linker stdout:' not in s) + '\n'


tests = log('chat-scope-module-tests.log')
lint = log('chat-scope-clippy-first.log')
browser_log = log('chat-scope-browser-final.log')
native_log = log('chat-scope-native-final-tests.log')
build = log('chat-scope-native-final-build.log')
assert 'CHAT_SCOPE same_message=true same_r1_run=true query_revisions=3' in tests
for body in [tests, lint, browser_log, native_log, build]:
    assert 'test result: FAILED' not in body and 'error[' not in body and '\nerror:' not in body
assert 'Finished' in lint and 'Finished' in build
native = json.loads((ROOT / 'artifacts/desktop/chat-scope-native.json').read_text(encoding='utf8'))
browser = json.loads((ROOT / 'artifacts/desktop/chat-browser.json').read_text(encoding='utf8'))
assert len(native['checks']) == 5 and all(c['passed'] for c in native['checks'])
assert len(browser['checks']) == 9 and all(c['passed'] for c in browser['checks'])
assert sha(ROOT / native['binary_file']) == native['binary_sha256'] == sha(ROOT / 'target/debug/examples/timeline-desktop.exe')
assert '核对所有差异' in native['answer_text'] and '打包送审资料' in native['scoped_answer_text']
assert '核对所有差异' not in native['scoped_answer_text']
executions = sum(map(int, re.findall(r'test result: ok\. (\d+) passed;', tests)))
OUT.mkdir(parents=True, exist_ok=True)
for name, body in [('module-tests.log', tests), ('clippy.log', lint), ('browser.log', browser_log), ('native.log', native_log), ('native-build.log', build),
                   ('initial-incomplete-format-request.log', log('chat-scope-tests-first.log')), ('initial-browser-fixture-wait.log', log('chat-scope-browser-first.log'))]:
    (OUT / name).write_text(body, encoding='utf8')
for name, value in [('native.json', native), ('browser.json', browser)]:
    (OUT / name).write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n', encoding='utf8')
for name in ['chat-scope-native-answer-initial.png', 'chat-scope-native-answer-selected.png', 'chat-browser-scope.png']:
    (OUT / name).write_bytes((ROOT / 'artifacts/desktop' / name).read_bytes())
paths = [
    'crates/retrieval/src/context_builder.rs', 'crates/app-runtime/src/chat.rs',
    'crates/app-runtime/src/codex_dispatch.rs', 'crates/app-runtime/src/desktop_adapter.rs',
    'crates/app-runtime/tests/cases/context_egress.rs', 'crates/app-runtime/examples/timeline-desktop.rs',
    'apps/windows/src-tauri/src/lib.rs', 'apps/windows/src/bridge.ts',
    'apps/windows/src/features/chat/ChatPane.tsx', 'apps/windows/src/features/chat/ScopeAdjust.tsx',
    'apps/windows/src/features/chat/chat.css', 'evals/modules/UIW/chat-browser.cjs',
    'evals/modules/UIW/chat-scope-native.cjs', 'specs/desktop-ui/read-only-chat.md',
    'specs/desktop-ui/ipc-allowlist.json',
]
(OUT / 'source-sha256.json').write_text(json.dumps({p: sha(ROOT / p) for p in paths}, indent=2) + '\n', encoding='utf8')
(ROOT / 'evals/modules/UIW/question-scope-progress.md').write_text(f'''# UIW-004 本次问题的关联范围

2026-11-14，Codex实施/自审；UIW-004保持in_progress。接续[只读对话阶段](read-only-chat-progress.md)，完成本次问题选择其他项目或仅问题/通用背景的真实接线。导入UI、多轮澄清后的准备、生产Root、即时全局失效仍待继续。

RET提供override_project_scope，验证实际MEM项目并递增同一query_id版本，清除前台隐含项目/任务/对象；没有改UND事件或MEM历史归属。Root保留原始问题、引用和同一R1 RunId，替换回答与ContextHandle，新模型操作重新走POL/预算网关。未知项目、旧消息版本、关闭范围和仍在执行的消息拒绝；不会把范围调整变成第二条提问或执行任务。作用域名称从真实MEM目录读取。

实际SQLCipher/ING/RET/LIF测试连续三次选择，同消息、同临时运行、不同查询版本，原工作事件token与业务表计数前后不变。模型权限不足的契约分支明确失败，桥启动计数为0，不拿它充当成功回答。Root、桌面IPC和RET本轮{executions}次普通测试执行通过，含example复用，ignored未计；严格Clippy通过。首次交付夹具只传一种格式但声明两种的失败已保留并修复输入。

9项浏览器协议验证通过，包含两种刻意延迟的竞态：旧版本回答在重新选择后才到达，不渲染；新版本读取先于重新查询的接收回执，不把前端版本错误推进两次。初次浏览器等待只匹配“核验”而命中新消息占位文字的测试错误已修正，最终等待确切拒绝提示。原未提交草稿、消息ID和个数保留，移除可选事件引用仍可发送。

原生最终二进制5项检查通过，真实WebView2、实际本地Qwen词表、真实Codex代理与真实POL/预算网关。明确编写两个虚构项目对“收口”的定义：初始范围回答“核对所有差异，不表示已提交”，改选乙项目后，同一条消息回答“打包送审资料，不表示已验收”，新回答未混入旧定义。人工查看本机截图与完整输出，未以模型自评计分。这是两条结构化记忆的受控语义场景，不是自然工作语料质量或跨项目大样本准确率。

调试宿主完整启动{native['debug_fixture_startup_ms']}ms，包含本地权重完整性校验；不作发布启动性能通过。Agent使用当前配置的外部OpenAI模型，其他计量/检索在本地，不宣称全离线。原生输出、源码与二进制SHA、普通回归和失败记录见[evidence-progress/question-scope](evidence-progress/question-scope)。MVP仍未完成，Goal保持active。
''', encoding='utf8')
print(json.dumps({'UIW-004': 'in_progress', 'ordinary_test_executions': executions, 'native_checks': 5, 'browser_checks': 9, 'MVP_complete': False}))

"""Freeze real public-spec drafts and native delayed-reply/privacy checks."""
from pathlib import Path
import hashlib
import json

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/AGT/evidence-progress/public-drafts'


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def clean(path):
    raw = path.read_bytes()
    body = raw.decode('utf-16' if raw[:2] in (b'\xff\xfe', b'\xfe\xff') else 'utf8')
    return '\n'.join(line for line in body.splitlines() if not any(
        marker in line for marker in ('LNK4099', 'libopenssl_sys', 'sqlcipher_mlock', 'linker stdout:'))) + '\n'


def main():
    native_path = ROOT / 'artifacts/desktop/pi-docx-native.json'
    native = json.loads(native_path.read_text(encoding='utf8'))
    public = json.loads((ROOT / 'artifacts/agent/pi-public-drafts.json').read_text(encoding='utf8'))
    native_log = ROOT / '.local/1115-pi-docx-native.log'
    assert len(native['checks']) == 10 and all(c['passed'] for c in native['checks'])
    assert native['actual_DOCX_paragraph_readback'] and native['actual_new_files'] == 4 and not native['page_errors']
    assert all('PASS ' + c['name'] in clean(native_log) for c in native['checks'])
    assert native_path.stat().st_mtime_ns >= native_log.stat().st_mtime_ns - 2_000_000_000
    assert sha(ROOT / native['binary_file']) == native['binary_sha256']
    assert public['actual_saved_documents'] == 6 and len(public['cases']) == 3
    OUT.mkdir(parents=True, exist_ok=True)
    for index, case in enumerate(public['cases']):
        for extension, key in [('md', 'markdown'), ('docx', 'docx')]:
            name = f'spec-{index}.{extension}'
            path = ROOT / 'artifacts/agent/public-drafts' / name
            assert sha(path) == case[key]['sha256']
            (OUT / name).write_bytes(path.read_bytes())
    logs = {
        'native-files.log': ('.local/1115-pi-docx-files-tests.log', ['test result: ok. 3 passed;']),
        'actual-root.log': ('.local/1115-default-pi-actual.log', ['test result: ok. 4 passed;']),
        'native.log': ('.local/1115-pi-docx-native.log', ['PASS ' + c['name'] for c in native['checks']]),
        'clippy.log': ('.local/1115-pi-docx-clippy.log', ['Finished `dev` profile']),
        'frontend-build.log': ('.local/1115-pi-docx-ui-build.log', ['built in']),
        'native-build.log': ('.local/1115-pi-docx-native-build.log', ['Finished `dev` profile']),
    }
    for name, (source, markers) in logs.items():
        text = clean(ROOT / source)
        assert all(marker in text for marker in markers), source
        (OUT / name).write_text(text, encoding='utf8')
    for name, value in [('native.json', native), ('public-drafts.json', public)]:
        (OUT / name).write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n', encoding='utf8')
    for name in ['pi-docx-pending.png', 'pi-docx-saved.png']:
        (OUT / name).write_bytes((ROOT / 'artifacts/desktop' / name).read_bytes())
    failure = ROOT / '.local/1115-pi-docx-instrumentation-failure.json'
    if failure.exists():
        (OUT / failure.name).write_bytes(failure.read_bytes())
    paths = ['crates/app-runtime/src/pi_files.rs', 'crates/app-runtime/src/desktop_pi.rs',
             'crates/app-runtime/tests/desktop_pi.rs', 'crates/desktop-api/src/lib.rs',
             'apps/windows/src/bridge.ts', 'apps/windows/src/main.tsx',
             'apps/windows/src/features/chat/BuiltinChatPane.tsx',
             'apps/windows/src/features/chat/ConversationPane.tsx',
             'apps/windows/src/features/chat/BuiltinToolApproval.tsx',
             'evals/modules/UIW/pi-docx-native.cjs']
    (OUT / 'source-sha256.json').write_text(json.dumps({p: sha(ROOT / p) for p in paths}, indent=2) + '\n', encoding='utf8')
    metrics = {'accepted': [], 'rust_file_tests': 3, 'rust_root_tests': 4, 'native_checks': 10,
               'public_drafts': 6, 'native': native['metrics'],
               'session_cold_tasks_ms': [c['cold_session_task_ms'] for c in public['cases']],
               'session_warm_tasks_ms': [c['warm_session_task_ms'] for c in public['cases']],
               'model_cold_start_or_p95_measured': False,
               'full_draft_quality_or_browser_tools_complete': False, 'MVP_complete': False}
    (OUT / 'metrics.json').write_text(json.dumps(metrics, indent=2) + '\n', encoding='utf8')
    for module, ids in {'AGT': ['AGT-004', 'AGT-006'], 'UIW': ['UIW-012', 'UIW-013']}.items():
        path = ROOT / f'docs/任务卡/_data/{module}.json'
        cards = json.loads(path.read_text(encoding='utf8'))
        for card in cards:
            if card['id'] in ids:
                card['status'] = 'in_progress'
        path.write_text(json.dumps(cards, ensure_ascii=False, indent=2) + '\n', encoding='utf8')
        for cid in ids:
            receipt = ROOT / f'docs/交付记录/{cid}/交付记录.md'
            receipt.parent.mkdir(parents=True, exist_ok=True)
            old = receipt.read_text(encoding='utf8') if receipt.exists() else f'# {cid} 实施增量\n\n进行中，未接受整卡。\n'
            if '公开规格初稿与乱序回执' not in old:
                receipt.write_text(old + '''
## 2026-11-15 公开规格初稿与乱序回执

新增write_docx，与Markdown共用已验证输出目录及批准门。首行标题、其余逐行段落，纯本地确定性DOCX渲染；真实保存后独立ZIP/XML回读，不加载模板、宏或外部关系。

3项实际NTFS文件测试、4项实际Root测试、10项真实WebView2检查、严格Clippy及前后端构建通过。三份MIT公开PowerToys规格经原生导入、实际RET和本地Pi/Qwen生成3份Markdown及3份DOCX，核对真实引用、实际文件与SHA。初稿含局部检索片段，完整事实正确性尚未验收，不能作为业务工作完成证明。

Core线性化快照修订及前端会话/请求代次拒绝旧回执。真实IPC回执被延迟后，不能改回旧档位、带回撤权前回答或复活已换会话；模型配置改变也清除空闲旧回答。首轮注入因Tauri invoke不可写未生效而超时，已保留失败；随后在传输层延迟真实回执通过，不伪造Core结果。

[冻结指标](../../../evals/modules/AGT/evidence-progress/public-drafts/metrics.json)、[公开初稿与输入](../../../evals/modules/AGT/evidence-progress/public-drafts/public-drafts.json)、[范围规范](../../../specs/agent/pi-public-drafts.md)。每组一次会话冷/热任务耗时分别记录，不是模型冷启动或p95。电脑/浏览器工具、完整资料补充/处理中选择、技能、会话冷恢复仍未完成，整卡保持进行中。
''', encoding='utf8')
    print(json.dumps(metrics))


if __name__ == '__main__':
    main()

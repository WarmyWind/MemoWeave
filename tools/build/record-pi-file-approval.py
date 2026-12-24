"""Freeze the real Pi/native Markdown approval increment, not unfinished cards."""
from pathlib import Path
import hashlib
import json

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/AGT/evidence-progress/file-approval'


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def clean(path):
    body = path.read_bytes()
    text = body.decode('utf-16' if body[:2] in (b'\xff\xfe', b'\xfe\xff') else 'utf8')
    return '\n'.join(line for line in text.splitlines() if not any(
        word in line for word in ('LNK4099', 'libopenssl_sys', 'sqlcipher_mlock', 'linker stdout:'))) + '\n'


def main():
    native_path = ROOT / 'artifacts/desktop/pi-file-approval-native.json'
    native = json.loads(native_path.read_text(encoding='utf8'))
    actual = json.loads((ROOT / 'artifacts/agent/default-pi-files.json').read_text(encoding='utf8'))
    native_log = ROOT / '.local/1115-pi-approval-native.log'
    assert len(native['checks']) == 6 and all(c['passed'] for c in native['checks'])
    assert not native['page_errors'] and native['actual_new_files'] == 3
    assert all('PASS ' + c['name'] in clean(native_log) for c in native['checks'])
    assert native_path.stat().st_mtime_ns >= native_log.stat().st_mtime_ns - 2_000_000_000
    assert sha(ROOT / native['binary_file']) == native['binary_sha256']
    assert actual['actual_native_NTFS_outputs'] == 3 and actual['request_before_approval_files'] == 0
    assert actual['denied_added_files'] == actual['long_term_sources'] == actual['memory_grants'] == 0
    assert actual['foreign_session_rejected'] and actual['replayed_approval_rejected']
    logs = {
        'broker.log': ('.local/1115-pi-approval-broker-tests.log', ['test result: ok. 5 passed;', 'test result: ok. 1 passed;']),
        'native-files.log': ('.local/1115-pi-files-tests.log', ['test result: ok. 2 passed;']),
        'actual-root.log': ('.local/1115-default-pi-actual.log', ['test result: ok. 3 passed;']),
        'native.log': ('.local/1115-pi-approval-native.log', ['PASS ' + c['name'] for c in native['checks']]),
        'clippy.log': ('.local/1115-pi-approval-clippy.log', ['Finished `dev` profile']),
        'frontend-build.log': ('.local/1115-pi-approval-ui-build.log', ['built in']),
        'native-build.log': ('.local/1115-pi-approval-native-build.log', ['Finished `dev` profile']),
    }
    OUT.mkdir(parents=True, exist_ok=True)
    for name, (source, markers) in logs.items():
        body = clean(ROOT / source)
        assert all(marker in body for marker in markers), source
        (OUT / name).write_text(body, encoding='utf8')
    for name, value in [('native.json', native), ('actual-root.json', actual)]:
        (OUT / name).write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n', encoding='utf8')
    for name in ['pi-file-approval-pending.png', 'pi-file-approval-saved.png']:
        (OUT / name).write_bytes((ROOT / 'artifacts/desktop' / name).read_bytes())
    paths = [
        'crates/agent-host/src/lib.rs', 'crates/agent-host/src/pi_process.rs',
        'crates/agent-host/tests/broker.rs', 'crates/app-runtime/src/pi_files.rs',
        'crates/app-runtime/src/desktop_pi.rs', 'crates/app-runtime/src/desktop_root.rs',
        'crates/app-runtime/tests/desktop_pi.rs', 'crates/desktop-api/src/lib.rs',
        'apps/windows/src/bridge.ts', 'apps/windows/src/features/chat/BuiltinChatPane.tsx',
        'apps/windows/src/features/chat/BuiltinToolApproval.tsx',
        'apps/windows/src/features/chat/chat.css', 'evals/modules/UIW/pi-file-approval-native.cjs',
        'specs/desktop-ui/ipc-allowlist.json',
    ]
    (OUT / 'source-sha256.json').write_text(json.dumps({p: sha(ROOT / p) for p in paths}, indent=2) + '\n', encoding='utf8')
    metrics = {'accepted': [], 'rust_tests': 11, 'actual_native_checks': 6,
               'actual_root': actual, 'native': native['metrics'],
               'DOCX_complete': False, 'external_agent_modes_complete': False, 'MVP_complete': False}
    (OUT / 'metrics.json').write_text(json.dumps(metrics, indent=2) + '\n', encoding='utf8')
    for module, ids in {'AGT': ['AGT-003', 'AGT-004'], 'POL': ['POL-006'], 'UIW': ['UIW-012']}.items():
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
            if '本机新文件与真实批准' not in old:
                receipt.write_text(old + '''
## 2026-11-15 本机新文件与真实批准

默认Root/Pi/本地Qwen已接入write_markdown及实际批准/拒绝界面。批准绑定会话、工具、参数摘要、当前授权与单次票据；完整文件内容和实际文件名可核对。三档均只操作Core固定的本会话导出范围，使用EXE固定NTFS目录、禁止覆盖及独立回读。保存副本不创建长期来源或业务完成证明。显式导出的副本在会话关闭后仍由用户保留。

11项Rust检查、6项实际WebView2检查、严格Clippy及前后端构建通过。实际批准生成3份经回读与SHA核对的文件；批准前、拒绝、取消及记忆撤权均无额外文件。异会话/重放票据、过期、目录越界、同名覆盖、重解析目录与提交前撤权已覆盖。取消待批准单次测量约90ms，不代表p95。

[冻结证据](../../../evals/modules/AGT/evidence-progress/file-approval/metrics.json)、[原生记录](../../../evals/modules/AGT/evidence-progress/file-approval/native.json)、[输出规范](../../../specs/agent/pi-file-approval.md)。尚缺DOCX、电脑/浏览器基础工具和外部Agent三档执行，相关卡保持进行中。
''', encoding='utf8')
    print(json.dumps({'accepted': [], 'rust_tests': 11, 'native_checks': 6}))


if __name__ == '__main__':
    main()

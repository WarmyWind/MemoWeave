"""Freeze real installed-Agent discovery without accepting selection/execution cards."""
from pathlib import Path
import hashlib
import json

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/MDL/evidence-progress/agent-discovery'


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def clean(path):
    body = path.read_bytes()
    text = body.decode('utf-16' if body[:2] in (b'\xff\xfe', b'\xfe\xff') else 'utf8')
    return '\n'.join(line for line in text.splitlines() if not any(
        word in line for word in ('LNK4099', 'libopenssl_sys', 'sqlcipher_mlock', 'linker stdout:'))) + '\n'


def main():
    native_path = ROOT / 'artifacts/desktop/agent-discovery-native.json'
    native = json.loads(native_path.read_text(encoding='utf8'))
    actual = json.loads((ROOT / 'artifacts/models/agent-discovery-root.json').read_text(encoding='utf8'))
    fixture = json.loads((ROOT / 'artifacts/models/agent-discovery-fixtures.json').read_text(encoding='utf8'))
    log = ROOT / '.local/1115-agent-discovery-native.log'
    assert len(native['checks']) == 5 and all(c['passed'] for c in native['checks']) and not native['page_errors']
    assert all('PASS ' + c['name'] in clean(log) for c in native['checks'])
    assert native_path.stat().st_mtime_ns >= log.stat().st_mtime_ns - 2_000_000_000
    assert sha(ROOT / native['binary_file']) == native['binary_sha256']
    assert not actual['metadata']['model_send'] and actual['memory_writes'] == actual['model_turns'] == 0
    assert fixture['tests'] == 6 and fixture['failures'] == fixture['errors'] == 0
    OUT.mkdir(parents=True, exist_ok=True)
    logs = {
        'fixture-tests.log': ('.local/1115-agent-discovery-fixtures.log', ['Ran 6 tests', '\nOK\n']),
        'mdl-tests.log': ('.local/1115-agent-discovery-mdl-tests.log', ['test result: ok. 2 passed;']),
        'root-tests.log': ('.local/1115-agent-discovery-root-tests.log', ['test result: ok. 2 passed;']),
        'native.log': ('.local/1115-agent-discovery-native.log', ['PASS ' + c['name'] for c in native['checks']]),
        'clippy.log': ('.local/1115-agent-discovery-clippy.log', ['Finished `dev` profile']),
        'frontend-build.log': ('.local/1115-agent-discovery-ui-build.log', ['built in']),
        'native-build.log': ('.local/1115-agent-discovery-native-build.log', ['Finished `dev` profile']),
    }
    for dest, (source, markers) in logs.items():
        body = clean(ROOT / source)
        assert all(marker in body for marker in markers), source
        (OUT / dest).write_text(body, encoding='utf8')
    for name, value in [('native.json', native), ('actual-root.json', actual), ('native-fixtures.json', fixture)]:
        (OUT / name).write_text(json.dumps(value, ensure_ascii=False, indent=2)+'\n', encoding='utf8')
    (OUT / 'agent-discovery-native.png').write_bytes((ROOT / 'artifacts/desktop/agent-discovery-native.png').read_bytes())
    paths = ['workers/execution/discover.py', 'workers/execution/codex_appserver.py', 'workers/execution/process_job.py',
             'crates/model-gateway/src/agent_discovery.rs', 'crates/model-gateway/src/pi_probe.rs',
             'crates/app-runtime/src/desktop_discovery.rs', 'crates/app-runtime/src/desktop_root.rs',
             'crates/app-runtime/src/desktop_root_agent.rs', 'crates/app-runtime/tests/desktop_discovery.rs',
             'crates/desktop-api/src/lib.rs', 'apps/windows/src/bridge.ts', 'apps/windows/src/main.tsx',
             'apps/windows/src/features/settings/ExternalAgentsPane.tsx',
             'evals/modules/MDL/agent_discovery.py', 'evals/modules/UIW/agent-discovery-native.cjs',
             'specs/desktop-ui/ipc-allowlist.json', 'specs/agent/external-agent-research.json']
    (OUT / 'source-sha256.json').write_text(json.dumps({p: sha(ROOT / p) for p in paths}, indent=2)+'\n', encoding='utf8')
    metrics = {'accepted': [], 'native_fixture_tests': 6, 'rust_tests': 4, 'native_checks': 5,
               'scan_ms': native['metadata']['elapsed_ms'], 'native_cancel_ms': native['metrics']['cancel_ms'],
               'root_cancel_ms': actual['cancel_ms'], 'model_turns': 0,
               'selection_persistence_or_execution_binding_complete': False, 'MVP_complete': False}
    (OUT / 'metrics.json').write_text(json.dumps(metrics, indent=2)+'\n', encoding='utf8')
    for module, ids in {'MDL': ['MDL-006'], 'UIW': ['UIW-014'], 'POL': ['POL-006']}.items():
        path = ROOT / f'docs/任务卡/_data/{module}.json'
        cards = json.loads(path.read_text(encoding='utf8'))
        for card in cards:
            if card['id'] in ids:
                card['status'] = 'in_progress'
        path.write_text(json.dumps(cards, ensure_ascii=False, indent=2)+'\n', encoding='utf8')
        for cid in ids:
            receipt = ROOT / f'docs/交付记录/{cid}/交付记录.md'
            receipt.parent.mkdir(parents=True, exist_ok=True)
            old = receipt.read_text(encoding='utf8') if receipt.exists() else f'# {cid} 实施增量\n\n进行中，未接受整卡。\n'
            if '外部代理真实元数据探测' not in old:
                receipt.write_text(old + '''
## 2026-11-15 外部代理真实元数据探测

MDL提供固定worker源码摘要、真实解释器和有界元数据探针；OPS提供显式扫描/取消；UIW设置页分列已安装、已配置、只读协议验证与执行能力。实际Codex 0.169.0由公开协议元数据确认现有openai/gpt-6.1-sol配置，没有模型turn；其他三个命令未在PATH发现。检测不读取/复制第三方auth文件，不切换Agent或改变记忆/采集授权。

6项真实原生CLI夹具、4项Rust检查、5项实际桌面检查及严格Clippy/构建通过：中文空格路径、未知版本、过量输出、版本探针超时及真实子进程退出、重复扫描、取消与冷重开。三档执行均保持禁用，因为当前外部适配器没有Core工具回调；不以提示词替代执行权限门。

[冻结指标](../../../evals/modules/MDL/evidence-progress/agent-discovery/metrics.json)、[实际探测与原生结果](../../../evals/modules/MDL/evidence-progress/agent-discovery/native.json)、[范围与后续](../../../specs/agent/external-agent-discovery.md)。候选检测不等于用户选择绑定；选择持久化、按固定程序/协议启动、外部工具执行接线尚待完成，相关卡保持进行中。
''', encoding='utf8')
    print(json.dumps(metrics))


if __name__ == '__main__':
    main()

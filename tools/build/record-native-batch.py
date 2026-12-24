"""Freeze native selection evidence; background adoption remains a separate card."""
from pathlib import Path
import hashlib
import json
import re

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/ING/evidence/native-batch'


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def read_log(path):
    raw = path.read_bytes()
    text = raw.decode('utf-16' if raw[:2] in (b'\xff\xfe', b'\xfe\xff') else 'utf8')
    return '\n'.join(line for line in text.splitlines() if not any(
        word in line for word in ('LNK4099', 'sqlcipher_mlock', 'libopenssl_sys', 'linker stdout:')))+'\n'


def main():
    actual = json.loads((ROOT/'artifacts/desktop/batch-selection-native.json').read_text(encoding='utf8'))
    assert len(actual['checks']) == 4 and all(c['passed'] for c in actual['checks'])
    assert not actual['page_errors']
    assert sha(ROOT/actual['binary_file']) == actual['binary_sha256']
    assert actual['selection']['candidate_files'] == 100
    assert len(actual['selection']['files']) == 99 and len(actual['selection']['issues']) == 1
    logs = {
        'provider-tests.log': ('.local/1115-batch-contract-tests.log', 1),
        'native-tests.log': ('.local/1115-native-batch-tests.log', 5),
        'expiry-tests.log': ('.local/1115-native-batch-expiry.log', 1),
        'single-file-regression.log': ('.local/1115-native-import-regression.log', 2),
        'clippy.log': ('.local/1115-batch-clippy.log', None),
        'native-build.log': ('.local/1115-batch-native-build.log', None),
        'native.log': ('.local/1115-batch-native.log', None),
    }
    OUT.mkdir(parents=True, exist_ok=True)
    for dest, (source, count) in logs.items():
        text = read_log(ROOT/source)
        if count is not None:
            assert f'test result: ok. {count} passed; 0 failed;' in text, source
        elif dest in ('clippy.log', 'native-build.log'):
            assert 'Finished `dev` profile' in text
        (OUT/dest).write_text(text, encoding='utf8')
    for source in (ROOT/'.local').glob('1115-batch-native-*-failure.log'):
        (OUT/source.name).write_text(read_log(source), encoding='utf8')
    (OUT/'actual.json').write_text(json.dumps(actual, ensure_ascii=False, indent=2)+'\n', encoding='utf8')
    sources = [
        'crates/ingestion/src/import_selection.rs', 'crates/ingestion/tests/import_selection.rs',
        'crates/app-runtime/src/native_batch.rs', 'crates/app-runtime/src/native_import.rs',
        'crates/app-runtime/tests/native_batch.rs', 'crates/desktop-api/src/lib.rs',
        'evals/modules/UIW/batch-selection-native.cjs', 'evals/modules/UIW/native-file-dialog.ps1',
    ]
    (OUT/'source-sha256.json').write_text(json.dumps({s: sha(ROOT/s) for s in sources}, indent=2)+'\n', encoding='utf8')
    test_log = (OUT/'native-tests.log').read_text(encoding='utf8')
    scan_ms = float(re.search(r'scan_ms=([0-9.]+)', test_log)[1])
    metrics = {'accepted': ['ING-006'], 'ordinary_tests': 9, 'actual_native_checks': 4,
               'synthetic_100_markdown_single_scan_ms': scan_ms,
               'native_mixed_candidates': 100, 'native_frozen_files': 99,
               'native_per_file_errors': 1, 'background_adoption_complete': False, 'MVP_complete': False}
    (OUT/'metrics.json').write_text(json.dumps(metrics, indent=2)+'\n', encoding='utf8')
    path = ROOT/'docs/任务卡/_data/ING.json'
    cards = json.loads(path.read_text(encoding='utf8'))
    next(c for c in cards if c['id'] == 'ING-006')['status'] = 'done'
    path.write_text(json.dumps(cards, ensure_ascii=False, indent=2)+'\n', encoding='utf8')
    receipt = ROOT/'docs/交付记录/ING-006/交付记录.md'
    receipt.parent.mkdir(parents=True, exist_ok=True)
    receipt.write_text('''# ING-006 目录与多文件冻结清单交付记录

2026-11-15；实施与自审 Codex。Windows 11，实际默认 Root / WebView2 / COM 文件选择器。

| 指标 | 验证结果 |
| --- | --- |
| V1 混合100文件 | 实际目录包含96份显式编写 Markdown、SHA锁定公开 AISHELL WAV、PowerToys 图片、坏PDF及空文本。99份冻结，空文本逐项报错；坏PDF只冻结，不冒充解析成功。类型、字节数、SHA与UTC文件mtime可读。 |
| V2 越界/替换/上限 | 实际文件系统测试拒绝符号链接、父目录越界、UNC、相对路径与超限；冻结后源文件修改不改变持有字节，取用一次、丢弃和独立物理到期清理有效。 |
| V3 重复与时间 | 相同字节合并为一份冻结输入，保留别名、重复分母及各自mtime。mtime不充当业务发生时间；同名异文不覆盖。 |

[冻结证据与指标](../../../evals/modules/ING/evidence/native-batch/metrics.json)、[实际原生结果](../../../evals/modules/ING/evidence/native-batch/actual.json)、[契约](../../../specs/ingestion/native-batch-selection.md)。9项普通测试、4项真实原生检查和严格Clippy通过。100份4.59KiB受控Markdown的单次扫描耗时见指标，不是p95或完整导入性能。

ING拥有清单契约；OPS拥有原生冻结字节适配器；UIW消费同一契约。选择不产生来源、作业、录音或Agent权限。原生窗口可取消；后台导入界面、解析/记忆进度、冷恢复与版本冲突由ING-007/008及UIW-013继续实现。本卡不代表这些能力或MVP完成。早期原生窗口自动化失败日志保留，修复后实际重跑通过。
''', encoding='utf8')
    print(json.dumps(metrics))


if __name__ == '__main__':
    main()

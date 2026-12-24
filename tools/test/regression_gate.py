"""Consolidated zero-API engineering regression gate for MemoWeave.

Usage:
  python tools/test/regression_gate.py --quick [--json-out path.json]
  python tools/test/regression_gate.py --full  [--json-out path.json]
"""
import argparse
from datetime import datetime, timezone
import json
from pathlib import Path
import py_compile
import re
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
VENV_PYTHON = ROOT / '.venv/Scripts/python.exe'
RUN_PY = ROOT / 'tools/build/run.py'
AGENT_NODE = ROOT / '.tools/agent-node/node.exe'


def _python_exe() -> str:
    return str(VENV_PYTHON) if VENV_PYTHON.is_file() else sys.executable


def _node_exe() -> str:
    if AGENT_NODE.is_file():
        return str(AGENT_NODE)
    return 'node'


def _run_cmd(
    name: str,
    cmd: list[str],
    cwd: Path = ROOT,
    timeout: int = 600,
    require_rust_tests: bool = False,
) -> dict:
    started = time.perf_counter()
    proc = subprocess.run(
        cmd,
        cwd=str(cwd),
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        encoding='utf-8',
        errors='replace',
        timeout=timeout,
        check=False,
    )
    elapsed_ms = int((time.perf_counter() - started) * 1000)
    out = proc.stdout or ''
    lines = [ln for ln in out.splitlines() if ln.strip()]
    tail = '\n'.join(lines[-12:])
    passed = proc.returncode == 0
    rust_passed = sum(int(m.group(1)) for m in re.finditer(r'test result: ok\. (\d+) passed;', out))
    if require_rust_tests and passed and rust_passed == 0:
        passed = False
        tail += '\nERROR: Expected >0 Rust tests executed, got 0 (check test filter).'
    entry = {
        'name': name,
        'passed': passed,
        'returncode': proc.returncode,
        'duration_ms': elapsed_ms,
        'command': ' '.join(cmd),
        'tail': tail,
    }
    if require_rust_tests:
        entry['rust_tests_passed'] = rust_passed
    m_eval = re.search(
        r'EVAL50_METRICS\s+queries=(\d+)\s+answerable=(\d+)\s+unanswerable=(\d+)\s+recall_at_5=([0-9.]+)\s+mrr=([0-9.]+)\s+fp_rate=([0-9.]+)\s+p95_ms=([0-9.]+)',
        out,
    )
    if m_eval:
        entry['eval50_metrics'] = {
            'queries': int(m_eval.group(1)),
            'answerable': int(m_eval.group(2)),
            'unanswerable': int(m_eval.group(3)),
            'recall_at_5': float(m_eval.group(4)),
            'mrr': float(m_eval.group(5)),
            'fp_rate': float(m_eval.group(6)),
            'p95_ms': float(m_eval.group(7)),
        }
    return entry


def _check_py_compile() -> dict:
    started = time.perf_counter()
    files = sorted((ROOT / 'workers/execution').glob('*.py'))
    errors = []
    for f in files:
        try:
            py_compile.compile(str(f), doraise=True)
        except Exception as exc:
            errors.append(f'{f.name}: {exc}')
    elapsed_ms = int((time.perf_counter() - started) * 1000)
    return {
        'name': 'python_workers_py_compile',
        'passed': not errors,
        'returncode': 0 if not errors else 1,
        'duration_ms': elapsed_ms,
        'command': f'py_compile workers/execution/*.py ({len(files)} files)',
        'tail': f'Compiled {len(files)} files cleanly.' if not errors else '\n'.join(errors),
    }


def _check_security_and_compliance() -> dict:
    started = time.perf_counter()
    issues = []
    # 1. No bundled pi-coding-agent or hermes.exe in repo-tracked packaging/worker trees.
    for scan_dir in (ROOT / 'workers/agent', ROOT / 'packaging', ROOT / 'apps/windows/src-tauri'):
        if not scan_dir.is_dir():
            continue
        for p in scan_dir.rglob('*'):
            low = p.name.lower()
            if low == 'hermes.exe' or 'pi-coding-agent' in low:
                issues.append(f'Forbidden bundled harness artifact: {p.relative_to(ROOT)}')
    # Check workers/agent/package.json does not depend on pi-coding-agent
    agent_pkg = ROOT / 'workers/agent/package.json'
    if agent_pkg.is_file():
        txt = agent_pkg.read_text(encoding='utf-8', errors='replace')
        if 'pi-coding-agent' in txt:
            issues.append('workers/agent/package.json references forbidden pi-coding-agent')
    # 2. Updater template schema & no leaked private keys
    updater_path = ROOT / 'packaging/windows-updater.json'
    if not updater_path.is_file():
        issues.append('Missing packaging/windows-updater.json')
    else:
        try:
            u = json.loads(updater_path.read_text(encoding='utf-8-sig'))
            install_mode = u.get('plugins', {}).get('updater', {}).get('windows', {}).get('installMode')
            if install_mode != 'passive':
                issues.append(f'Expected updater windows.installMode=="passive", got {install_mode!r}')
            raw_u = updater_path.read_text(encoding='utf-8')
            if 'PRIVATE KEY' in raw_u or 'untrusted comment: minisign secret' in raw_u:
                issues.append('Private signing key leaked in packaging/windows-updater.json')
        except Exception as exc:
            issues.append(f'Invalid packaging/windows-updater.json: {exc}')
    # 3. Core ingestion schema JSON valid & AI AppControl normative contract present
    for rel in ('specs/ingestion/import-runtime.json', 'packaging/windows-workers.json'):
        p = ROOT / rel
        if not p.is_file():
            issues.append(f'Missing required schema/pin file: {rel}')
        else:
            try:
                json.loads(p.read_text(encoding='utf-8-sig'))
            except Exception as exc:
                issues.append(f'Invalid JSON in {rel}: {exc}')
    contract_doc = ROOT / 'docs/AI_APP_CONTROL_CONTRACT.md'
    if not contract_doc.is_file() or contract_doc.stat().st_size < 512:
        issues.append('Missing or empty docs/AI_APP_CONTROL_CONTRACT.md')
    # 3b. Release workflow must keep Cargo dependency resolution locked
    release_yml = ROOT / '.github/workflows/release.yml'
    if release_yml.is_file():
        rel_txt = release_yml.read_text(encoding='utf-8', errors='replace')
        for idx, ln in enumerate(rel_txt.splitlines(), 1):
            if 'cargo build --release' in ln and '--locked' not in ln:
                issues.append(f'.github/workflows/release.yml:{idx} runs cargo build --release without --locked')
    # 4. Release signing CLI syntax & deterministic component manifest check
    for rel_script in (
        'tools/release/sign_update_manifest.py',
        'tools/release/generate_release_feed.py',
    ):
        script_path = ROOT / rel_script
        if not script_path.is_file():
            issues.append(f'Missing {rel_script}')
        else:
            try:
                py_compile.compile(str(script_path), doraise=True)
            except Exception as exc:
                issues.append(f'{script_path.name} compile failed: {exc}')
    sys.path.insert(0, str(ROOT / 'tools/release'))
    try:
        import build_component_manifest as bcm
        w_dir = bcm.DEFAULT_WORKERS if (bcm.DEFAULT_WORKERS / 'files.json').is_file() else (ROOT / '.local/windows-workers-027')
        p_dir = bcm.DEFAULT_PI if (bcm.DEFAULT_PI / 'files.json').is_file() else (ROOT / '.local/windows-pi-020')
        if (w_dir / 'files.json').is_file() and (p_dir / 'files.json').is_file():
            m1 = json.dumps(bcm.build_manifest(w_dir, p_dir), sort_keys=True)
            m2 = json.dumps(bcm.build_manifest(w_dir, p_dir), sort_keys=True)
            if m1 != m2:
                issues.append('build_component_manifest output is non-deterministic')
    except Exception as exc:
        issues.append(f'build_component_manifest failed: {exc}')
    elapsed_ms = int((time.perf_counter() - started) * 1000)
    return {
        'name': 'security_and_compliance_guards',
        'passed': not issues,
        'returncode': 0 if not issues else 1,
        'duration_ms': elapsed_ms,
        'command': 'static assertions (no bundled pi-coding-agent/hermes.exe, updater schema, manifest determinism)',
        'tail': 'All security & compliance assertions passed.' if not issues else '\n'.join(issues),
    }


def _cargo_cmd(*cargo_args: str) -> list[str]:
    return [_python_exe(), str(RUN_PY), 'cargo', *cargo_args]


def _workspace_packages() -> list[str]:
    proc = subprocess.run(
        _cargo_cmd('metadata', '--locked', '--no-deps', '--format-version', '1'),
        cwd=str(ROOT),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding='utf-8',
        errors='replace',
        timeout=120,
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(f'cargo metadata failed: {proc.stderr[:400]}')
    data = json.loads(proc.stdout)
    return sorted(pkg['name'] for pkg in data.get('packages', []))


def build_plan(full: bool) -> list[tuple[str, object]]:
    py = _python_exe()
    node = _node_exe()
    test_mjs = [str(p) for p in sorted((ROOT / 'apps/windows/tests').glob('*.test.mjs'))]
    tsc_js = str(ROOT / 'apps/windows/node_modules/typescript/bin/tsc')

    steps: list[tuple[str, object]] = [
        ('python_workers_py_compile', _check_py_compile),
        ('python_workers_unittest', lambda: _run_cmd(
            'python_workers_unittest',
            [py, '-m', 'unittest', 'discover', '-s', 'workers/execution/tests', '-v'],
        )),
        ('python_release_feed_unittest', lambda: _run_cmd(
            'python_release_feed_unittest',
            [py, '-m', 'unittest', 'discover', '-s', 'tools/test', '-p', 'test_release_feed.py', '-v'],
        )),
        ('python_import_worker_gaps_unittest', lambda: _run_cmd(
            'python_import_worker_gaps_unittest',
            [py, '-m', 'unittest', 'discover', '-s', 'tools/test', '-p', 'test_import_worker_gaps.py', '-v'],
        )),
        ('cargo_lock_metadata', lambda: _run_cmd(
            'cargo_lock_metadata',
            _cargo_cmd('metadata', '--locked', '--no-deps', '--format-version', '1'),
        )),
        ('cargo_check_workspace', lambda: _run_cmd(
            'cargo_check_workspace',
            _cargo_cmd('check', '--locked', '--workspace', '--tests'),
        )),
    ]

    if full:
        for crate in _workspace_packages():
            if crate == 'memoweave-app-runtime':
                continue
            steps.append((f'rust_{crate}', lambda c=crate: _run_cmd(
                f'rust_{c}',
                _cargo_cmd('test', '--locked', '-p', c),
                require_rust_tests=True,
            )))
        for integ in ('artifact_handoff', 'phone_sync', 'work_registry', 'global_control'):
            steps.append((f'rust_app_runtime_{integ}', lambda t=integ: _run_cmd(
                f'rust_app_runtime_{t}',
                _cargo_cmd('test', '--locked', '-p', 'memoweave-app-runtime', '--test', t),
                require_rust_tests=True,
            )))
        steps.append(('rust_app_runtime_all_lib_tests', lambda: _run_cmd(
            'rust_app_runtime_all_lib_tests',
            _cargo_cmd(
                'test', '--locked', '-p', 'memoweave-app-runtime', '--lib', '--',
                '--skip', 'r33_realistic_50_query_multiturn_longdoc_neural_eval',
                '--skip', 'r69_eval_hard_adversarial_retrieval_suite',
            ),
            require_rust_tests=True,
        )))
        steps.append(('rust_kb_50_query_realistic_eval', lambda: _run_cmd(
            'rust_kb_50_query_realistic_eval',
            _cargo_cmd(
                'test', '--locked', '-p', 'memoweave-app-runtime', '--lib', '--',
                'r33_realistic_50_query_multiturn_longdoc_neural_eval', '--nocapture',
            ),
            require_rust_tests=True,
        )))
        steps.append(('rust_kb_eval_hard_adversarial', lambda: _run_cmd(
            'rust_kb_eval_hard_adversarial',
            _cargo_cmd(
                'test', '--locked', '-p', 'memoweave-app-runtime', '--lib', '--',
                'r69_eval_hard_adversarial_retrieval_suite', '--nocapture',
            ),
            require_rust_tests=True,
        )))
    else:
        steps.append(('rust_storage_new', lambda: _run_cmd(
            'rust_storage_new',
            _cargo_cmd('test', '--locked', '-p', 'memoweave-storage', '--lib', '--', 'sqlite_health'),
            require_rust_tests=True,
        )))
        steps.append(('rust_app_runtime_quick', lambda: _run_cmd(
            'rust_app_runtime_quick',
            _cargo_cmd(
                'test', '--locked', '-p', 'memoweave-app-runtime', '--lib', '--',
                'hotword_corrector', 'r31_02', 'backup_recovery',
                'runtime_distribution', 'app_updater', 'installed_worker_runtime',
                'r44_02', 'ui_preferences', 'app_control_coverage_tests',
            ),
            require_rust_tests=True,
        )))

    if test_mjs:
        steps.append(('frontend_node_unit_tests', lambda: _run_cmd(
            'frontend_node_unit_tests',
            [node, '--test', *test_mjs],
        )))
    steps.append(('frontend_tsc_no_emit', lambda: _run_cmd(
        'frontend_tsc_no_emit',
        [node, tsc_js, '--noEmit', '-p', str(ROOT / 'apps/windows/tsconfig.json')],
        cwd=ROOT / 'apps/windows',
    )))
    steps.append(('security_and_compliance_guards', _check_security_and_compliance))
    return steps


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--quick', action='store_true', help='Run fast zero-API smoke gate')
    mode.add_argument('--full', action='store_true', help='Run full zero-API regression gate')
    parser.add_argument('--json-out', type=Path, default=None, help='Write structured JSON summary')
    args = parser.parse_args()
    full = args.full or not args.quick

    started = time.perf_counter()
    results = []
    for name, fn in build_plan(full):
        print(f'[gate] running {name} ...', flush=True)
        res = fn()
        status = 'PASS' if res['passed'] else 'FAIL'
        print(f'[gate] {status:4s} {name} ({res["duration_ms"]} ms)', flush=True)
        if 'eval50_metrics' in res:
            em = res['eval50_metrics']
            print(
                f'[gate] EVAL50 recall@5={em["recall_at_5"]:.4f} mrr={em["mrr"]:.4f} '
                f'fp_rate={em["fp_rate"]:.4f} p95_ms={em["p95_ms"]:.2f}',
                flush=True,
            )
        if not res['passed']:
            print(res['tail'], flush=True)
        results.append(res)

    total_ms = int((time.perf_counter() - started) * 1000)
    passed_count = sum(1 for r in results if r['passed'])
    failed_count = len(results) - passed_count
    all_ok = failed_count == 0
    report = {
        'schema_version': 1,
        'mode': 'full' if full else 'quick',
        'timestamp_utc': datetime.now(timezone.utc).isoformat(),
        'passed': all_ok,
        'total_steps': len(results),
        'passed_steps': passed_count,
        'failed_steps': failed_count,
        'total_duration_ms': total_ms,
        'steps': results,
    }
    if args.json_out:
        args.json_out.parent.mkdir(parents=True, exist_ok=True)
        args.json_out.write_text(json.dumps(report, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
    print(f'[gate] SUMMARY: {passed_count}/{len(results)} passed in {total_ms} ms -> {"PASS" if all_ok else "FAIL"}')
    return 0 if all_ok else 1


if __name__ == '__main__':
    raise SystemExit(main())

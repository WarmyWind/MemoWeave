"""Consolidated zero-API engineering regression gate for MemoWeave.

Usage:
  python tools/test/regression_gate.py --quick [--json-out path.json]
  python tools/test/regression_gate.py --full  [--json-out path.json]
"""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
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
    env = dict(os.environ)
    env['PYTHONDONTWRITEBYTECODE'] = '1'
    try:
        proc = subprocess.run(
            cmd,
            cwd=str(cwd),
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            encoding='utf-8',
            errors='replace',
            timeout=timeout,
            check=False,
        )
        returncode = proc.returncode
        out = proc.stdout or ''
    except subprocess.TimeoutExpired as exc:
        returncode = 124
        partial = exc.stdout or ''
        if isinstance(partial, bytes):
            partial = partial.decode('utf-8', errors='replace')
        out = f'{partial}\nERROR: Command timed out after {timeout}s.'
    elapsed_ms = int((time.perf_counter() - started) * 1000)
    lines = [ln for ln in out.splitlines() if ln.strip()]
    tail = '\n'.join(lines[-12:])
    passed = returncode == 0
    rust_passed = sum(int(m.group(1)) for m in re.finditer(r'test result: ok\. (\d+) passed;', out))
    if require_rust_tests and passed and rust_passed == 0:
        passed = False
        tail += '\nERROR: Expected >0 Rust tests executed, got 0 (check test filter).'
    entry = {
        'name': name,
        'passed': passed,
        'returncode': returncode,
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
    files = sorted((ROOT / 'workers/execution').glob('*.py')) + [
        ROOT / 'workers/import/worker.py',
        ROOT / 'workers/import/broker.py',
        ROOT / 'tools/release/sign_update_manifest.py',
        ROOT / 'tools/release/generate_release_feed.py',
        ROOT / 'tools/release/publish_github_release.py',
        ROOT / 'tools/release/build_component_manifest.py',
        ROOT / 'tools/test/regression_gate.py',
    ]
    errors = []
    checked = 0
    for f in files:
        if not f.is_file():
            errors.append(f'Missing Python module: {f.relative_to(ROOT)}')
            continue
        try:
            # Compile in-memory via compile() so ZERO .pyc bytecode files are written.
            compile(f.read_text(encoding='utf-8'), str(f), 'exec')
            checked += 1
        except Exception as exc:
            errors.append(f'{f.relative_to(ROOT)}: {exc}')
    elapsed_ms = int((time.perf_counter() - started) * 1000)
    return {
        'name': 'python_workers_py_compile',
        'passed': not errors,
        'returncode': 0 if not errors else 1,
        'duration_ms': elapsed_ms,
        'command': f'in-memory syntax check across workers & release scripts ({checked} files, 0 .pyc)',
        'tail': f'Syntax-checked {checked} files cleanly with zero .pyc output.' if not errors else '\n'.join(errors),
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
    # 3. Core ingestion schema JSON valid, workspace checksum pins synchronized, & AI AppControl contract present
    for rel in ('specs/ingestion/import-runtime.json', 'packaging/windows-workers.json'):
        p = ROOT / rel
        if not p.is_file():
            issues.append(f'Missing required schema/pin file: {rel}')
        else:
            try:
                parsed = json.loads(p.read_text(encoding='utf-8-sig'))
                if rel == 'specs/ingestion/import-runtime.json':
                    for entry in parsed.get('files', []):
                        if entry.get('root') == 'workspace':
                            fp = ROOT / entry['path']
                            if not fp.is_file():
                                issues.append(f'import-runtime.json missing workspace file: {entry["path"]}')
                            else:
                                raw = fp.read_bytes()
                                actual_sha = hashlib.sha256(raw).hexdigest()
                                if len(raw) != entry.get('bytes') or actual_sha != entry.get('sha256'):
                                    issues.append(
                                        f'import-runtime.json checksum mismatch for {entry["path"]}: '
                                        f'expected ({entry.get("bytes")}, {entry.get("sha256")}), '
                                        f'actual ({len(raw)}, {actual_sha})'
                                    )
            except Exception as exc:
                issues.append(f'Invalid JSON in {rel}: {exc}')
    contract_doc = ROOT / 'docs/AI_APP_CONTROL_CONTRACT.md'
    if not contract_doc.is_file() or contract_doc.stat().st_size < 512:
        issues.append('Missing or empty docs/AI_APP_CONTROL_CONTRACT.md')
    else:
        ctext = contract_doc.read_text(encoding='utf-8', errors='replace')
        for tool_name in (
            'memoweave_ui_preferences',
            'memoweave_export_knowledge',
            'memoweave_kb_query',
            'memoweave_kb_manage',
            'memoweave_tasks_and_notices',
            'memoweave_capture_and_perception',
            'memoweave_app_settings',
            'memoweave_agent_and_models',
            'memoweave_phone_sync',
            'memoweave_workspace_navigate',
        ):
            if tool_name not in ctext:
                issues.append(f'docs/AI_APP_CONTROL_CONTRACT.md missing canonical tool {tool_name}')
    # 3b. Release & CI workflows must keep Cargo dependency resolution locked & Python bytecode disabled
    release_yml = ROOT / '.github/workflows/release.yml'
    if release_yml.is_file():
        rel_txt = release_yml.read_text(encoding='utf-8', errors='replace')
        for idx, ln in enumerate(rel_txt.splitlines(), 1):
            if 'cargo build --release' in ln and '--locked' not in ln:
                issues.append(f'.github/workflows/release.yml:{idx} runs cargo build --release without --locked')
    ci_yml = ROOT / '.github/workflows/ci.yml'
    if ci_yml.is_file():
        ci_txt = ci_yml.read_text(encoding='utf-8', errors='replace')
        if 'PYTHONDONTWRITEBYTECODE' not in ci_txt:
            issues.append('.github/workflows/ci.yml missing PYTHONDONTWRITEBYTECODE=1 guard')
        if 'timeout-minutes:' not in ci_txt:
            issues.append('.github/workflows/ci.yml missing timeout-minutes job guards')
        for idx, ln in enumerate(ci_txt.splitlines(), 1):
            if re.search(r'\bcargo\s+(check|test|metadata|build)\b', ln) and '--locked' not in ln:
                issues.append(f'.github/workflows/ci.yml:{idx} runs cargo without --locked')
    # 4. Release signing CLI syntax (zero .pyc) & deterministic component manifest check
    for rel_script in (
        'tools/release/sign_update_manifest.py',
        'tools/release/generate_release_feed.py',
    ):
        script_path = ROOT / rel_script
        if not script_path.is_file():
            issues.append(f'Missing {rel_script}')
        else:
            try:
                compile(script_path.read_text(encoding='utf-8'), str(script_path), 'exec')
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


def _cargo_cmd(*cargo_args: str, target_dir: str | None = None, jobs: int | None = None) -> list[str]:
    args = list(cargo_args)
    if args and args[0] in ('check', 'test', 'build'):
        extra = []
        if jobs is not None and jobs > 0:
            extra.extend(['-j', str(jobs)])
        if target_dir:
            extra.extend(['--target-dir', target_dir])
        args = [args[0], *extra, *args[1:]]
    return [_python_exe(), '-B', str(RUN_PY), 'cargo', *args]


def _workspace_packages() -> list[str]:
    env = dict(os.environ)
    env['PYTHONDONTWRITEBYTECODE'] = '1'
    proc = subprocess.run(
        _cargo_cmd('metadata', '--locked', '--no-deps', '--format-version', '1'),
        cwd=str(ROOT),
        env=env,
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


def build_plan(full: bool, target_dir: str | None = None, jobs: int | None = None) -> list[tuple[str, object]]:
    py = _python_exe()
    node = _node_exe()
    test_mjs = [str(p) for p in sorted((ROOT / 'apps/windows/tests').glob('*.test.mjs'))]
    tsc_js = str(ROOT / 'apps/windows/node_modules/typescript/bin/tsc')
    has_private_eval_fixture = (ROOT / 'evals/modules/AGT/evidence/work-validation/originals/settings-search.md').is_file()
    check_targets = ('--tests',) if has_private_eval_fixture else ('--lib', '--bins')

    steps: list[tuple[str, object]] = [
        ('python_workers_py_compile', _check_py_compile),
        ('python_workers_unittest', lambda: _run_cmd(
            'python_workers_unittest',
            [py, '-B', '-m', 'unittest', 'discover', '-s', 'workers/execution/tests', '-v'],
        )),
        ('python_release_feed_unittest', lambda: _run_cmd(
            'python_release_feed_unittest',
            [py, '-B', '-m', 'unittest', 'discover', '-s', 'tools/test', '-p', 'test_release_feed.py', '-v'],
        )),
        ('python_import_worker_gaps_unittest', lambda: _run_cmd(
            'python_import_worker_gaps_unittest',
            [py, '-B', '-m', 'unittest', 'discover', '-s', 'tools/test', '-p', 'test_import_worker_gaps.py', '-v'],
        )),
        ('cargo_lock_metadata', lambda: _run_cmd(
            'cargo_lock_metadata',
            _cargo_cmd('metadata', '--locked', '--no-deps', '--format-version', '1'),
        )),
        ('cargo_check_workspace', lambda: _run_cmd(
            'cargo_check_workspace',
            _cargo_cmd('check', '--locked', '--workspace', *check_targets, target_dir=target_dir, jobs=jobs),
            timeout=1200,
        )),
    ]

    if full:
        for crate in _workspace_packages():
            if crate == 'memoweave-app-runtime':
                continue
            steps.append((f'rust_{crate}', lambda c=crate: _run_cmd(
                f'rust_{c}',
                _cargo_cmd('test', '--locked', '-p', c, target_dir=target_dir, jobs=jobs),
                require_rust_tests=True,
            )))
        for integ in ('artifact_handoff', 'phone_sync', 'work_registry', 'global_control'):
            steps.append((f'rust_app_runtime_{integ}', lambda t=integ: _run_cmd(
                f'rust_app_runtime_{t}',
                _cargo_cmd('test', '--locked', '-p', 'memoweave-app-runtime', '--test', t, target_dir=target_dir, jobs=jobs),
                require_rust_tests=True,
            )))
        steps.append(('rust_app_runtime_all_lib_tests', lambda: _run_cmd(
            'rust_app_runtime_all_lib_tests',
            _cargo_cmd(
                'test', '--locked', '-p', 'memoweave-app-runtime', '--lib', '--',
                '--skip', 'r33_realistic_50_query_multiturn_longdoc_neural_eval',
                '--skip', 'r69_eval_hard_adversarial_retrieval_suite',
                '--skip', 'r70_eval_hard_20dim_flagship_adversarial_suite',
                target_dir=target_dir,
                jobs=jobs,
            ),
            require_rust_tests=True,
        )))
        steps.append(('rust_kb_50_query_realistic_eval', lambda: _run_cmd(
            'rust_kb_50_query_realistic_eval',
            _cargo_cmd(
                'test', '--locked', '-p', 'memoweave-app-runtime', '--lib', '--',
                'r33_realistic_50_query_multiturn_longdoc_neural_eval', '--nocapture',
                target_dir=target_dir,
                jobs=jobs,
            ),
            require_rust_tests=True,
        )))
        steps.append(('rust_kb_eval_hard_adversarial', lambda: _run_cmd(
            'rust_kb_eval_hard_adversarial',
            _cargo_cmd(
                'test', '--locked', '-p', 'memoweave-app-runtime', '--lib', '--',
                'r69_eval_hard_adversarial_retrieval_suite', '--nocapture',
                target_dir=target_dir,
                jobs=jobs,
            ),
            require_rust_tests=True,
        )))
        steps.append(('rust_kb_eval_hard_20dim', lambda: _run_cmd(
            'rust_kb_eval_hard_20dim',
            _cargo_cmd(
                'test', '--locked', '-p', 'memoweave-app-runtime', '--lib', '--',
                'r70_eval_hard_20dim_flagship_adversarial_suite', '--nocapture',
                target_dir=target_dir,
                jobs=jobs,
            ),
            require_rust_tests=True,
        )))
    else:
        steps.append(('rust_storage_new', lambda: _run_cmd(
            'rust_storage_new',
            _cargo_cmd('test', '--locked', '-p', 'memoweave-storage', '--lib', '--', 'sqlite_health', target_dir=target_dir, jobs=jobs),
            require_rust_tests=True,
        )))
        steps.append(('rust_app_runtime_quick', lambda: _run_cmd(
            'rust_app_runtime_quick',
            _cargo_cmd(
                'test', '--locked', '-p', 'memoweave-app-runtime', '--lib', '--',
                'hotword_corrector', 'r31_02', 'backup_recovery',
                'runtime_distribution', 'app_updater', 'installed_worker_runtime',
                'r44_02', 'ui_preferences', 'app_control_coverage_tests',
                'local_mcp_server',
                'r70_bridge_enforces_rfc7235_bearer_runonly_tool_scope_health_and_screen_ocr_fusion',
                target_dir=target_dir,
                jobs=jobs,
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
    parser.add_argument('--target-dir', type=str, default=None, help='Optional isolated Cargo target directory')
    parser.add_argument('--jobs', type=int, default=None, help='Optional Cargo parallel jobs (-j)')
    args = parser.parse_args()
    full = args.full or not args.quick

    started = time.perf_counter()
    results = []
    for name, fn in build_plan(full, target_dir=args.target_dir, jobs=args.jobs):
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

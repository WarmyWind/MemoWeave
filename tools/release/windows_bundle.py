"""Bundle an already-built MemoWeave executable as a Windows validation installer."""

import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile

from build_component_manifest import (
    DEFAULT_PI,
    DEFAULT_WORKERS,
    build_manifest,
    validate_slim_manifest_archives,
)
from windows_pi_runtime import stage, verify
from windows_worker_runtime import verify as verify_workers


ROOT = Path(__file__).resolve().parents[2]


def resolve_installer_hooks(has_worker_runtime: bool) -> Path:
    """Return the NSIS installer hook script for full or slim/preview builds.

    Full (--worker-runtime) builds use windows-worker-runtime.nsh, which includes
    windows-uninstall-cleanup.nsh. Slim, local-preview, and default builds attach
    windows-uninstall-cleanup.nsh directly so every installer has full uninstall cleanup.
    """
    if has_worker_runtime:
        return ROOT / 'packaging/windows-worker-runtime.nsh'
    return ROOT / 'packaging/windows-uninstall-cleanup.nsh'


def resolve_slim_component_manifest(
    *,
    component_manifest: Path | None,
    local_zip: Path | None,
    pi_zip: Path | None,
    manifest_workers: Path,
    manifest_pi: Path,
    ci: bool,
    lab: bool,
) -> dict:
    """Resolve and validate runtime-components.json for --slim bundles.

    Non-CI production Slim builds MUST carry verified .zip archive SHA-256s
    (either via --component-manifest or via --local-zip + --pi-zip) so on-demand
    component hydration never encounters missing or mismatched hashes.
    """
    if component_manifest is not None:
        if not component_manifest.is_file():
            raise FileNotFoundError(f'Missing --component-manifest file: {component_manifest}')
        manifest = json.loads(component_manifest.read_text(encoding='utf-8-sig'))
        issues = validate_slim_manifest_archives(manifest)
        if issues:
            detail = '; '.join(issues)
            if ci:
                print(f'[slim] WARNING: --component-manifest archive check (CI mode): {detail}', file=sys.stderr)
            else:
                raise ValueError(
                    f'--component-manifest lacks verified archive SHA-256s ({detail}). '
                    'Run tools/release/package_runtime_components.py first or pass --local-zip and --pi-zip.'
                )
        return manifest

    if local_zip is not None or pi_zip is not None:
        manifest = build_manifest(
            worker_runtime=manifest_workers,
            pi_runtime=manifest_pi,
            distribution_mode='slim',
            local_zip=local_zip,
            pi_zip=pi_zip,
        )
        issues = validate_slim_manifest_archives(manifest)
        if issues:
            detail = '; '.join(issues)
            if ci:
                print(f'[slim] WARNING: partial archive manifest in CI mode: {detail}', file=sys.stderr)
            else:
                raise ValueError(
                    f'Incomplete Slim archive manifest ({detail}). Pass both --local-zip and --pi-zip.'
                )
        return manifest

    if ci:
        if (
            not (manifest_workers / 'files.json').is_file()
            or not (manifest_pi / 'files.json').is_file()
        ):
            ver = json.loads(
                (ROOT / 'apps/windows/src-tauri/tauri.conf.json').read_text(encoding='utf-8-sig')
            )['version']
            return {
                'schema_version': 1,
                'app_version': ver,
                'distribution_mode': 'slim',
                'components': [],
            }
        return build_manifest(
            worker_runtime=manifest_workers,
            pi_runtime=manifest_pi,
            distribution_mode='slim',
        )

    if lab:
        print(
            '[slim] WARNING: Building --lab slim installer without archive zips; '
            'runtime-components.json will have archive_ready=false.',
            file=sys.stderr,
        )
        return build_manifest(
            worker_runtime=manifest_workers,
            pi_runtime=manifest_pi,
            distribution_mode='slim',
        )

    raise ValueError(
        'Building --slim without --ci requires --component-manifest (from package_runtime_components.py) '
        'or both --local-zip and --pi-zip so runtime-components.json contains real .zip archive SHA-256s.'
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--debug', action='store_true', help='Use the debug executable for installation checks')
    parser.add_argument('--lab', action='store_true', help='Use a separate identity for development-host installation')
    workers = parser.add_mutually_exclusive_group()
    workers.add_argument('--local-preview', action='store_true',
                         help='Connect this workstation’s deployed local workers in the preview installer')
    workers.add_argument('--worker-runtime', type=Path,
                         help='Include a verified relocatable Windows worker runtime in the installer')
    workers.add_argument('--slim', action='store_true',
                         help='Build a slim (<50 MiB) installer with runtime-components.json manifest')
    parser.add_argument('--pi-runtime', type=Path, default=ROOT / '.local/windows-pi-runtime',
                        help='Stage a new locked Pi payload here, or reuse its verified bytes')
    parser.add_argument('--manifest-workers', type=Path, default=DEFAULT_WORKERS,
                        help='Staged worker runtime used to compute --slim runtime-components.json')
    parser.add_argument('--manifest-pi', type=Path, default=DEFAULT_PI,
                        help='Staged Pi runtime used to compute --slim runtime-components.json')
    parser.add_argument('--component-manifest', type=Path, default=None,
                        help='Pre-built packaged runtime-components.json with real archive zip SHA-256 and GitHub URLs')
    parser.add_argument('--local-zip', type=Path, default=None,
                        help='Packaged local-runtime .zip archive for computing --slim archive SHA-256')
    parser.add_argument('--pi-zip', type=Path, default=None,
                        help='Packaged pi-runtime .zip archive for computing --slim archive SHA-256')
    parser.add_argument('--allow-bundled-models', action='store_true',
                        help='Allow bundling verified local model components into the standard installer')
    parser.add_argument('--ci', action='store_true',
                        help='Use CI-safe Tauri bundling (disable useLocalToolsDir and allow empty staged component inventories)')
    args = parser.parse_args()

    app = ROOT / 'apps/windows'
    build = 'debug' if args.debug else 'release'
    executable = ROOT / 'target' / build / 'memoweave-desktop.exe'
    cli = app / 'node_modules/@tauri-apps/cli/tauri.js'
    if not executable.is_file() or not cli.is_file():
        parser.error(f'Build {executable.relative_to(ROOT)} and install the locked desktop dependencies first.')

    environment = runpy.run_path(str(ROOT / 'tools/build/run.py'))['environment']()
    node = shutil.which('node.exe', path=environment['PATH'])
    if node is None:
        parser.error('Node.js is required to run the pinned Tauri CLI.')
    if args.slim:
        inventory = {}
    else:
        staging = args.pi_runtime.resolve()
        payload, _ = verify(staging) if staging.exists() else stage(staging)
        inventory = {payload.as_posix(): 'pi-runtime'}
    overrides = {}
    if args.local_preview:
        overrides = {
            'productName': '织记 预览安装验证' if args.lab else '织记 预览版',
            'identifier': ('local.memoweave.desktop.preview-install-lab' if args.lab
                           else 'local.memoweave.desktop.preview'),
        }
    elif args.worker_runtime and args.lab:
        overrides = {'productName': '织记 本机组件验证', 'identifier': 'local.memoweave.desktop.portable-workers-lab'}
    elif args.lab:
        overrides = {
            'productName': '织记 安装验证', 'identifier': 'local.memoweave.desktop.install-lab',
        }

    with ExitStack() as resources:
        if args.slim:
            temporary_root = ROOT / '.local'
            temporary_root.mkdir(exist_ok=True)
            assembly = Path(resources.enter_context(
                tempfile.TemporaryDirectory(prefix='windows-slim-', dir=temporary_root)))
            descriptor = assembly / 'local-workers.json'
            descriptor.write_text(
                json.dumps({'schema_version': 3, 'distribution_mode': 'slim'}, ensure_ascii=False) + '\n',
                encoding='utf-8',
            )
            inventory[descriptor.as_posix()] = 'local-workers.json'
            try:
                manifest = resolve_slim_component_manifest(
                    component_manifest=args.component_manifest,
                    local_zip=args.local_zip,
                    pi_zip=args.pi_zip,
                    manifest_workers=args.manifest_workers,
                    manifest_pi=args.manifest_pi,
                    ci=args.ci,
                    lab=args.lab,
                )
            except (FileNotFoundError, ValueError) as exc:
                parser.error(str(exc))
            comp_file = assembly / 'runtime-components.json'
            comp_file.write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
            inventory[comp_file.as_posix()] = 'runtime-components.json'
            exec_stage = assembly / 'workers-execution'
            exec_stage.mkdir()
            for src in sorted((ROOT / 'workers/execution').iterdir()):
                if src.is_file() and src.suffix in {'.py', '.mjs'}:
                    shutil.copyfile(src, exec_stage / src.name)
            inventory[exec_stage.as_posix()] = 'workers/execution'
            updater_tpl = ROOT / 'packaging/windows-updater.json'
            if updater_tpl.is_file():
                inventory[updater_tpl.as_posix()] = 'windows-updater.json'
            mirrors_tpl = ROOT / 'packaging/mirrors.json'
            if mirrors_tpl.is_file():
                inventory[mirrors_tpl.as_posix()] = 'mirrors.json'
            for binary in ('screen-worker.exe', 'window-control-worker.exe'):
                source = ROOT / 'target' / build / binary
                if not source.is_file():
                    parser.error(f'Build {source.relative_to(ROOT)} before bundling --slim.')
                inventory[source.as_posix()] = 'native-workers/' + binary
        elif args.local_preview or args.worker_runtime:
            if args.worker_runtime:
                worker_payload, worker_inventory = verify_workers(args.worker_runtime.resolve())
                if worker_inventory['local_test_models'] and not args.lab and not args.allow_bundled_models:
                    parser.error('Locally deployed model weights require --lab or --allow-bundled-models.')
                inventory[worker_payload.as_posix()] = 'local-runtime'
                worker_descriptor = {'schema_version': 2}
            else:
                python = Path(sys.base_prefix).resolve() / 'python.exe'
                if not python.is_file() or not (ROOT / '.venv/Lib/site-packages').is_dir():
                    parser.error('The local preview requires this project’s deployed Python workers.')
                worker_descriptor = {'schema_version': 1, 'workspace': str(ROOT), 'base_python': str(python)}
            temporary_root = ROOT / '.local'
            temporary_root.mkdir(exist_ok=True)
            assembly = resources.enter_context(
                tempfile.TemporaryDirectory(prefix='windows-runtime-', dir=temporary_root))
            descriptor = Path(assembly) / 'local-workers.json'
            descriptor.write_text(json.dumps(worker_descriptor, ensure_ascii=False) + '\n', encoding='utf-8')
            inventory[descriptor.as_posix()] = 'local-workers.json'
            if args.worker_runtime:
                manifest = build_manifest(
                    worker_runtime=args.worker_runtime.resolve(),
                    pi_runtime=args.pi_runtime.resolve(),
                    distribution_mode='bundled',
                )
                comp_file = Path(assembly) / 'runtime-components.json'
                comp_file.write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
                inventory[comp_file.as_posix()] = 'runtime-components.json'
            for binary in ('screen-worker.exe', 'window-control-worker.exe'):
                source = ROOT / 'target' / build / binary
                if not source.is_file():
                    parser.error(f'Build {source.relative_to(ROOT)} for the local preview.')
                inventory[source.as_posix()] = 'native-workers/' + binary
            updater_tpl = ROOT / 'packaging/windows-updater.json'
            if updater_tpl.is_file():
                inventory[updater_tpl.as_posix()] = 'windows-updater.json'
            mirrors_tpl = ROOT / 'packaging/mirrors.json'
            if mirrors_tpl.is_file():
                inventory[mirrors_tpl.as_posix()] = 'mirrors.json'
        bundle = {'resources': inventory}
        hooks = resolve_installer_hooks(bool(args.worker_runtime))
        bundle['windows'] = {'nsis': {'installerHooks': hooks.as_posix()}}
        if args.ci:
            bundle['useLocalToolsDir'] = False
        overrides['bundle'] = bundle
        command = [node, str(cli), 'bundle', '--ci', '--no-sign', '--no-binary-patching',
                   '--config', str(ROOT / 'packaging/windows-candidate.json'),
                   '--config', json.dumps(overrides)]
        if args.debug:
            command.append('--debug')
        rc = subprocess.run(command, cwd=app, env=environment, check=False).returncode
        if rc == 0 and args.slim and not args.lab:
            ver = json.loads((ROOT / 'apps/windows/src-tauri/tauri.conf.json').read_text(encoding='utf-8-sig'))['version']
            nsis_dir = ROOT / 'target' / build / 'bundle' / 'nsis'
            raw_setup = nsis_dir / f'织记_{ver}_x64-setup.exe'
            if not raw_setup.is_file():
                cands = sorted(
                    p for p in nsis_dir.glob(f'*_{ver}_x64-setup.exe')
                    if p.is_file() and 'slim' not in p.name.lower()
                )
                if cands:
                    raw_setup = cands[0]
            slim_name = f'MemoWeave_{ver}_x64-slim-setup.exe' if args.ci else f'织记_{ver}_x64-slim-setup.exe'
            slim_setup = nsis_dir / slim_name
            if raw_setup.is_file():
                shutil.move(str(raw_setup), str(slim_setup))
                mb = slim_setup.stat().st_size / (1024 * 1024)
                print(f'[slim] Built {slim_setup} ({mb:.2f} MiB)')
                if mb >= 50.0:
                    print(f'[slim] ERROR: Slim installer exceeded 50 MiB limit ({mb:.2f} MiB)', file=sys.stderr)
                    return 2
            else:
                print(f'[slim] ERROR: Expected NSIS installer not found in {nsis_dir}', file=sys.stderr)
                return 2
        return rc


if __name__ == '__main__':
    raise SystemExit(main())

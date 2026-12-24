"""Generate deterministic SHA-256 runtime-components.json manifests for staged Windows runtimes."""

import argparse
import hashlib
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TAURI_CONF = ROOT / 'apps/windows/src-tauri/tauri.conf.json'
DEFAULT_WORKERS = ROOT / '.local/windows-workers-033'
DEFAULT_PI = ROOT / '.local/windows-pi-020'
DEFAULT_URL_BASE = 'https://github.com/WarmyWind/MemoWeave/releases/download'


def _read_json(path: Path) -> dict:
    return json.loads(path.read_text(encoding='utf-8-sig'))


def _app_version() -> str:
    if TAURI_CONF.is_file():
        return str(_read_json(TAURI_CONF).get('version', '0.1.39'))
    return '0.1.39'


def _canonical_inventory_digest(files: dict) -> tuple[str, int, int]:
    """Compute a deterministic SHA-256 over sorted (path, sha256, bytes) inventory entries."""
    h = hashlib.sha256()
    total_bytes = 0
    for rel in sorted(files):
        meta = files[rel]
        size = int(meta['bytes'])
        sha = str(meta['sha256']).lower()
        total_bytes += size
        h.update(f'{rel}\0{sha}\0{size}\n'.encode('utf-8'))
    return h.hexdigest(), total_bytes, len(files)


def _describe_component(
    comp_id: str,
    label: str,
    staged_dir: Path,
    app_version: str,
    url_base: str,
) -> dict:
    files_json = staged_dir / 'files.json'
    if not files_json.is_file():
        raise FileNotFoundError(f'Missing staged runtime inventory: {files_json}')
    manifest = _read_json(files_json)
    files = manifest.get('files') or {}
    sha256, total_bytes, file_count = _canonical_inventory_digest(files)
    if comp_id == 'local-runtime':
        py_ver = manifest.get('python', '3.11.11')
        models = manifest.get('local_test_models') or []
        version = f'py{py_ver}-models{len(models)}'
    else:
        pi_ver = manifest.get('pi_version', 'unknown')
        node_ver = manifest.get('node_version', '22')
        version = f'pi{pi_ver}-node{node_ver}'
    base = url_base.rstrip('/')
    return {
        'id': comp_id,
        'label': label,
        'version': version,
        'sha256': sha256,
        'bytes': total_bytes,
        'file_count': file_count,
        'url_template': f'{base}/v{app_version}/MemoWeave_{app_version}_{comp_id}-win64.zip',
    }


def build_manifest(
    worker_runtime: Path | None = None,
    pi_runtime: Path | None = None,
    app_version: str | None = None,
    url_base: str = DEFAULT_URL_BASE,
    distribution_mode: str = 'slim',
) -> dict:
    ver = app_version or _app_version()
    workers_dir = (worker_runtime or DEFAULT_WORKERS).resolve()
    pi_dir = (pi_runtime or DEFAULT_PI).resolve()
    components = [
        _describe_component(
            'local-runtime',
            '本地语音/OCR/向量模型与 Python 运行时',
            workers_dir,
            ver,
            url_base,
        ),
        _describe_component(
            'pi-runtime',
            '内置 Agent (Node.js + Pi) 运行时',
            pi_dir,
            ver,
            url_base,
        ),
    ]
    return {
        'schema_version': 1,
        'app_version': ver,
        'distribution_mode': distribution_mode,
        'components': components,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--worker-runtime', type=Path, default=DEFAULT_WORKERS)
    parser.add_argument('--pi-runtime', type=Path, default=DEFAULT_PI)
    parser.add_argument('--app-version', type=str, default=None)
    parser.add_argument('--url-base', type=str, default=DEFAULT_URL_BASE)
    parser.add_argument('--distribution-mode', type=str, default='slim', choices=('slim', 'bundled'))
    parser.add_argument('--out', type=Path, default=None, help='Write JSON manifest to file')
    args = parser.parse_args()

    manifest = build_manifest(
        worker_runtime=args.worker_runtime,
        pi_runtime=args.pi_runtime,
        app_version=args.app_version,
        url_base=args.url_base,
        distribution_mode=args.distribution_mode,
    )
    rendered = json.dumps(manifest, ensure_ascii=False, indent=2) + '\n'
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(rendered, encoding='utf-8')
    else:
        print(rendered, end='')
    return 0


if __name__ == '__main__':
    raise SystemExit(main())

"""Package staged local-runtime & pi-runtime payloads into verified ZIP archives for Slim hydration.

Produces deterministic ASCII release asset archives:
  - MemoWeave_<version>_local-runtime-win64.zip
  - MemoWeave_<version>_pi-runtime-win64.zip
and emits `runtime-components.json` with the exact ZIP file SHA-256, byte size, and canonical
GitHub Releases download URL so Slim edition hydration verifies archives byte-for-byte.
"""

import argparse
import hashlib
import json
from pathlib import Path
import sys
import zipfile

ROOT = Path(__file__).resolve().parents[2]
TAURI_CONF = ROOT / 'apps/windows/src-tauri/tauri.conf.json'
DEFAULT_WORKERS = ROOT / '.local/windows-workers-033'
DEFAULT_PI = ROOT / '.local/windows-pi-020'
DEFAULT_REPO = 'WarmyWind/MemoWeave'


def _read_version() -> str:
    return str(json.loads(TAURI_CONF.read_text(encoding='utf-8-sig'))['version']).strip()


def _sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open('rb') as fh:
        while chunk := fh.read(1024 * 1024):
            h.update(chunk)
    return h.hexdigest()


def _zip_directory(src_dir: Path, out_zip: Path) -> tuple[int, int]:
    out_zip.parent.mkdir(parents=True, exist_ok=True)
    tmp_zip = out_zip.with_suffix('.zip.tmp')
    if tmp_zip.exists():
        tmp_zip.unlink()
    file_count = 0
    with zipfile.ZipFile(tmp_zip, 'w', compression=zipfile.ZIP_DEFLATED, compresslevel=6) as zf:
        for path in sorted(src_dir.rglob('*')):
            if not path.is_file():
                continue
            rel = path.relative_to(src_dir).as_posix()
            zf.write(path, arcname=rel)
            file_count += 1
    tmp_zip.replace(out_zip)
    return file_count, out_zip.stat().st_size


def _component_version(comp_id: str, staged_dir: Path) -> str:
    files_json = staged_dir / 'files.json'
    if not files_json.is_file():
        return 'latest'
    meta = json.loads(files_json.read_text(encoding='utf-8-sig'))
    if comp_id == 'local-runtime':
        py_ver = meta.get('python', '3.11.11')
        models = meta.get('local_test_models') or []
        return f'py{py_ver}-models{len(models)}'
    pi_ver = meta.get('pi_version', 'unknown')
    node_ver = meta.get('node_version', '22')
    return f'pi{pi_ver}-node{node_ver}'


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--version', default=None, help='App version (default: tauri.conf.json)')
    parser.add_argument('--tag', default=None, help='GitHub Release tag (default: v<version>)')
    parser.add_argument('--repo', default=DEFAULT_REPO, help='GitHub repository owner/name')
    parser.add_argument('--worker-runtime', type=Path, default=DEFAULT_WORKERS)
    parser.add_argument('--pi-runtime', type=Path, default=DEFAULT_PI)
    parser.add_argument('--out-dir', type=Path, required=True, help='Directory for component zips & runtime-components.json')
    args = parser.parse_args(argv)

    version = (args.version or '').strip() or _read_version()
    tag = (args.tag or '').strip() or f'v{version}'
    base_url = f'https://github.com/{args.repo}/releases/download/{tag}'
    out_dir = args.out_dir.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)

    specs = [
        ('local-runtime', '本地语音/OCR/向量模型与 Python 运行时', args.worker_runtime.resolve()),
        ('pi-runtime', '内置 Agent (Node.js + Pi) 运行时', args.pi_runtime.resolve()),
    ]
    components = []
    for comp_id, label, staged in specs:
        payload_dir = staged / 'payload'
        if not payload_dir.is_dir():
            print(f'ERROR: Missing staged payload directory: {payload_dir}', file=sys.stderr)
            return 2
        zip_name = f'MemoWeave_{version}_{comp_id}-win64.zip'
        zip_path = out_dir / zip_name
        file_count, zip_bytes = _zip_directory(payload_dir, zip_path)
        zip_sha = _sha256_file(zip_path)
        comp_ver = _component_version(comp_id, staged)
        components.append({
            'id': comp_id,
            'label': label,
            'version': comp_ver,
            'sha256': zip_sha,
            'bytes': zip_bytes,
            'file_count': file_count,
            'url_template': f'{base_url}/{zip_name}',
        })
        print(f'[component] {zip_name}: {zip_bytes / (1024 * 1024):.2f} MiB, {file_count} files, sha256={zip_sha[:12]}...')

    manifest = {
        'schema_version': 1,
        'app_version': version,
        'distribution_mode': 'slim',
        'components': components,
    }
    manifest_path = out_dir / 'runtime-components.json'
    manifest_path.write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
    print(f'[manifest] Wrote {manifest_path}')
    return 0


if __name__ == '__main__':
    raise SystemExit(main())

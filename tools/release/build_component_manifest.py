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


def _sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open('rb') as fh:
        while chunk := fh.read(1024 * 1024):
            h.update(chunk)
    return h.hexdigest()


def _is_valid_sha256_hex(raw: object) -> bool:
    s = str(raw or '').strip()
    return len(s) == 64 and all(ch in '0123456789abcdefABCDEF' for ch in s)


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
    archive_zip: Path | None = None,
    require_archive: bool = False,
) -> dict:
    files_json = staged_dir / 'files.json'
    if not files_json.is_file():
        raise FileNotFoundError(f'Missing staged runtime inventory: {files_json}')
    manifest = _read_json(files_json)
    files = manifest.get('files') or {}
    inventory_sha256, unpacked_bytes, file_count = _canonical_inventory_digest(files)
    if comp_id == 'local-runtime':
        py_ver = manifest.get('python', '3.11.11')
        models = manifest.get('local_test_models') or []
        version = f'py{py_ver}-models{len(models)}'
    else:
        pi_ver = manifest.get('pi_version', 'unknown')
        node_ver = manifest.get('node_version', '22')
        version = f'pi{pi_ver}-node{node_ver}'
    base = url_base.rstrip('/')
    if archive_zip is not None:
        zip_path = archive_zip.resolve()
        if not zip_path.is_file():
            raise FileNotFoundError(f'Missing component archive zip for {comp_id}: {zip_path}')
        archive_sha256 = _sha256_file(zip_path)
        archive_bytes = zip_path.stat().st_size
        archive_ready = True
        archive_name = zip_path.name
    else:
        if require_archive:
            raise ValueError(
                f'Archive zip required for {comp_id} to record real download SHA-256 '
                f'(pass --local-zip / --pi-zip).'
            )
        archive_sha256 = ''
        archive_bytes = 0
        archive_ready = False
        archive_name = f'MemoWeave_{app_version}_{comp_id}-win64.zip'
    return {
        'id': comp_id,
        'label': label,
        'version': version,
        'sha256': archive_sha256,
        'bytes': archive_bytes,
        'archive_ready': archive_ready,
        'inventory_sha256': inventory_sha256,
        'unpacked_bytes': unpacked_bytes,
        'file_count': file_count,
        'url_template': f'{base}/v{app_version}/{archive_name}',
    }


def validate_slim_manifest_archives(manifest: dict) -> list[str]:
    """Return human-readable issues if any Slim component lacks a real archive zip SHA-256."""
    issues: list[str] = []
    components = manifest.get('components')
    if not isinstance(components, list) or not components:
        return ['runtime-components.json has no components entries']
    for item in components:
        if not isinstance(item, dict):
            issues.append('component entry is not a JSON object')
            continue
        cid = str(item.get('id') or '<unknown>')
        if item.get('archive_ready') is False:
            issues.append(f'{cid}: archive_ready is false (no .zip archive SHA-256 recorded)')
        if not _is_valid_sha256_hex(item.get('sha256')):
            issues.append(f'{cid}: missing or invalid 64-hex archive sha256')
        if int(item.get('bytes') or 0) <= 0:
            issues.append(f'{cid}: archive bytes must be > 0')
    return issues


def build_manifest(
    worker_runtime: Path | None = None,
    pi_runtime: Path | None = None,
    app_version: str | None = None,
    url_base: str = DEFAULT_URL_BASE,
    distribution_mode: str = 'slim',
    local_zip: Path | None = None,
    pi_zip: Path | None = None,
    require_archives: bool = False,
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
            archive_zip=local_zip,
            require_archive=require_archives,
        ),
        _describe_component(
            'pi-runtime',
            '内置 Agent (Node.js + Pi) 运行时',
            pi_dir,
            ver,
            url_base,
            archive_zip=pi_zip,
            require_archive=require_archives,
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
    parser.add_argument('--local-zip', type=Path, default=None, help='Packaged local-runtime .zip archive for real SHA-256 & byte size')
    parser.add_argument('--pi-zip', type=Path, default=None, help='Packaged pi-runtime .zip archive for real SHA-256 & byte size')
    parser.add_argument('--require-archives', action='store_true', help='Fail unless both --local-zip and --pi-zip are provided')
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
        local_zip=args.local_zip,
        pi_zip=args.pi_zip,
        require_archives=args.require_archives,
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

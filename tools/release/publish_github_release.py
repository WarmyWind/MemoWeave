"""Generate unified Windows + Android `latest.json` and publish Full + Slim + APK to GitHub Releases.

Stdlib-only Python (zero third-party dependencies).
Uses clean ASCII GitHub Release asset filenames (`MemoWeave_<ver>_x64-setup.exe`,
`MemoWeave_<ver>_x64-slim-setup.exe`, `MemoWeave_<androidVer>_android-arm64-v8a.apk`)
so GitHub never rewrites non-ASCII characters in download URLs and `latest.json`
matches GitHub's CDN URLs byte-for-byte.
"""

import argparse
import json
import os
from pathlib import Path
import re
import shutil
import ssl
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request

SCRIPT_DIR = Path(__file__).resolve().parent
ROOT = SCRIPT_DIR.parents[1]
ANDROID_GRADLE = ROOT / 'apps/android/app/build.gradle.kts'
DEFAULT_APK = ROOT / 'apps/android/app/build/outputs/apk/release/app-arm64-v8a-release.apk'
DEFAULT_REPO = 'WarmyWind/MemoWeave'

if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

import generate_release_feed as grf  # noqa: E402


def read_android_version_info(gradle_file: Path = ANDROID_GRADLE) -> tuple[str | None, int | None]:
    if not gradle_file.is_file():
        return None, None
    text = gradle_file.read_text(encoding='utf-8')
    m_name = re.search(r'versionName\s*=\s*"([^"]+)"', text)
    m_code = re.search(r'versionCode\s*=\s*(\d+)', text)
    return (m_name.group(1).strip() if m_name else None, int(m_code.group(1)) if m_code else None)


def canonical_ascii_asset_name(kind: str, version: str, android_version: str | None = None) -> str:
    if kind == 'full':
        return f'MemoWeave_{version}_x64-setup.exe'
    if kind == 'slim':
        return f'MemoWeave_{version}_x64-slim-setup.exe'
    if kind == 'android':
        av = (android_version or version).strip()
        return f'MemoWeave_{av}_android-arm64-v8a.apk'
    raise ValueError(f'Unknown asset kind: {kind}')


def _ssl_context() -> ssl.SSLContext:
    ctx = ssl.create_default_context()
    try:
        import certifi  # type: ignore[import-not-found]
        cafile = certifi.where()
        if cafile and Path(cafile).is_file():
            ctx.load_verify_locations(cafile=cafile)
    except Exception:
        pass
    return ctx


def resolve_github_token() -> str:
    for env_key in ('GITHUB_TOKEN', 'GH_TOKEN'):
        val = (os.environ.get(env_key) or '').strip()
        if val:
            return val
    if os.name == 'nt':
        try:
            import winreg
            with winreg.OpenKey(winreg.HKEY_CURRENT_USER, 'Environment') as key:
                for env_key in ('GITHUB_TOKEN', 'GH_TOKEN'):
                    try:
                        val, _ = winreg.QueryValueEx(key, env_key)
                        if isinstance(val, str) and val.strip():
                            return val.strip()
                    except FileNotFoundError:
                        continue
        except Exception:
            pass
    gh_bin = shutil.which('gh')
    if gh_bin:
        proc = subprocess.run(
            [gh_bin, 'auth', 'token'],
            capture_output=True,
            text=True,
            encoding='utf-8',
            errors='replace',
            check=False,
            timeout=10,
        )
        if proc.returncode == 0 and proc.stdout.strip():
            return proc.stdout.strip()
    return ''


def _github_json(method: str, url: str, token: str, payload: dict | None = None) -> tuple[int, dict]:
    import time
    data = json.dumps(payload, ensure_ascii=False).encode('utf-8') if payload is not None else None
    last_exc: Exception | None = None
    for attempt in range(1, 5):
        req = urllib.request.Request(
            url,
            data=data,
            method=method,
            headers={
                'Accept': 'application/vnd.github+json',
                'Authorization': f'Bearer {token}',
                'User-Agent': 'MemoWeave-Release-Publisher/1.0',
                'X-GitHub-Api-Version': '2022-11-28',
                **({'Content-Type': 'application/json'} if data is not None else {}),
            },
        )
        try:
            with urllib.request.urlopen(req, timeout=30, context=_ssl_context()) as resp:
                raw = resp.read().decode('utf-8', errors='replace')
                return resp.status, (json.loads(raw) if raw.strip() else {})
        except urllib.error.HTTPError as err:
            raw = err.read().decode('utf-8', errors='replace')
            try:
                body = json.loads(raw) if raw.strip() else {}
            except Exception:
                body = {'raw': raw}
            return err.code, body
        except Exception as exc:
            last_exc = exc
            if attempt < 4:
                time.sleep(2 * attempt)
    assert last_exc is not None
    raise last_exc


def _delete_asset_by_name(api_base: str, tag: str, token: str, asset_name: str) -> None:
    try:
        code, rel = _github_json('GET', f'{api_base}/tags/{urllib.parse.quote(tag)}', token)
        if code != 200:
            return
        for item in rel.get('assets', []):
            if item.get('name') == asset_name and item.get('id') is not None:
                _github_json('DELETE', f'{api_base}/assets/{item["id"]}', token)
    except Exception:
        pass


def _upload_asset_curl(url: str, token: str, asset_path: Path, content_type: str) -> dict:
    curl_bin = shutil.which('curl.exe') or shutil.which('curl')
    if not curl_bin:
        raise FileNotFoundError('curl not found')
    # Pass Authorization header via stdin (-K -) so token never appears in argv/process list.
    # Use -T (--upload-file) with -X POST so curl streams large installers from disk
    # instead of buffering 400+ MiB into RAM like --data-binary.
    cfg_lines = [
        f'header = "Authorization: Bearer {token}"',
        'header = "Accept: application/vnd.github+json"',
        f'header = "Content-Type: {content_type}"',
        'header = "User-Agent: MemoWeave-Release-Publisher/1.0"',
        'header = "Expect:"',
    ]
    cmd = [
        curl_bin,
        '--silent',
        '--show-error',
        '--fail-with-body',
        '--http1.1',
        '--keepalive-time', '20',
        '--speed-limit', '10240',
        '--speed-time', '60',
        '--connect-timeout', '30',
        '--max-time', '3600',
        '-X', 'POST',
        '-K', '-',
        '-T', str(asset_path),
        url,
    ]
    proc = subprocess.run(
        cmd,
        input='\n'.join(cfg_lines) + '\n',
        capture_output=True,
        text=True,
        encoding='utf-8',
        errors='replace',
        check=False,
    )
    if proc.returncode != 0:
        detail = (proc.stderr or proc.stdout).strip()[:400]
        if '403' in detail:
            detail += ' (check that GITHUB_TOKEN has Repository permission: Contents = Read and write)'
        raise RuntimeError(f'curl upload failed (rc={proc.returncode}): {detail}')
    return json.loads(proc.stdout)


def _upload_asset(
    upload_url_template: str,
    token: str,
    asset_path: Path,
    asset_name: str,
    *,
    api_base: str | None = None,
    tag: str | None = None,
) -> dict:
    base = upload_url_template.split('{', 1)[0]
    url = f'{base}?name={urllib.parse.quote(asset_name)}'
    content_type = 'application/json' if asset_name.endswith('.json') else 'application/octet-stream'
    size_bytes = asset_path.stat().st_size
    use_curl = size_bytes >= 10 * 1024 * 1024 and bool(shutil.which('curl.exe') or shutil.which('curl'))
    last_err: Exception | None = None
    for attempt in range(1, 6):
        if attempt > 1 and api_base and tag:
            _delete_asset_by_name(api_base, tag, token, asset_name)
        try:
            if use_curl:
                return _upload_asset_curl(url, token, asset_path, content_type)
            with asset_path.open('rb') as stream:
                req = urllib.request.Request(
                    url,
                    data=stream,
                    method='POST',
                    headers={
                        'Accept': 'application/vnd.github+json',
                        'Authorization': f'Bearer {token}',
                        'Content-Type': content_type,
                        'Content-Length': str(size_bytes),
                        'User-Agent': 'MemoWeave-Release-Publisher/1.0',
                    },
                )
                with urllib.request.urlopen(req, timeout=900, context=_ssl_context()) as resp:
                    return json.loads(resp.read().decode('utf-8', errors='replace'))
        except Exception as exc:
            last_err = exc
            print(f'[retry] {asset_name} attempt {attempt}/5 failed: {exc}', flush=True)
            if attempt < 5:
                import time
                time.sleep(3 * attempt)
    assert last_err is not None
    raise last_err


def _stage_ascii_copy(src: Path, staging_dir: Path, target_name: str) -> Path:
    staging_dir.mkdir(parents=True, exist_ok=True)
    dst = staging_dir / target_name
    if src.resolve() == dst.resolve():
        return dst
    if dst.exists():
        dst.unlink()
    try:
        os.link(src, dst)
    except OSError:
        shutil.copy2(src, dst)
    return dst


def should_skip_existing_asset(
    asset_name: str,
    size_bytes: int,
    existing_asset: dict | None,
    *,
    preserve_existing_feed: bool = False,
) -> bool:
    """Decide whether an already-uploaded release asset must be kept untouched.

    When `--ci-preserve-full` sees a locally published Full installer + signed
    `latest.json`, CI MUST also preserve any already-uploaded Slim/APK/component
    assets even if CI's rebuild differs in byte size — otherwise CI would replace
    them with binaries whose SHA-256 no longer matches the preserved `latest.json`.
    """
    if existing_asset is None or asset_name == 'latest.json':
        return False
    if existing_asset.get('state') != 'uploaded':
        return False
    return preserve_existing_feed or existing_asset.get('size') == size_bytes


def main(argv: list[str] | None = None) -> int:
    if hasattr(sys.stdout, 'reconfigure'):
        sys.stdout.reconfigure(encoding='utf-8', errors='replace')
    if hasattr(sys.stderr, 'reconfigure'):
        sys.stderr.reconfigure(encoding='utf-8', errors='replace')
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--repo', default=DEFAULT_REPO, help='Target GitHub repo owner/name')
    parser.add_argument('--version', default=None, help='Desktop release version (default: tauri.conf.json)')
    parser.add_argument('--tag', default=None, help='Git release tag (default: v<version>)')
    parser.add_argument('--notes', default='', help='Release notes Markdown')
    parser.add_argument('--notes-file', type=Path, default=None, help='Release notes Markdown file')
    parser.add_argument('--installer', type=Path, default=None, help='Full Windows NSIS installer path')
    parser.add_argument('--slim-installer', type=Path, default=None, help='Slim Windows NSIS installer path')
    parser.add_argument('--android-apk', type=Path, default=None, help='Android arm64-v8a release APK path')
    parser.add_argument('--component-zip', type=Path, action='append', default=[], help='Optional Slim runtime component .zip archive to attach to the Release (repeatable)')
    parser.add_argument('--components-manifest', type=Path, default=None, help='Optional packaged runtime-components.json to embed into latest.json')
    parser.add_argument('--output-dir', type=Path, default=ROOT / '.local/release-staging', help='Staging output directory for ASCII assets & latest.json')
    parser.add_argument('--ci-preserve-full', action='store_true', help='In CI runs, avoid overwriting an existing Full installer or signed latest.json already published for the tag')
    parser.add_argument('--publish', action='store_true', help='Create/update GitHub Release and upload Full + Slim + APK + latest.json')
    args = parser.parse_args(argv)

    version = (args.version or '').strip() or grf.read_app_version()
    tag = (args.tag or '').strip() or f'v{version}'
    notes = args.notes_file.read_text(encoding='utf-8-sig') if args.notes_file else args.notes
    full_src, slim_src = args.installer, args.slim_installer
    if full_src is None and slim_src is None:
        full_src, slim_src = grf.discover_installers(version)
    apk_src = args.android_apk if args.android_apk is not None else (DEFAULT_APK if DEFAULT_APK.is_file() else None)
    android_ver, android_code = read_android_version_info()

    assets_dir = args.output_dir / tag
    staged_full = _stage_ascii_copy(full_src, assets_dir, canonical_ascii_asset_name('full', version)) if full_src and full_src.is_file() else None
    staged_slim = _stage_ascii_copy(slim_src, assets_dir, canonical_ascii_asset_name('slim', version)) if slim_src and slim_src.is_file() else None
    staged_apk = _stage_ascii_copy(apk_src, assets_dir, canonical_ascii_asset_name('android', version, android_ver)) if apk_src and apk_src.is_file() else None
    staged_components: list[Path] = []
    for comp_zip in (args.component_zip or []):
        if comp_zip and comp_zip.is_file():
            staged_components.append(_stage_ascii_copy(comp_zip, assets_dir, comp_zip.name))

    download_base = f'https://github.com/{args.repo}/releases/download/{tag}'
    feed_path = assets_dir / 'latest.json'
    summary_path = assets_dir / 'release-summary.json'

    default_local_priv = ROOT / '.local/release-keys/ed25519-private.b64'
    sign_env = dict(os.environ)
    if (
        not (sign_env.get('MEMOWEAVE_UPDATER_PRIVATE_KEY_FILE') or '').strip()
        and not (sign_env.get('MEMOWEAVE_UPDATER_PRIVATE_KEY_B64') or '').strip()
        and default_local_priv.is_file()
    ):
        sign_env['MEMOWEAVE_UPDATER_PRIVATE_KEY_FILE'] = str(default_local_priv)

    has_sign_key = bool(
        (sign_env.get('MEMOWEAVE_UPDATER_PRIVATE_KEY_FILE') or '').strip()
        or (sign_env.get('MEMOWEAVE_UPDATER_PRIVATE_KEY_B64') or '').strip()
    )
    summary = grf.generate_release_feed(
        version=version,
        installer=staged_full,
        slim_installer=staged_slim,
        android_apk=staged_apk,
        android_version=android_ver,
        android_version_code=android_code,
        components_manifest_in=args.components_manifest,
        download_base_url=download_base,
        output_feed=feed_path,
        summary_out=summary_path,
        notes=notes,
        unsigned_preview=not has_sign_key,
        env=sign_env,
    )

    if not args.publish:
        print(json.dumps({'mode': 'staged_only', 'tag': tag, 'staging_dir': str(assets_dir), 'feed': str(feed_path), 'summary': summary}, ensure_ascii=False, indent=2))
        return 0

    token = resolve_github_token()
    if not token:
        print('ERROR: --publish requires GITHUB_TOKEN / GH_TOKEN env var or `gh auth login`.', file=sys.stderr)
        return 2

    api_base = f'https://api.github.com/repos/{args.repo}/releases'
    code, rel = _github_json('GET', f'{api_base}/tags/{urllib.parse.quote(tag)}', token)
    if code == 404:
        code, rel = _github_json('POST', api_base, token, {
            'tag_name': tag,
            'name': f'MemoWeave {tag}',
            'body': notes or f'MemoWeave {tag} (Windows Desktop v{version} + Android Companion v{android_ver or version})',
            'draft': False,
            'prerelease': False,
        })
    if code not in (200, 201):
        print(f'ERROR: GitHub Release API failed ({code}): {rel}', file=sys.stderr)
        return 1

    upload_tpl = rel['upload_url']
    existing_assets = {a['name']: a for a in rel.get('assets', [])}
    full_name = canonical_ascii_asset_name('full', version)
    preserve_existing_feed = (
        args.ci_preserve_full
        and staged_full is None
        and full_name in existing_assets
        and 'latest.json' in existing_assets
    )
    to_upload = [
        p for p in (
            staged_full,
            staged_slim,
            staged_apk,
            *staged_components,
            None if preserve_existing_feed else feed_path,
        )
        if p is not None and p.is_file()
    ]

    uploaded = []
    for asset in to_upload:
        size_bytes = asset.stat().st_size
        mb = size_bytes / (1024 * 1024)
        old = existing_assets.get(asset.name)
        if should_skip_existing_asset(
            asset.name,
            size_bytes,
            old,
            preserve_existing_feed=preserve_existing_feed,
        ):
            reason = 'preserved with existing signed latest.json' if preserve_existing_feed else f'{old.get("size")} B'
            print(f'[skip] {asset.name} already uploaded ({reason})', flush=True)
            uploaded.append({'name': asset.name, 'size': old.get('size'), 'url': old.get('browser_download_url')})
            continue
        print(f'[upload] {asset.name} ({mb:.2f} MiB)...', flush=True)
        if old is not None and old.get('id') is not None:
            _github_json('DELETE', f'{api_base}/assets/{old["id"]}', token)
        res = _upload_asset(upload_tpl, token, asset, asset.name, api_base=api_base, tag=tag)
        print(f'[uploaded] {asset.name} ({res.get("size")} B)', flush=True)
        uploaded.append({'name': asset.name, 'size': res.get('size'), 'url': res.get('browser_download_url')})

    print(json.dumps({'mode': 'published', 'tag': tag, 'release_url': rel.get('html_url'), 'uploaded': uploaded}, ensure_ascii=False, indent=2))
    return 0


if __name__ == '__main__':
    raise SystemExit(main())

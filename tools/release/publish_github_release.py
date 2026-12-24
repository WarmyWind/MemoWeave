"""Generate unified Windows + Android `latest.json` and optionally publish to GitHub Releases.

Stdlib-only Python (zero third-party dependencies).
Targets `WarmyWind/MemoWeave` by default so both Windows Desktop and Android Companion
auto-checkers receive new release notifications immediately after publishing.
"""

import argparse
import json
import os
from pathlib import Path
import re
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


def _github_json(method: str, url: str, token: str, payload: dict | None = None) -> tuple[int, dict]:
    data = json.dumps(payload, ensure_ascii=False).encode('utf-8') if payload is not None else None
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
        with urllib.request.urlopen(req, timeout=30) as resp:
            raw = resp.read().decode('utf-8', errors='replace')
            return resp.status, (json.loads(raw) if raw.strip() else {})
    except urllib.error.HTTPError as err:
        raw = err.read().decode('utf-8', errors='replace')
        try:
            body = json.loads(raw) if raw.strip() else {}
        except Exception:
            body = {'raw': raw}
        return err.code, body


def _upload_asset(upload_url_template: str, token: str, asset_path: Path, asset_name: str | None = None) -> dict:
    base = upload_url_template.split('{', 1)[0]
    name = asset_name or asset_path.name
    url = f'{base}?name={urllib.parse.quote(name)}'
    content_type = 'application/json' if name.endswith('.json') else 'application/octet-stream'
    data = asset_path.read_bytes()
    req = urllib.request.Request(
        url,
        data=data,
        method='POST',
        headers={
            'Accept': 'application/vnd.github+json',
            'Authorization': f'Bearer {token}',
            'Content-Type': content_type,
            'Content-Length': str(len(data)),
            'User-Agent': 'MemoWeave-Release-Publisher/1.0',
        },
    )
    with urllib.request.urlopen(req, timeout=300) as resp:
        return json.loads(resp.read().decode('utf-8', errors='replace'))


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--repo', default=DEFAULT_REPO, help='Target GitHub repo owner/name')
    parser.add_argument('--version', default=None, help='Desktop release version (default: tauri.conf.json)')
    parser.add_argument('--tag', default=None, help='Git release tag (default: v<version>)')
    parser.add_argument('--notes', default='', help='Release notes Markdown')
    parser.add_argument('--notes-file', type=Path, default=None, help='Release notes Markdown file')
    parser.add_argument('--installer', type=Path, default=None, help='Full Windows NSIS installer path')
    parser.add_argument('--slim-installer', type=Path, default=None, help='Slim Windows NSIS installer path')
    parser.add_argument('--android-apk', type=Path, default=None, help='Android arm64-v8a release APK path')
    parser.add_argument('--output-dir', type=Path, default=ROOT / '.local/release-staging', help='Staging output directory for latest.json')
    parser.add_argument('--publish', action='store_true', help='Create/update GitHub Release and upload assets (requires GITHUB_TOKEN or GH_TOKEN)')
    args = parser.parse_args(argv)

    version = (args.version or '').strip() or grf.read_app_version()
    tag = (args.tag or '').strip() or f'v{version}'
    notes = args.notes_file.read_text(encoding='utf-8-sig') if args.notes_file else args.notes
    full_path, slim_path = args.installer, args.slim_installer
    if full_path is None and slim_path is None:
        full_path, slim_path = grf.discover_installers(version)
    apk_path = args.android_apk if args.android_apk is not None else (DEFAULT_APK if DEFAULT_APK.is_file() else None)
    android_ver, android_code = read_android_version_info()

    download_base = f'https://github.com/{args.repo}/releases/download/{tag}'
    feed_path = args.output_dir / 'latest.json'
    summary_path = args.output_dir / 'release-summary.json'

    has_sign_key = bool(
        (os.environ.get('MEMOWEAVE_UPDATER_PRIVATE_KEY_FILE') or '').strip()
        or (os.environ.get('MEMOWEAVE_UPDATER_PRIVATE_KEY_B64') or '').strip()
    )
    summary = grf.generate_release_feed(
        version=version,
        installer=full_path,
        slim_installer=slim_path,
        android_apk=apk_path,
        android_version=android_ver,
        android_version_code=android_code,
        download_base_url=download_base,
        output_feed=feed_path,
        summary_out=summary_path,
        notes=notes,
        unsigned_preview=not has_sign_key,
    )

    if not args.publish:
        print(json.dumps({'mode': 'staged_only', 'tag': tag, 'feed': str(feed_path), 'summary': summary}, ensure_ascii=False, indent=2))
        return 0

    token = (os.environ.get('GITHUB_TOKEN') or os.environ.get('GH_TOKEN') or '').strip()
    if not token:
        print('ERROR: --publish requires GITHUB_TOKEN or GH_TOKEN environment variable.', file=sys.stderr)
        return 2

    api_base = f'https://api.github.com/repos/{args.repo}/releases'
    code, rel = _github_json('GET', f'{api_base}/tags/{urllib.parse.quote(tag)}', token)
    if code == 404:
        code, rel = _github_json('POST', api_base, token, {
            'tag_name': tag,
            'name': f'MemoWeave {tag}',
            'body': notes or f'MemoWeave {tag} release',
            'draft': False,
            'prerelease': False,
        })
    if code not in (200, 201):
        print(f'ERROR: GitHub Release API failed ({code}): {rel}', file=sys.stderr)
        return 1

    upload_tpl = rel['upload_url']
    existing_assets = {a['name']: a['id'] for a in rel.get('assets', [])}
    to_upload = [feed_path]
    for p in (full_path, slim_path, apk_path):
        if p is not None and p.is_file():
            to_upload.append(p)

    uploaded = []
    for asset in to_upload:
        old_id = existing_assets.get(asset.name)
        if old_id is not None:
            _github_json('DELETE', f'{api_base}/assets/{old_id}', token)
        res = _upload_asset(upload_tpl, token, asset)
        uploaded.append({'name': asset.name, 'url': res.get('browser_download_url')})

    print(json.dumps({'mode': 'published', 'tag': tag, 'release_url': rel.get('html_url'), 'uploaded': uploaded}, ensure_ascii=False, indent=2))
    return 0


if __name__ == '__main__':
    raise SystemExit(main())

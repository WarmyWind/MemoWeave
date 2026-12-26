"""Automated Windows release-feed generator & opt-in CI signing helper for MemoWeave.

Stdlib-only Python (zero third-party dependencies).
Produces an Ed25519-signed `latest.json` updater feed compatible with both
`tools/release/sign_update_manifest.py` and `crates/app-runtime/src/app_updater.rs`.
"""

import argparse
import base64
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import urllib.parse

SCRIPT_DIR = Path(__file__).resolve().parent
ROOT = SCRIPT_DIR.parents[1]
TAURI_CONF = ROOT / 'apps/windows/src-tauri/tauri.conf.json'
UPDATER_TEMPLATE = ROOT / 'packaging/windows-updater.json'
DEFAULT_NSIS_DIR = ROOT / 'target/release/bundle/nsis'
DEFAULT_DOWNLOAD_BASE_URL = 'https://github.com/WarmyWind/MemoWeave/releases/latest/download'

if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

import build_component_manifest as bcm  # noqa: E402
import sign_update_manifest as sum_mod  # noqa: E402

_ED25519_PKCS8_OID = b'\x06\x03\x2b\x65\x70'
_ANDROID_ENV_VARS = (
    'MEMOWEAVE_ANDROID_KEYSTORE_FILE',
    'MEMOWEAVE_ANDROID_KEYSTORE_PASSWORD',
    'MEMOWEAVE_ANDROID_KEY_ALIAS',
    'MEMOWEAVE_ANDROID_KEY_PASSWORD',
)


def read_app_version(tauri_conf: Path = TAURI_CONF) -> str:
    if not tauri_conf.is_file():
        raise FileNotFoundError(f'Missing Tauri config: {tauri_conf}')
    data = json.loads(tauri_conf.read_text(encoding='utf-8-sig'))
    ver = str(data.get('version') or '').strip()
    if not ver:
        raise ValueError(f'Empty version in {tauri_conf}')
    return ver


def _default_download_base_url() -> str:
    if UPDATER_TEMPLATE.is_file():
        try:
            cfg = json.loads(UPDATER_TEMPLATE.read_text(encoding='utf-8-sig'))
            endpoints = cfg.get('plugins', {}).get('updater', {}).get('endpoints') or []
            if endpoints:
                ep = str(endpoints[0]).replace('{{target}}', 'windows').replace('{{arch}}', 'x86_64')
                if ep.endswith('/latest.json'):
                    return ep[:-len('/latest.json')]
        except Exception:
            pass
    return DEFAULT_DOWNLOAD_BASE_URL


def discover_installers(version: str, nsis_dir: Path = DEFAULT_NSIS_DIR) -> tuple[Path | None, Path | None]:
    if not nsis_dir.is_dir():
        return None, None
    full_exact = nsis_dir / f'织记_{version}_x64-setup.exe'
    slim_exact = nsis_dir / f'织记_{version}_x64-slim-setup.exe'
    full_path = full_exact if full_exact.is_file() else None
    slim_path = slim_exact if slim_exact.is_file() else None
    if full_path is None:
        cands = sorted(
            p for p in nsis_dir.glob(f'*_{version}_x64-setup.exe')
            if p.is_file() and 'slim' not in p.name.lower()
        )
        if cands:
            full_path = cands[0]
    if slim_path is None:
        cands = sorted(p for p in nsis_dir.glob(f'*_{version}_x64-slim-setup.exe') if p.is_file())
        if cands:
            slim_path = cands[0]
    return full_path, slim_path


def _extract_seed_from_pkcs8_der(der: bytes) -> bytes:
    if _ED25519_PKCS8_OID not in der:
        raise ValueError('PEM/DER private key does not contain Ed25519 OID 1.3.101.112')
    marker = b'\x04\x22\x04\x20'
    idx = der.find(marker)
    if idx != -1 and idx + 4 + 32 <= len(der):
        return der[idx + 4:idx + 4 + 32]
    if len(der) >= 34 and der[-34:-32] == b'\x04\x20':
        return der[-32:]
    raise ValueError('Unsupported PKCS#8 Ed25519 private key encoding')


def decode_private_key_bytes(raw_bytes: bytes) -> bytes:
    if len(raw_bytes) == 32:
        return raw_bytes
    try:
        text = raw_bytes.decode('utf-8-sig').strip()
    except UnicodeDecodeError as exc:
        raise ValueError('Unrecognized binary private key format (expected 32-byte raw seed)') from exc
    if '-----BEGIN' in text:
        body_lines = [ln.strip() for ln in text.splitlines() if ln.strip() and not ln.strip().startswith('-----')]
        der = base64.b64decode(''.join(body_lines), validate=True)
        return _extract_seed_from_pkcs8_der(der)
    return sum_mod.decode_fixed_bytes(text, 32)


def resolve_signing_key(
    *,
    ephemeral_test_key: bool,
    unsigned_preview: bool,
    env: dict[str, str] | None = None,
) -> tuple[bytes | None, bytes | None, str]:
    environ = os.environ if env is None else env
    if ephemeral_test_key:
        seed = os.urandom(32)
        return seed, sum_mod.ed25519_public_key(seed), 'ephemeral_test_key'
    key_file = (environ.get('MEMOWEAVE_UPDATER_PRIVATE_KEY_FILE') or '').strip()
    if key_file:
        path = Path(key_file)
        if not path.is_file():
            raise FileNotFoundError(f'MEMOWEAVE_UPDATER_PRIVATE_KEY_FILE does not exist: {path}')
        seed = decode_private_key_bytes(path.read_bytes())
        return seed, sum_mod.ed25519_public_key(seed), 'env_private_key_file'
    key_b64 = (environ.get('MEMOWEAVE_UPDATER_PRIVATE_KEY_B64') or '').strip()
    if key_b64:
        seed = decode_private_key_bytes(key_b64.encode('utf-8'))
        return seed, sum_mod.ed25519_public_key(seed), 'env_private_key_b64'
    if unsigned_preview:
        return None, None, 'unsigned_preview'
    raise RuntimeError(
        'Refusing to sign release feed without a signing key: set MEMOWEAVE_UPDATER_PRIVATE_KEY_FILE '
        'or MEMOWEAVE_UPDATER_PRIVATE_KEY_B64, or pass --ephemeral-test-key / --unsigned-preview.'
    )


def _artifact_download_url(download_base_url: str, installer_path: Path) -> str:
    base = download_base_url.strip().rstrip('/')
    encoded_name = urllib.parse.quote(installer_path.name, safe='._-~')
    return f'{base}/{encoded_name}'


def _describe_installer(
    installer_path: Path,
    version: str,
    download_base_url: str,
    seed: bytes | None,
) -> dict:
    if not installer_path.is_file():
        raise FileNotFoundError(f'Installer not found: {installer_path}')
    sha = sum_mod.sha256_file(installer_path)
    size_bytes = installer_path.stat().st_size
    url = _artifact_download_url(download_base_url, installer_path)
    entry = {
        'url': url,
        'sha256': sha,
        'size_bytes': size_bytes,
    }
    if seed is not None:
        sig = sum_mod.ed25519_sign(seed, sum_mod.canonical_manifest_payload(version, sha, url))
        entry['signature'] = base64.b64encode(sig).decode('ascii')
    return entry


def verify_feed_signatures(feed: dict, public_key: bytes) -> bool:
    version = str(feed.get('version') or '').strip()
    platforms = feed.get('platforms') or {}
    primary = platforms.get('windows-x86_64') or {}
    if not version or not primary:
        return False
    for field in ('url', 'sha256', 'signature'):
        if str(feed.get(field) or '').strip() != str(primary.get(field) or '').strip():
            return False
    for plat_key, plat in platforms.items():
        url = str(plat.get('url') or '').strip()
        sha = str(plat.get('sha256') or '').strip().lower()
        sig_str = str(plat.get('signature') or '').strip()
        if not url or len(sha) != 64 or not all(ch in '0123456789abcdef' for ch in sha) or not sig_str:
            return False
        sig = sum_mod.decode_fixed_bytes(sig_str, 64)
        plat_ver = str(plat.get('version') or version).strip().lstrip('vV') if plat_key.startswith('android-') else version
        if not sum_mod.ed25519_verify(public_key, sum_mod.canonical_manifest_payload(plat_ver, sha, url), sig):
            return False
    for comp in feed.get('components') or []:
        if not isinstance(comp, dict):
            continue
        comp_sig_str = str(comp.get('signature') or '').strip()
        if not comp_sig_str:
            continue
        comp_url = str(comp.get('url_template') or '').strip()
        comp_sha = str(comp.get('sha256') or '').strip().lower()
        comp_ver = str(comp.get('version') or version).strip()
        if not comp_url or len(comp_sha) != 64:
            return False
        csig = sum_mod.decode_fixed_bytes(comp_sig_str, 64)
        if not sum_mod.ed25519_verify(public_key, sum_mod.canonical_manifest_payload(comp_ver, comp_sha, comp_url), csig):
            return False
    return True


def _locate_signtool() -> str | None:
    found = shutil.which('signtool.exe') or shutil.which('signtool')
    if found:
        return found
    kits_root = Path(r'C:\Program Files (x86)\Windows Kits\10\bin')
    if kits_root.is_dir():
        cands = sorted(kits_root.glob('*/x64/signtool.exe'), reverse=True)
        if cands:
            return str(cands[0])
    return None


def _sanitize_secret(text: str, secrets: list[str]) -> str:
    out = text
    for sec in secrets:
        if sec:
            out = out.replace(sec, '***REDACTED***')
    return out


def run_authenticode_hook(
    installers: list[Path],
    *,
    requested: bool,
    dry_run: bool,
    env: dict[str, str] | None = None,
) -> dict:
    environ = os.environ if env is None else env
    pfx = (environ.get('MEMOWEAVE_SIGNTOOL_PFX') or '').strip()
    password = environ.get('MEMOWEAVE_SIGNTOOL_PASSWORD') or ''
    ts_url = (environ.get('MEMOWEAVE_SIGNTOOL_TIMESTAMP_URL') or '').strip()
    if not requested and not pfx:
        return {
            'status': 'skipped_unconfigured',
            'reason': 'MEMOWEAVE_SIGNTOOL_PFX not set',
        }
    if not pfx:
        if dry_run:
            return {
                'status': 'skipped_unconfigured',
                'reason': '--authenticode requested in dry-run without MEMOWEAVE_SIGNTOOL_PFX',
            }
        raise RuntimeError('--authenticode requested but MEMOWEAVE_SIGNTOOL_PFX is not set')

    signtool = _locate_signtool()
    planned = []
    for target in installers:
        real_cmd = [signtool or 'signtool', 'sign', '/fd', 'sha256', '/f', pfx]
        display_cmd = [signtool or 'signtool', 'sign', '/fd', 'sha256', '/f', pfx]
        if password:
            real_cmd.extend(['/p', password])
            display_cmd.extend(['/p', '***REDACTED***'])
        if ts_url:
            real_cmd.extend(['/tr', ts_url, '/td', 'sha256'])
            display_cmd.extend(['/tr', ts_url, '/td', 'sha256'])
        real_cmd.append(str(target))
        display_cmd.append(str(target))
        planned.append((real_cmd, display_cmd))

    if dry_run:
        return {
            'status': 'dry_run_planned',
            'signtool_found': signtool is not None,
            'pfx_file_exists': Path(pfx).is_file(),
            'password_configured': bool(password),
            'timestamp_url_configured': bool(ts_url),
            'planned_commands': [disp for _, disp in planned],
        }

    if not Path(pfx).is_file():
        raise FileNotFoundError(f'MEMOWEAVE_SIGNTOOL_PFX file not found: {pfx}')
    if not signtool:
        raise FileNotFoundError('signtool.exe not found in PATH or Windows Kits SDK')

    signed_files = []
    for real_cmd, display_cmd in planned:
        proc = subprocess.run(
            real_cmd,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            encoding='utf-8',
            errors='replace',
            check=False,
        )
        if proc.returncode != 0:
            safe_out = _sanitize_secret(proc.stdout or '', [password])
            raise RuntimeError(
                f'signtool failed (rc={proc.returncode}) for {" ".join(display_cmd)}: {safe_out.strip()}'
            )
        signed_files.append(real_cmd[-1])
    return {
        'status': 'signed',
        'signed_files': signed_files,
        'password_configured': bool(password),
        'timestamp_url_configured': bool(ts_url),
    }


def check_android_keystore_hook(env: dict[str, str] | None = None) -> dict:
    environ = os.environ if env is None else env
    missing = [k for k in _ANDROID_ENV_VARS if not (environ.get(k) or '').strip()]
    ks_file = (environ.get('MEMOWEAVE_ANDROID_KEYSTORE_FILE') or '').strip()
    ks_exists = bool(ks_file) and Path(ks_file).is_file()
    alias = (environ.get('MEMOWEAVE_ANDROID_KEY_ALIAS') or '').strip()
    configured = (not missing) and ks_exists
    result = {
        'status': 'configured' if configured else 'skipped_unconfigured',
        'keystore_file_configured': bool(ks_file),
        'keystore_file_exists': ks_exists,
        'key_alias_configured': bool(alias),
        'passwords_configured': (
            bool((environ.get('MEMOWEAVE_ANDROID_KEYSTORE_PASSWORD') or '').strip())
            and bool((environ.get('MEMOWEAVE_ANDROID_KEY_PASSWORD') or '').strip())
        ),
        'missing_vars': missing,
    }
    if alias:
        result['key_alias'] = alias
    return result


def generate_release_feed(
    *,
    version: str | None = None,
    installer: Path | None = None,
    slim_installer: Path | None = None,
    android_apk: Path | None = None,
    android_version: str | None = None,
    android_version_code: int | None = None,
    components_manifest_in: Path | None = None,
    download_base_url: str | None = None,
    output_feed: Path,
    summary_out: Path | None = None,
    component_manifest_dir: Path | None = None,
    worker_runtime: Path | None = None,
    pi_runtime: Path | None = None,
    local_zip: Path | None = None,
    pi_zip: Path | None = None,
    notes: str = '',
    pub_date: str | None = None,
    ephemeral_test_key: bool = False,
    unsigned_preview: bool = False,
    authenticode: bool = False,
    dry_run: bool = False,
    env: dict[str, str] | None = None,
) -> dict:
    ver = ((version or '').strip() or read_app_version()).lstrip('vV')
    base_url = (download_base_url or '').strip() or _default_download_base_url()

    full_path = installer
    slim_path = slim_installer
    if full_path is None and slim_path is None:
        full_path, slim_path = discover_installers(ver)
    if full_path is None and slim_path is None:
        raise FileNotFoundError(
            f'No NSIS installers found for version {ver}; pass --installer and/or --slim-installer.'
        )

    present_installers: list[Path] = []
    if full_path is not None:
        present_installers.append(full_path)
    if slim_path is not None:
        present_installers.append(slim_path)

    # Run optional Windows Authenticode hook BEFORE computing final SHA-256 / Ed25519 signatures.
    authenticode_status = run_authenticode_hook(
        present_installers,
        requested=authenticode,
        dry_run=dry_run,
        env=env,
    )
    android_keystore_status = check_android_keystore_hook(env=env)

    seed, pub_key, key_source = resolve_signing_key(
        ephemeral_test_key=ephemeral_test_key,
        unsigned_preview=unsigned_preview,
        env=env,
    )

    platforms: dict[str, dict] = {}
    artifacts_summary: dict[str, dict] = {}
    primary_entry: dict | None = None

    if full_path is not None:
        full_entry = _describe_installer(full_path, ver, base_url, seed)
        platforms['windows-x86_64'] = full_entry
        primary_entry = full_entry
        artifacts_summary['full'] = {
            'path': str(full_path),
            'filename': full_path.name,
            **full_entry,
        }
    if slim_path is not None:
        slim_entry = _describe_installer(slim_path, ver, base_url, seed)
        if primary_entry is None:
            platforms['windows-x86_64'] = slim_entry
            primary_entry = slim_entry
        else:
            platforms['windows-x86_64-slim'] = slim_entry
        artifacts_summary['slim'] = {
            'path': str(slim_path),
            'filename': slim_path.name,
            **slim_entry,
        }
    if android_apk is not None:
        if not android_apk.is_file():
            raise FileNotFoundError(f'Android APK not found: {android_apk}')
        apk_ver = (android_version or '').strip().lstrip('vV') or ver
        apk_sha = sum_mod.sha256_file(android_apk).lower()
        apk_size = android_apk.stat().st_size
        apk_url = _artifact_download_url(base_url, android_apk)
        android_entry: dict = {
            'version': apk_ver,
            'url': apk_url,
            'sha256': apk_sha,
            'size_bytes': apk_size,
        }
        if android_version_code is not None and android_version_code > 0:
            android_entry['version_code'] = int(android_version_code)
        if seed is not None:
            apk_sig = sum_mod.ed25519_sign(seed, sum_mod.canonical_manifest_payload(apk_ver, apk_sha, apk_url))
            android_entry['signature'] = base64.b64encode(apk_sig).decode('ascii')
        platforms['android-arm64-v8a'] = android_entry
        artifacts_summary['android'] = {
            'path': str(android_apk),
            'filename': android_apk.name,
            **android_entry,
        }

    feed_components: list[dict] | None = None
    if components_manifest_in is not None and components_manifest_in.is_file():
        cm = json.loads(components_manifest_in.read_text(encoding='utf-8-sig'))
        raw_comps = cm.get('components') or []
        if isinstance(raw_comps, list) and raw_comps:
            feed_components = []
            for item in raw_comps:
                if not isinstance(item, dict):
                    continue
                comp_copy = dict(item)
                comp_url = str(comp_copy.get('url_template') or '').strip()
                comp_sha = str(comp_copy.get('sha256') or '').strip()
                comp_ver = str(comp_copy.get('version') or ver).strip()
                if seed is not None and comp_url and comp_sha:
                    csig = sum_mod.ed25519_sign(seed, sum_mod.canonical_manifest_payload(comp_ver, comp_sha, comp_url))
                    comp_copy['signature'] = base64.b64encode(csig).decode('ascii')
                feed_components.append(comp_copy)

    assert primary_entry is not None
    ts_utc = (pub_date or '').strip() or datetime.now(timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ')
    feed: dict = {
        'version': ver,
        'notes': notes,
        'pub_date': ts_utc,
        'url': primary_entry['url'],
        'sha256': primary_entry['sha256'],
        'size_bytes': primary_entry['size_bytes'],
        'platforms': platforms,
    }
    if 'signature' in primary_entry:
        feed['signature'] = primary_entry['signature']
    if feed_components:
        feed['components'] = feed_components

    signature_verified = False
    if pub_key is not None:
        if not verify_feed_signatures(feed, pub_key):
            raise RuntimeError('Generated release feed failed immediate Ed25519 self-verification!')
        signature_verified = True

    output_feed.parent.mkdir(parents=True, exist_ok=True)
    output_feed.write_text(json.dumps(feed, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')

    component_manifest_summary = None
    if component_manifest_dir is not None:
        comp_manifest = bcm.build_manifest(
            worker_runtime=worker_runtime,
            pi_runtime=pi_runtime,
            app_version=ver,
            url_base=f'{base_url.rstrip("/")}/components',
            distribution_mode='slim',
            local_zip=local_zip,
            pi_zip=pi_zip,
        )
        comp_path = component_manifest_dir / 'runtime-components.json'
        comp_path.parent.mkdir(parents=True, exist_ok=True)
        comp_path.write_text(
            json.dumps(comp_manifest, ensure_ascii=False, indent=2) + '\n',
            encoding='utf-8',
        )
        component_manifest_summary = {
            'path': str(comp_path),
            'sha256': sum_mod.sha256_file(comp_path),
            'component_count': len(comp_manifest.get('components') or []),
        }

    summary = {
        'schema_version': 1,
        'version': ver,
        'pub_date': ts_utc,
        'feed_path': str(output_feed),
        'feed_sha256': sum_mod.sha256_file(output_feed),
        'signed': pub_key is not None,
        'signature_verified': signature_verified,
        'key_source': key_source,
        'public_key_b64': base64.b64encode(pub_key).decode('ascii') if pub_key is not None else None,
        'artifacts': artifacts_summary,
        'component_manifest': component_manifest_summary,
        'hooks': {
            'authenticode': authenticode_status,
            'android_keystore': android_keystore_status,
        },
    }
    if summary_out is not None:
        summary_out.parent.mkdir(parents=True, exist_ok=True)
        summary_out.write_text(json.dumps(summary, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
    return summary


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--version', default=None, help='Override app version from tauri.conf.json')
    parser.add_argument('--installer', type=Path, default=None, help='Path to full Windows NSIS installer')
    parser.add_argument('--slim-installer', type=Path, default=None, help='Path to slim Windows NSIS installer')
    parser.add_argument('--android-apk', type=Path, default=None, help='Optional path to Android arm64-v8a release APK')
    parser.add_argument('--android-version', default=None, help='Optional Android versionName (e.g. 0.1.29)')
    parser.add_argument('--android-version-code', type=int, default=None, help='Optional Android versionCode (e.g. 29)')
    parser.add_argument('--components-manifest', type=Path, default=None, help='Optional packaged Slim runtime-components.json to embed in latest.json')
    parser.add_argument('--download-base-url', default=None, help='Base HTTPS download URL for installers')
    parser.add_argument('--output-feed', type=Path, required=True, help='Output path for updater feed JSON (e.g. latest.json)')
    parser.add_argument('--summary-out', type=Path, default=None, help='Optional path for structured summary JSON')
    parser.add_argument('--component-manifest-dir', type=Path, default=None, help='Optional directory to emit runtime-components.json')
    parser.add_argument('--worker-runtime', type=Path, default=None, help='Optional staged worker runtime dir for component manifest')
    parser.add_argument('--pi-runtime', type=Path, default=None, help='Optional staged Pi runtime dir for component manifest')
    parser.add_argument('--local-zip', type=Path, default=None, help='Optional packaged local-runtime .zip archive for component manifest SHA-256')
    parser.add_argument('--pi-zip', type=Path, default=None, help='Optional packaged pi-runtime .zip archive for component manifest SHA-256')
    parser.add_argument('--notes', default='', help='Release notes Markdown text')
    parser.add_argument('--notes-file', type=Path, default=None, help='Optional file containing release notes')
    parser.add_argument('--pub-date', default=None, help='Optional RFC 3339 UTC timestamp')
    parser.add_argument('--ephemeral-test-key', action='store_true', help='Generate in-memory ephemeral Ed25519 keypair for CI verification')
    parser.add_argument('--unsigned-preview', action='store_true', help='Allow unsigned preview feed when no signing key is configured')
    parser.add_argument('--authenticode', action='store_true', help='Enable opt-in Windows Authenticode signing hook')
    parser.add_argument('--dry-run', action='store_true', help='Report planned signing hook actions without invoking signtool')
    args = parser.parse_args(argv)

    notes = args.notes
    if args.notes_file is not None:
        notes = args.notes_file.read_text(encoding='utf-8-sig')

    try:
        summary = generate_release_feed(
            version=args.version,
            installer=args.installer,
            slim_installer=args.slim_installer,
            android_apk=args.android_apk,
            android_version=args.android_version,
            android_version_code=args.android_version_code,
            components_manifest_in=args.components_manifest,
            download_base_url=args.download_base_url,
            output_feed=args.output_feed,
            summary_out=args.summary_out,
            component_manifest_dir=args.component_manifest_dir,
            worker_runtime=args.worker_runtime,
            pi_runtime=args.pi_runtime,
            local_zip=args.local_zip,
            pi_zip=args.pi_zip,
            notes=notes,
            pub_date=args.pub_date,
            ephemeral_test_key=args.ephemeral_test_key,
            unsigned_preview=args.unsigned_preview,
            authenticode=args.authenticode,
            dry_run=args.dry_run,
        )
    except Exception as exc:
        print(f'ERROR: {exc}', file=sys.stderr)
        return 1

    if hasattr(sys.stdout, 'reconfigure'):
        sys.stdout.reconfigure(encoding='utf-8', errors='replace')
    print(json.dumps(summary, ensure_ascii=False, indent=2))
    return 0


if __name__ == '__main__':
    raise SystemExit(main())

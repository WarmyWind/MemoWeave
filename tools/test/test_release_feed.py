"""Zero-API unit tests for Track 26A automated release-feed generator & CI signing helper."""

import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
RELEASE_DIR = ROOT / 'tools/release'
if str(RELEASE_DIR) not in sys.path:
    sys.path.insert(0, str(RELEASE_DIR))

import build_component_manifest as bcm  # noqa: E402
import generate_release_feed as grf  # noqa: E402
import publish_github_release as pgr  # noqa: E402
import sign_update_manifest as sum_mod  # noqa: E402
import windows_bundle as wb  # noqa: E402

SIGN_CLI = RELEASE_DIR / 'sign_update_manifest.py'
FEED_CLI = RELEASE_DIR / 'generate_release_feed.py'


def _make_pkcs8_ed25519_pem(seed: bytes) -> str:
    # Standard RFC 8410 Ed25519 PKCS#8 v1 PrivateKeyInfo DER header + 32-byte seed
    prefix = bytes.fromhex('302e020100300506032b657004220420')
    b64 = base64.b64encode(prefix + seed).decode('ascii')
    return f'-----BEGIN PRIVATE KEY-----\n{b64}\n-----END PRIVATE KEY-----\n'


class ReleaseFeedGeneratorTests(unittest.TestCase):
    def test_ephemeral_test_key_feed_generation_and_sign_update_manifest_verify(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            td = Path(tmp)
            full_exe = td / '织记_0.9.99_x64-setup.exe'
            slim_exe = td / '织记_0.9.99_x64-slim-setup.exe'
            full_bytes = b'MZ-fake-full-nsis-installer-payload-v0.9.99'
            slim_bytes = b'MZ-fake-slim-nsis-installer-payload-v0.9.99'
            full_exe.write_bytes(full_bytes)
            slim_exe.write_bytes(slim_bytes)

            feed_path = td / 'out/latest.json'
            summary_path = td / 'out/summary.json'

            env = {k: v for k, v in os.environ.items() if not k.startswith('MEMOWEAVE_')}
            proc = subprocess.run(
                [
                    sys.executable,
                    str(FEED_CLI),
                    '--version', '0.9.99',
                    '--installer', str(full_exe),
                    '--slim-installer', str(slim_exe),
                    '--download-base-url', 'https://releases.memoweave.example/windows/x86_64',
                    '--notes', 'Track 26A release verification notes',
                    '--output-feed', str(feed_path),
                    '--summary-out', str(summary_path),
                    '--ephemeral-test-key',
                ],
                env=env,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                encoding='utf-8',
                check=False,
            )
            self.assertEqual(proc.returncode, 0, msg=f'stdout={proc.stdout}\nstderr={proc.stderr}')
            self.assertTrue(feed_path.is_file())
            self.assertTrue(summary_path.is_file())

            summary = json.loads(summary_path.read_text(encoding='utf-8'))
            self.assertTrue(summary['signed'])
            self.assertTrue(summary['signature_verified'])
            self.assertEqual(summary['key_source'], 'ephemeral_test_key')
            pub_b64 = summary['public_key_b64']
            self.assertTrue(pub_b64)
            self.assertEqual(len(base64.b64decode(pub_b64)), 32)
            self.assertEqual(summary['hooks']['authenticode']['status'], 'skipped_unconfigured')
            self.assertEqual(summary['hooks']['android_keystore']['status'], 'skipped_unconfigured')

            # Verify feed schema compatibility with crates/app-runtime/src/app_updater.rs
            feed = json.loads(feed_path.read_text(encoding='utf-8'))
            self.assertEqual(feed['version'], '0.9.99')
            self.assertEqual(feed['notes'], 'Track 26A release verification notes')
            self.assertTrue(feed['pub_date'].endswith('Z'))
            expected_full_sha = hashlib.sha256(full_bytes).hexdigest()
            expected_slim_sha = hashlib.sha256(slim_bytes).hexdigest()
            self.assertEqual(feed['sha256'], expected_full_sha)
            self.assertEqual(feed['size_bytes'], len(full_bytes))
            self.assertIn('windows-x86_64', feed['platforms'])
            self.assertIn('windows-x86_64-slim', feed['platforms'])

            primary = feed['platforms']['windows-x86_64']
            slim_plat = feed['platforms']['windows-x86_64-slim']
            self.assertEqual(primary['url'], feed['url'])
            self.assertEqual(primary['sha256'], expected_full_sha)
            self.assertEqual(primary['size_bytes'], len(full_bytes))
            self.assertEqual(primary['signature'], feed['signature'])
            self.assertEqual(slim_plat['sha256'], expected_slim_sha)
            self.assertEqual(slim_plat['size_bytes'], len(slim_bytes))
            self.assertTrue(slim_plat['url'].startswith('https://releases.memoweave.example/windows/x86_64/'))

            # Cross-verify via tools/release/sign_update_manifest.py verify CLI
            ver_proc = subprocess.run(
                [
                    sys.executable,
                    str(SIGN_CLI),
                    'verify',
                    '--public-key', pub_b64,
                    '--manifest', str(feed_path),
                ],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                encoding='utf-8',
                check=False,
            )
            self.assertEqual(ver_proc.returncode, 0, msg=f'stdout={ver_proc.stdout}\nstderr={ver_proc.stderr}')
            self.assertIn('VALID:', ver_proc.stdout)

            # Verify slim platform signature independently with RFC 8032 verifier
            pub_bytes = sum_mod.decode_fixed_bytes(pub_b64, 32)
            slim_sig = sum_mod.decode_fixed_bytes(slim_plat['signature'], 64)
            self.assertTrue(
                sum_mod.ed25519_verify(
                    pub_bytes,
                    sum_mod.canonical_manifest_payload('0.9.99', expected_slim_sha, slim_plat['url']),
                    slim_sig,
                )
            )

    def test_refuses_unsigned_without_flag_and_supports_pem_b64_raw_keys_and_unsigned_preview(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            td = Path(tmp)
            exe = td / 'MemoWeave_0.2.0_x64-setup.exe'
            exe.write_bytes(b'installer-bytes')
            feed_path = td / 'latest.json'
            clean_env: dict[str, str] = {}

            # 1. Refuses without key or --unsigned-preview
            with self.assertRaises(RuntimeError):
                grf.generate_release_feed(
                    version='0.2.0',
                    installer=exe,
                    output_feed=feed_path,
                    env=clean_env,
                )

            # 2. Allows --unsigned-preview explicitly
            preview = grf.generate_release_feed(
                version='0.2.0',
                installer=exe,
                output_feed=feed_path,
                unsigned_preview=True,
                env=clean_env,
            )
            self.assertFalse(preview['signed'])
            self.assertFalse(preview['signature_verified'])
            self.assertEqual(preview['key_source'], 'unsigned_preview')
            self.assertNotIn('signature', json.loads(feed_path.read_text(encoding='utf-8')))

            # 3. Signs cleanly with PEM file, raw 32-byte file, and base64 env var
            seed = os.urandom(32)
            expected_pub_b64 = base64.b64encode(sum_mod.ed25519_public_key(seed)).decode('ascii')

            pem_file = td / 'key.pem'
            pem_file.write_text(_make_pkcs8_ed25519_pem(seed), encoding='utf-8')
            s_pem = grf.generate_release_feed(
                version='0.2.0',
                installer=exe,
                output_feed=feed_path,
                env={'MEMOWEAVE_UPDATER_PRIVATE_KEY_FILE': str(pem_file)},
            )
            self.assertTrue(s_pem['signature_verified'])
            self.assertEqual(s_pem['public_key_b64'], expected_pub_b64)

            raw_file = td / 'key.raw'
            raw_file.write_bytes(seed)
            s_raw = grf.generate_release_feed(
                version='0.2.0',
                installer=exe,
                output_feed=feed_path,
                env={'MEMOWEAVE_UPDATER_PRIVATE_KEY_FILE': str(raw_file)},
            )
            self.assertTrue(s_raw['signature_verified'])
            self.assertEqual(s_raw['public_key_b64'], expected_pub_b64)

            s_b64 = grf.generate_release_feed(
                version='0.2.0',
                installer=exe,
                output_feed=feed_path,
                env={'MEMOWEAVE_UPDATER_PRIVATE_KEY_B64': base64.b64encode(seed).decode('ascii')},
            )
            self.assertTrue(s_b64['signature_verified'])
            self.assertEqual(s_b64['public_key_b64'], expected_pub_b64)

    def test_dry_run_authenticode_and_android_hooks_never_leak_secrets(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            td = Path(tmp)
            exe = td / 'MemoWeave_0.3.0_x64-setup.exe'
            exe.write_bytes(b'installer-bytes-for-hooks')
            ks = td / 'release.jks'
            ks.write_bytes(b'dummy-keystore-bytes')
            feed_path = td / 'latest.json'
            summary_path = td / 'summary.json'

            pfx_secret = 'SUPER_SECRET_PFX_PASS_998877'
            ks_secret = 'SUPER_SECRET_KS_PASS_665544'
            key_secret = 'SUPER_SECRET_KEY_PASS_332211'

            env = {k: v for k, v in os.environ.items() if not k.startswith('MEMOWEAVE_')}
            env.update({
                'MEMOWEAVE_SIGNTOOL_PFX': str(td / 'cert.pfx'),
                'MEMOWEAVE_SIGNTOOL_PASSWORD': pfx_secret,
                'MEMOWEAVE_SIGNTOOL_TIMESTAMP_URL': 'http://timestamp.digicert.com',
                'MEMOWEAVE_ANDROID_KEYSTORE_FILE': str(ks),
                'MEMOWEAVE_ANDROID_KEYSTORE_PASSWORD': ks_secret,
                'MEMOWEAVE_ANDROID_KEY_ALIAS': 'memoweave-release',
                'MEMOWEAVE_ANDROID_KEY_PASSWORD': key_secret,
            })

            proc = subprocess.run(
                [
                    sys.executable,
                    str(FEED_CLI),
                    '--version', '0.3.0',
                    '--installer', str(exe),
                    '--output-feed', str(feed_path),
                    '--summary-out', str(summary_path),
                    '--ephemeral-test-key',
                    '--authenticode',
                    '--dry-run',
                ],
                env=env,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                encoding='utf-8',
                check=False,
            )
            self.assertEqual(proc.returncode, 0, msg=f'stdout={proc.stdout}\nstderr={proc.stderr}')
            combined = proc.stdout + proc.stderr + summary_path.read_text(encoding='utf-8') + feed_path.read_text(encoding='utf-8')
            for secret in (pfx_secret, ks_secret, key_secret):
                self.assertNotIn(secret, combined, f'Secret leaked into output: {secret}')

            summary = json.loads(summary_path.read_text(encoding='utf-8'))
            auth = summary['hooks']['authenticode']
            self.assertEqual(auth['status'], 'dry_run_planned')
            self.assertTrue(auth['password_configured'])
            self.assertTrue(auth['timestamp_url_configured'])
            self.assertEqual(len(auth['planned_commands']), 1)
            self.assertIn('/fd', auth['planned_commands'][0])
            self.assertIn('sha256', auth['planned_commands'][0])
            self.assertIn('***REDACTED***', auth['planned_commands'][0])

            android = summary['hooks']['android_keystore']
            self.assertEqual(android['status'], 'configured')
            self.assertTrue(android['keystore_file_exists'])
            self.assertEqual(android['key_alias'], 'memoweave-release')
            self.assertEqual(android['missing_vars'], [])

    def test_component_manifest_delegation_and_tauri_version_default(self) -> None:
        ver = grf.read_app_version()
        self.assertRegex(ver, r'^\d+\.\d+\.\d+')
        with tempfile.TemporaryDirectory() as tmp:
            td = Path(tmp)
            exe = td / f'织记_{ver}_x64-setup.exe'
            exe.write_bytes(b'nsis-bytes')
            workers_dir = td / 'workers'
            pi_dir = td / 'pi'
            workers_dir.mkdir()
            pi_dir.mkdir()
            (workers_dir / 'files.json').write_text(
                json.dumps({
                    'python': '3.11.11',
                    'local_test_models': [],
                    'files': {'a.py': {'bytes': 12, 'sha256': 'a' * 64}},
                }),
                encoding='utf-8',
            )
            (pi_dir / 'files.json').write_text(
                json.dumps({
                    'pi_version': '0.5.0',
                    'node_version': '22.0.0',
                    'files': {'b.js': {'bytes': 34, 'sha256': 'b' * 64}},
                }),
                encoding='utf-8',
            )
            comp_out_dir = td / 'comp'
            summary = grf.generate_release_feed(
                installer=exe,
                output_feed=td / 'latest.json',
                component_manifest_dir=comp_out_dir,
                worker_runtime=workers_dir,
                pi_runtime=pi_dir,
                ephemeral_test_key=True,
                env={},
            )
            self.assertEqual(summary['version'], ver)
            self.assertTrue(summary['signature_verified'])
            self.assertIsNotNone(summary['component_manifest'])
            self.assertEqual(summary['component_manifest']['component_count'], 2)
            self.assertTrue((comp_out_dir / 'runtime-components.json').is_file())

    def test_android_apk_entry_includes_sha256_normalized_version_and_ed25519_signature(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            td = Path(tmp)
            exe = td / 'MemoWeave_0.2.5_x64-setup.exe'
            apk = td / 'MemoWeave_0.2.5_android-arm64-v8a.apk'
            exe.write_bytes(b'MZ-desktop-installer-v0.2.5')
            apk_bytes = b'PK\x03\x04-android-arm64-release-apk-v0.2.5-bytes'
            apk.write_bytes(apk_bytes)
            feed_path = td / 'latest.json'

            summary = grf.generate_release_feed(
                version='v0.2.5',
                installer=exe,
                android_apk=apk,
                android_version='v0.2.5',
                android_version_code=25,
                download_base_url='https://github.com/WarmyWind/MemoWeave/releases/download/v0.2.5',
                output_feed=feed_path,
                ephemeral_test_key=True,
                env={},
            )
            self.assertTrue(summary['signed'])
            self.assertTrue(summary['signature_verified'])
            pub_bytes = sum_mod.decode_fixed_bytes(summary['public_key_b64'], 32)

            feed = json.loads(feed_path.read_text(encoding='utf-8'))
            self.assertEqual(feed['version'], '0.2.5')
            self.assertIn('android-arm64-v8a', feed['platforms'])
            android = feed['platforms']['android-arm64-v8a']
            expected_apk_sha = hashlib.sha256(apk_bytes).hexdigest()
            self.assertEqual(android['version'], '0.2.5')
            self.assertEqual(android['version_code'], 25)
            self.assertEqual(android['sha256'], expected_apk_sha)
            self.assertEqual(android['size_bytes'], len(apk_bytes))
            self.assertTrue(android.get('signature'))

            # Verify exact payload format consumed by Android AppUpdateChecker.kt: "{version}\n{sha256}\n{url}"
            apk_sig = sum_mod.decode_fixed_bytes(android['signature'], 64)
            self.assertTrue(
                sum_mod.ed25519_verify(
                    pub_bytes,
                    sum_mod.canonical_manifest_payload('0.2.5', expected_apk_sha, android['url']),
                    apk_sig,
                )
            )
            self.assertTrue(grf.verify_feed_signatures(feed, pub_bytes))

            # Tampering with Android SHA-256 MUST fail feed verification
            tampered = json.loads(feed_path.read_text(encoding='utf-8'))
            tampered['platforms']['android-arm64-v8a']['sha256'] = '0' * 64
            self.assertFalse(grf.verify_feed_signatures(tampered, pub_bytes))

            # Even in --unsigned-preview mode, android-arm64-v8a ALWAYS includes actual APK sha256
            unsigned_feed_path = td / 'unsigned-latest.json'
            grf.generate_release_feed(
                version='0.2.5',
                installer=exe,
                android_apk=apk,
                android_version='0.2.5',
                output_feed=unsigned_feed_path,
                unsigned_preview=True,
                env={},
            )
            unsigned_feed = json.loads(unsigned_feed_path.read_text(encoding='utf-8'))
            self.assertEqual(unsigned_feed['platforms']['android-arm64-v8a']['sha256'], expected_apk_sha)

    def test_component_manifest_records_real_zip_archive_sha256_and_guards_slim_bundle(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            td = Path(tmp)
            workers_dir = td / 'workers'
            pi_dir = td / 'pi'
            workers_dir.mkdir()
            pi_dir.mkdir()
            (workers_dir / 'files.json').write_text(
                json.dumps({
                    'python': '3.11.11',
                    'local_test_models': ['vad', 'asr'],
                    'files': {'python/python.exe': {'bytes': 1024, 'sha256': 'a' * 64}},
                }),
                encoding='utf-8',
            )
            (pi_dir / 'files.json').write_text(
                json.dumps({
                    'pi_version': '0.67.68',
                    'node_version': '22.14.0',
                    'files': {'node.exe': {'bytes': 2048, 'sha256': 'b' * 64}},
                }),
                encoding='utf-8',
            )

            # 1. Without zips, sha256 MUST NOT hold the uncompressed inventory digest (avoids 100% sha256_mismatch)
            no_zip = bcm.build_manifest(workers_dir, pi_dir, app_version='0.2.5')
            for comp in no_zip['components']:
                self.assertEqual(comp['sha256'], '')
                self.assertEqual(comp['bytes'], 0)
                self.assertFalse(comp['archive_ready'])
                self.assertEqual(len(comp['inventory_sha256']), 64)
            self.assertTrue(bcm.validate_slim_manifest_archives(no_zip))

            with self.assertRaises(ValueError):
                bcm.build_manifest(workers_dir, pi_dir, app_version='0.2.5', require_archives=True)

            # 2. With real .zip archives, sha256 and bytes MUST match the exact zip files
            local_zip = td / 'MemoWeave_0.2.5_local-runtime-win64.zip'
            pi_zip = td / 'MemoWeave_0.2.5_pi-runtime-win64.zip'
            local_zip_bytes = b'PK\x03\x04-local-runtime-archive-bytes-123456'
            pi_zip_bytes = b'PK\x03\x04-pi-runtime-archive-bytes-7890'
            local_zip.write_bytes(local_zip_bytes)
            pi_zip.write_bytes(pi_zip_bytes)

            with_zips = bcm.build_manifest(
                workers_dir,
                pi_dir,
                app_version='0.2.5',
                local_zip=local_zip,
                pi_zip=pi_zip,
                require_archives=True,
            )
            self.assertEqual(bcm.validate_slim_manifest_archives(with_zips), [])
            by_id = {c['id']: c for c in with_zips['components']}
            self.assertEqual(by_id['local-runtime']['sha256'], hashlib.sha256(local_zip_bytes).hexdigest())
            self.assertEqual(by_id['local-runtime']['bytes'], len(local_zip_bytes))
            self.assertTrue(by_id['local-runtime']['archive_ready'])
            self.assertNotEqual(by_id['local-runtime']['sha256'], by_id['local-runtime']['inventory_sha256'])
            self.assertEqual(by_id['pi-runtime']['sha256'], hashlib.sha256(pi_zip_bytes).hexdigest())
            self.assertEqual(by_id['pi-runtime']['bytes'], len(pi_zip_bytes))
            self.assertTrue(by_id['pi-runtime']['archive_ready'])

            # 3. windows_bundle.resolve_slim_component_manifest rejects missing archive SHA-256s when ci=False
            bad_manifest_path = td / 'bad-runtime-components.json'
            bad_manifest_path.write_text(json.dumps(no_zip), encoding='utf-8')
            with self.assertRaises(ValueError):
                wb.resolve_slim_component_manifest(
                    component_manifest=bad_manifest_path,
                    local_zip=None,
                    pi_zip=None,
                    manifest_workers=workers_dir,
                    manifest_pi=pi_dir,
                    ci=False,
                    lab=False,
                )
            with self.assertRaises(ValueError):
                wb.resolve_slim_component_manifest(
                    component_manifest=None,
                    local_zip=None,
                    pi_zip=None,
                    manifest_workers=workers_dir,
                    manifest_pi=pi_dir,
                    ci=False,
                    lab=False,
                )

            # Real archive zips or real --component-manifest pass cleanly!
            good_manifest_path = td / 'good-runtime-components.json'
            good_manifest_path.write_text(json.dumps(with_zips), encoding='utf-8')
            resolved_from_file = wb.resolve_slim_component_manifest(
                component_manifest=good_manifest_path,
                local_zip=None,
                pi_zip=None,
                manifest_workers=workers_dir,
                manifest_pi=pi_dir,
                ci=False,
                lab=False,
            )
            self.assertEqual(bcm.validate_slim_manifest_archives(resolved_from_file), [])

            resolved_from_zips = wb.resolve_slim_component_manifest(
                component_manifest=None,
                local_zip=local_zip,
                pi_zip=pi_zip,
                manifest_workers=workers_dir,
                manifest_pi=pi_dir,
                ci=False,
                lab=False,
            )
            self.assertEqual(
                resolved_from_zips['components'][0]['sha256'],
                hashlib.sha256(local_zip_bytes).hexdigest(),
            )

    def test_ci_preserve_full_does_not_clobber_existing_slim_or_apk_with_different_size(self) -> None:
        existing_slim = {'name': 'MemoWeave_0.1.69_x64-slim-setup.exe', 'state': 'uploaded', 'size': 19_055_681}
        existing_apk = {'name': 'MemoWeave_0.1.33_android-arm64-v8a.apk', 'state': 'uploaded', 'size': 31_492_553}
        starter_asset = {'name': 'MemoWeave_0.1.69_x64-slim-setup.exe', 'state': 'starter', 'size': 19_055_681}

        # When preserve_existing_feed=True (CI run after local full+signed publish),
        # already-uploaded Slim/APK MUST be preserved even when CI's build size differs.
        self.assertTrue(
            pgr.should_skip_existing_asset(
                'MemoWeave_0.1.69_x64-slim-setup.exe',
                19_123_456,
                existing_slim,
                preserve_existing_feed=True,
            )
        )
        self.assertTrue(
            pgr.should_skip_existing_asset(
                'MemoWeave_0.1.33_android-arm64-v8a.apk',
                31_000_000,
                existing_apk,
                preserve_existing_feed=True,
            )
        )
        # Missing or incomplete ('starter') assets are still uploaded.
        self.assertFalse(
            pgr.should_skip_existing_asset(
                'MemoWeave_0.1.33_android-arm64-v8a.apk',
                31_000_000,
                None,
                preserve_existing_feed=True,
            )
        )
        self.assertFalse(
            pgr.should_skip_existing_asset(
                'MemoWeave_0.1.69_x64-slim-setup.exe',
                19_055_681,
                starter_asset,
                preserve_existing_feed=True,
            )
        )
        # Without preserve_existing_feed (normal local re-publish), size mismatch replaces old asset.
        self.assertFalse(
            pgr.should_skip_existing_asset(
                'MemoWeave_0.1.69_x64-slim-setup.exe',
                19_123_456,
                existing_slim,
                preserve_existing_feed=False,
            )
        )
        self.assertTrue(
            pgr.should_skip_existing_asset(
                'MemoWeave_0.1.69_x64-slim-setup.exe',
                19_055_681,
                existing_slim,
                preserve_existing_feed=False,
            )
        )
        # latest.json is never skipped when explicitly queued for upload.
        self.assertFalse(
            pgr.should_skip_existing_asset(
                'latest.json',
                2048,
                {'name': 'latest.json', 'state': 'uploaded', 'size': 2048},
                preserve_existing_feed=False,
            )
        )


if __name__ == '__main__':
    unittest.main()

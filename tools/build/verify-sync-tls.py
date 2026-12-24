"""Run actual Rust server / Kotlin-JVM pinned TLS pairing without printing QR secrets."""
from pathlib import Path
import importlib.util
import json
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location('build_environment', ROOT / 'tools/build/run.py')
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


def main():
    env = module.environment()
    with tempfile.TemporaryDirectory(prefix='sync-tls-', dir=ROOT / '.local') as folder:
        directory = Path(folder)
        server_log = ROOT / '.local/sync-rust-kotlin-tls-server.log'
        client_log = ROOT / '.local/sync-rust-kotlin-tls-client.log'
        with server_log.open('w', encoding='utf8') as output:
            server = subprocess.Popen([str(ROOT / 'target/debug/examples/pairing-probe.exe'), folder],
                                      cwd=ROOT, env=env, stdout=output, stderr=subprocess.STDOUT)
            try:
                deadline = time.monotonic() + 5
                while not (directory / 'qr.json').exists() and time.monotonic() < deadline:
                    if server.poll() is not None:
                        raise RuntimeError('Pairing server failed before ready')
                    time.sleep(.025)
                assert (directory / 'qr.json').exists(), 'Pairing server readiness timeout'
                libraries = ROOT / 'evals/modules/SYN/kotlin/build/install/memoweave-sync-contract/lib'
                assert libraries.is_dir(), 'Build Kotlin installDist first'
                with client_log.open('w', encoding='utf8') as client_output:
                    result = subprocess.run([str(Path(env['JAVA_HOME']) / 'bin/java.exe'),
                                             '-cp', str(libraries / '*'), 'MainKt', 'pairing', folder],
                                            cwd=ROOT, env=env, stdout=client_output,
                                            stderr=subprocess.STDOUT, timeout=25)
                assert result.returncode == 0, 'Kotlin TLS client failed; inspect local client log'
                assert server.wait(timeout=10) == 0, 'Rust TLS server failed; inspect local server log'
            finally:
                if server.poll() is None:
                    server.terminate()
                    server.wait(timeout=5)
                (directory / 'qr.json').unlink(missing_ok=True)
        assert 'revoked_reconnect_denied=true' in server_log.read_text()
        assert '"revoked_reconnect_denied":true' in client_log.read_text()
    print(json.dumps({'actual_rust_kotlin_tls13': True, 'secrets_logged': False}))


if __name__ == '__main__':
    main()

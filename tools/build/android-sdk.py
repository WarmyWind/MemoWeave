"""Explicit SDK deployment. sdkmanager warnings are retained without PowerShell stderr conversion."""
import os
from pathlib import Path
import subprocess
import urllib.request
from urllib.parse import urlparse

root = Path(__file__).resolve().parents[2]
env = os.environ.copy()
env['JAVA_HOME'] = str(next((root / '.tools/jdk').glob('jdk-17*')))
env['ANDROID_HOME'] = str(root / '.tools/android-sdk')
env['PATH'] = env['JAVA_HOME'] + '/bin;' + env['PATH']
sdk = str(root / '.tools/android-sdk/cmdline-tools/latest/bin/sdkmanager.bat')
args = [sdk, '--sdk_root=' + env['ANDROID_HOME']]
proxy = urllib.request.getproxies().get('https')
if proxy:
    parsed = urlparse(proxy)
    if parsed.username or parsed.password: raise RuntimeError('Credential-bearing proxy requires a separate trusted setup')
    args += ['--proxy=http', '--proxy_host=' + parsed.hostname, '--proxy_port=' + str(parsed.port or 80)]
env['JAVA_TOOL_OPTIONS'] = '-Djavax.net.ssl.trustStoreType=Windows-ROOT -Djavax.net.ssl.trustStore=NONE'
with (root / '.local/android-licenses.log').open('w', encoding='utf8') as log:
    result = subprocess.run(args + ['--licenses'], input='y\n' * 40, text=True, env=env, stdout=log, stderr=subprocess.STDOUT)
    result.check_returncode()
with (root / '.local/android-install.log').open('w', encoding='utf8') as log:
    subprocess.run(args + ['platform-tools', 'emulator', 'platforms;android-35', 'build-tools;35.0.0', 'system-images;android-35;google_apis;x86_64'], env=env, stdout=log, stderr=subprocess.STDOUT, check=True)

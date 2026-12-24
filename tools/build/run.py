"""Run tools with project-local native SDK/JDK paths; preserve the child's actual exit status."""
import os
from pathlib import Path
import subprocess
import sys
import urllib.request
from urllib.parse import urlparse

ROOT = Path(__file__).resolve().parents[2]

def environment():
    env = os.environ.copy()
    env['PYTHONUTF8'] = '1'
    env['PYTHONIOENCODING'] = 'utf-8'
    for name, value in urllib.request.getproxies().items():
        if name in ('http', 'https'):
            env.setdefault(name.upper() + '_PROXY', value)
    if env.get('HTTPS_PROXY'):
        env.setdefault('CARGO_HTTP_PROXY', env['HTTPS_PROXY'])
        env.setdefault('CARGO_HTTP_MULTIPLEXING', 'false')
    native = ROOT / '.tools/portable-toolchain/msvc'
    vcs = list((native / 'VC/Tools/MSVC').glob('*'))
    sdks = list((native / 'Windows Kits/10/Include').glob('*'))
    if vcs and sdks:
        if len(vcs) != 1 or len(sdks) != 1: raise RuntimeError('Ambiguous native SDK')
        vc, sdk = vcs[0], sdks[0]
        kit = native / 'Windows Kits/10'
        env['VCToolsInstallDir'] = str(vc) + os.sep
        env['VCINSTALLDIR'] = str(native/'VC') + os.sep
        env['VSINSTALLDIR'] = str(native) + os.sep
        env['VSCMD_ARG_HOST_ARCH'] = 'x64'
        env['VSCMD_ARG_TGT_ARCH'] = 'x64'
        env['WindowsSdkDir'] = str(kit) + os.sep
        env['WindowsSDKVersion'] = sdk.name + os.sep
        env['INCLUDE'] = ';'.join(map(str, [vc/'include', sdk/'ucrt', sdk/'shared', sdk/'um', sdk/'winrt']))
        env['LIB'] = ';'.join(map(str, [vc/'lib/x64', kit/f'Lib/{sdk.name}/ucrt/x64', kit/f'Lib/{sdk.name}/um/x64']))
        env['PATH'] = str(vc/'bin/Hostx64/x64') + ';' + str(kit/f'bin/{sdk.name}/x64') + ';' + env['PATH']
        env['CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER'] = str(vc/'bin/Hostx64/x64/link.exe')
    jdks = list((ROOT / '.tools/jdk').glob('jdk-17*'))
    if jdks:
        env['JAVA_HOME'] = str(jdks[0]); env['PATH'] = str(jdks[0]/'bin') + ';' + env['PATH']
    env['ANDROID_HOME'] = str(ROOT / '.tools/android-sdk')
    perl = ROOT / '.tools/perl/perl/bin/perl.exe'
    if perl.exists():
        env['OPENSSL_SRC_PERL'] = str(perl)
        env['PERL'] = str(perl)
        env['PATH'] = str(perl.parent) + ';' + env['PATH']
        env['PERL_BADLANG'] = '0'
    env.setdefault('GRADLE_USER_HOME', str(ROOT / '.tools/gradle-cache'))
    gradle_options = ['-Djavax.net.ssl.trustStoreType=Windows-ROOT', '-Djavax.net.ssl.trustStore=NONE']
    if env.get('HTTPS_PROXY'):
        proxy=urlparse(env['HTTPS_PROXY'])
        if proxy.username or proxy.password: raise RuntimeError('Configure a credential proxy outside the build wrapper')
        for protocol in ('http','https'):
            gradle_options += [f'-D{protocol}.proxyHost={proxy.hostname}',f'-D{protocol}.proxyPort={proxy.port or 80}']
    env['GRADLE_OPTS'] = ' '.join(gradle_options)
    return env

if __name__ == '__main__':
    args = sys.argv[1:]
    # cmd.exe does not accept a forward slash in a relative .bat executable path.
    # Resolve only the executable, never interpolate user text into a shell command.
    def native_executable(command):
        return [str((ROOT / command[0]).resolve()), *command[1:]] if (ROOT / command[0]).is_file() else command
    if args[:1] == ['--log']:
        log = ROOT / args[1]; log.parent.mkdir(parents=True, exist_ok=True)
        with log.open('w', encoding='utf8') as stream:
            sys.exit(subprocess.call(native_executable(args[2:]), env=environment(), cwd=ROOT, stdout=stream, stderr=subprocess.STDOUT))
    sys.exit(subprocess.call(native_executable(args), env=environment(), cwd=ROOT))

"""Verify real permission dialogs and an independent capture gesture on a project emulator."""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import time


ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location('android_probe', ROOT / 'tools/build/android-probe.py')
p = importlib.util.module_from_spec(spec)
spec.loader.exec_module(p)
PERMISSIONS = ('android.permission.RECORD_AUDIO', 'android.permission.POST_NOTIFICATIONS')
SETUP = '设置收音权限'


def wait(predicate, name, seconds=10):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        value = predicate()
        if value is not None and value is not False:
            return value
        time.sleep(.15)
    raise AssertionError(name)


def node_for(predicate):
    return next((node for node in p.tree().iter('node') if predicate(node)), None)


def tap(node):
    x1, y1, x2, y2 = map(int, re.findall(r'\d+', node.get('bounds', '')))
    p.shell('input', 'tap', str((x1 + x2) // 2), str((y1 + y2) // 2))


def app_button(label):
    return wait(lambda: node_for(lambda n: n.get('text') == label and n.get('package') == p.PACKAGE
                                 and n.get('enabled') == 'true'), f'{label} was not available')


def permission_button(allow):
    suffixes = ('permission_allow_foreground_only_button', 'permission_allow_button') if allow else ('permission_deny_button',)
    def matches(node):
        resource = node.get('resource-id', '')
        return 'permissioncontroller:id/' in resource and resource.rsplit('/', 1)[-1] in suffixes
    node = wait(lambda: node_for(matches), 'System permission decision was not available')
    tap(node)
    return node.get('resource-id', '').rsplit('/', 1)[-1]


def observe():
    audio = p.shell('dumpsys', 'audio')
    services = p.shell('dumpsys', 'activity', 'services', p.PACKAGE)
    cached = p.shell('run-as', p.PACKAGE, 'ls', '-1', 'no_backup/audio-cache')
    return {
        'events': [line.strip() for line in audio.splitlines() if line.strip().endswith(f'pack:{p.PACKAGE}')],
        'capture_service': bool(re.search(r'ServiceRecord.*CaptureService', services)),
        'cache_objects': sum(bool(re.fullmatch(r'[a-f0-9-]{36}\.mwc', name)) for name in cached.splitlines()),
    }


def reset_permissions():
    p.shell('am', 'force-stop', p.PACKAGE)
    for permission in PERMISSIONS:
        p.shell('pm', 'revoke', p.PACKAGE, permission)
        p.shell('pm', 'clear-permission-flags', p.PACKAGE, permission, 'user-set', 'user-fixed')


def permission_grants():
    report = p.shell('dumpsys', 'package', p.PACKAGE)
    return [bool(re.search(rf'^\s*{re.escape(perm)}: granted=true\b', report, re.M)) for perm in PERMISSIONS]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--serial', default=os.environ.get('MEMOWEAVE_ANDROID_SERIAL', 'emulator-5556'))
    parser.add_argument('--device-lab', action='store_true')
    parser.add_argument('--output', type=Path, default=ROOT / '.local/android-shell-probe-qa')
    args = parser.parse_args()
    assert re.fullmatch(r'emulator-\d+', args.serial), 'This test is scoped to a project emulator'
    os.environ['MEMOWEAVE_ANDROID_SERIAL'] = args.serial
    assert p.shell('getprop', 'ro.kernel.qemu').strip() == '1'
    avd = p.adb('emu', 'avd', 'name').stdout.decode('utf8').splitlines()[0].strip()
    assert avd in ('MemoWeave_API35', 'MemoWeave_QA_API35')
    p.DEST = args.output.resolve()
    assert p.DEST.is_relative_to(ROOT / '.local')
    p.DEST.mkdir(parents=True, exist_ok=True)
    apk_dir = 'build/device-lab-app' if args.device_lab else 'app/build'
    if args.device_lab:
        p.PACKAGE += '.devicelab'
    apk = ROOT / f'apps/android/{apk_dir}/outputs/apk/debug/app-debug.apk'
    sha = hashlib.sha256(apk.read_bytes()).hexdigest()
    installed = p.shell('pm', 'path', p.PACKAGE).strip().removeprefix('package:')
    assert re.fullmatch(r'/data/app/[\w=~./-]+/base\.apk', installed)
    assert p.shell('sha256sum', installed).split()[0] == sha

    result = {'package_sha256': sha, 'api': p.shell('getprop', 'ro.build.version.sdk').strip(), 'avd': avd}
    try:
        p.shell('input', 'keyevent', '224')
        p.shell('input', 'keyevent', '82')
        reset_permissions()
        p.launch()
        setup = app_button(SETUP)
        baseline = observe()
        assert not baseline['capture_service']
        tap(setup)
        result['denied_buttons'] = [permission_button(False), permission_button(False)]
        wait(lambda: node_for(lambda n: n.get('text') == '需要麦克风权限和可见通知'), 'Denied status missing')
        assert permission_grants() == [False, False]
        assert observe() == baseline, 'Deny changed capture or cache state'
        result['deny_did_not_capture'] = True
        p.screen('microphone-denied.png')

        reset_permissions()
        p.launch()
        tap(app_button('收音与连接'))
        tap(app_button(SETUP))
        result['allowed_buttons'] = [permission_button(True), permission_button(True)]
        app_button('开始收音')
        assert permission_grants() == [True, True]
        assert observe() == baseline, 'Allow changed capture or cache state before Start'
        p.screen('microphone-allowed.png')

        p.shell('am', 'force-stop', p.PACKAGE)
        p.launch()
        app_button('开始收音')
        assert observe() == baseline, 'Cold launch from granted state began capture'
        result['allow_waited_for_explicit_start'] = True
        result['prestart_record_events_added'] = 0
        result['prestart_cache_objects_added'] = 0
        result['cold_reopen_without_capture'] = True

        tap(app_button('收音与连接'))
        tap(app_button('开始收音'))
        wait(lambda: node_for(lambda n: bool(re.fullmatch(r'输入时长 [1-9]\d* 秒', n.get('text', '')))),
             'Explicit Start did not advance the audio input counter')
        started = observe()
        assert started['capture_service'] and started['events'] != baseline['events']
        result['separate_start_opened_audio_record'] = True
        tap(app_button('停止收音'))
        wait(lambda: node_for(lambda n: n.get('text') == '已停止收音'), 'Stop confirmation missing')
        p.no_capture()
        result['stop_confirmed'] = True
    finally:
        p.shell('am', 'force-stop', p.PACKAGE)
        (p.DEST / 'permission-ui.json').write_text(json.dumps(result, ensure_ascii=False, indent=2) + '\n', encoding='utf8')
    print(json.dumps(result, ensure_ascii=False))


if __name__=='__main__':main()

from pathlib import Path
import hashlib,json
ROOT=Path(__file__).resolve().parents[2];DEST=ROOT/'docs/交付记录/WAC-003';EV=DEST/'evidence-progress';EV.mkdir(parents=True,exist_ok=True)
for name in ['wac-lifecycle-actual.log','wac-lifecycle-actual-fixed.log']:
    text=(ROOT/'.local'/name).read_text(encoding='utf8',errors='replace');(EV/name).write_text('\n'.join(l for l in text.splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n',encoding='utf8')
assert 'test result: ok. 3 passed;' in (EV/'wac-lifecycle-actual-fixed.log').read_text(encoding='utf8')
if not (EV/'sources.json').exists():(EV/'sources.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in (ROOT/'crates/capture-audio-windows').rglob('*.rs')},indent=2)+'\n',encoding='utf8')
for name in ['wac-private-desktop-actual-fixed.log','wac-session-control-regression.log']:
    text=(ROOT/'.local'/name).read_text(encoding='utf8',errors='replace');(EV/name).write_text('\n'.join(l for l in text.splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n',encoding='utf8')
assert 'test result: ok. 4 passed;' in (EV/'wac-session-control-regression.log').read_text(encoding='utf8')
(EV/'desktop-gate-sources.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in ['crates/capture-audio-windows/src/session.rs','crates/capture-audio-windows/tests/lifecycle.rs']},indent=2)+'\n',encoding='utf8')
(DEST/'实施中.md').write_text('''# WAC-003 实施中

原生pause/revoke各10轮、真实目标子进程结束与WTS自有窗口注入10轮已跑真实采集路径；首次静音状态误判及修复后3/3通过日志保留。控制版本、真实Stop后ACK/最后序号、15秒无包健康、解锁不重开已实现。详见[控制契约](../../../specs/windows-audio/control-lifecycle.md)。

新增实际Win32自建private input desktop切换3轮：没有WTS事件（generation不变）时，逐次原生门重读输入桌面并停止真实WASAPI；恢复Default不自动重开，含20ms稳定性最大约20.5ms。另有2秒独立恢复线程与RAII保证测试桌面恢复，实测已回到Default。新完整四项真实专项回归通过，原20次暂停/撤权、10次注入和进程退出同时复核。

WTS真实注册/窗口回调、实际private desktop切换都不等于实际Windows锁屏；这里锁事件仍为自有窗口注入，未锁用户主机，未做物理耳机拔插/新设备矩阵。必需真实平台验证仍有缺项，因此整卡保持in_progress。Windows2h真实公开工作音频链路已经结束，1707来源/1285次转录及9次明确背压等见WAC-004进展；独立短测DPAPI冷读17份原件、2个真实进程退出/20次重放已补齐，不据此越过本卡前置验收。
''',encoding='utf8')
print(json.dumps({'native_pause_revoke_passed':20,'own_window_simulated_lock':10,'actual_os_lock_tested':False,'card_accepted':False}))

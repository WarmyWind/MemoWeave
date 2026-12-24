"""Archive emulator capability scope, actual FGS/UI probes and wall-clock endurance."""
from pathlib import Path
import hashlib,json,shutil
ROOT=Path(__file__).resolve().parents[2]
def main():
    probe=ROOT/'.local/android-shell-probe-qa';result=json.loads((probe/'result.json').read_text(encoding='utf8'))
    assert result['emulator']=='MemoWeave_QA_API35' and result['actual_audio_record'] and result['host_microphone']=='disabled'
    assert 'OK (2 tests)' in (probe/'instrumentation.log').read_text(encoding='utf8')
    permissions=json.loads((probe/'permission-ui.json').read_text(encoding='utf8'));assert permissions['deny_did_not_capture'] and permissions['allow_waited_for_explicit_start'] and permissions['separate_start_opened_audio_record']
    endurance=json.loads((ROOT/'.local/android-endurance/result.json').read_text(encoding='utf8'));assert endurance['passed'] and endurance['wall_seconds']>=1800 and len(endurance['samples'])==7
    dest=ROOT/'docs/交付记录/AND-001';ev=dest/'evidence';ev.mkdir(parents=True,exist_ok=True)
    for name in ['result.json','instrumentation.log','recording.png','force-stop-reopened.png','permission-not-started.png','microphone-denied.png','microphone-allowed.png']:shutil.copyfile(probe/name,ev/name)
    shutil.copyfile(ROOT/'.local/android-cache-build.log',ev/'android-cache-build.log')
    shutil.copyfile(probe/'permission-ui.json',ev/'android-permission-ui.json')
    for name in ['result.json','baseline-input.json']:shutil.copyfile(ROOT/'.local/android-endurance'/name,ev/('endurance-'+name))
    paths=list((ROOT/'apps/android/app/src/main').rglob('*.kt'))+[ROOT/'apps/android/app/src/main/AndroidManifest.xml',ROOT/'apps/android/app/build.gradle.kts']
    (ev/'source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(paths)},indent=2)+'\n',encoding='utf8')
    apk=ROOT/'apps/android/app/build/outputs/apk/debug/app-debug.apk';(ev/'apk.json').write_text(json.dumps({'sha256':hashlib.sha256(apk.read_bytes()).hexdigest(),'bytes':apk.stat().st_size,'kind':'debug APK, includes local VAD/ORT; emulator MVP build, not release signing'},indent=2)+'\n',encoding='utf8')
    ratio=endurance['coverage_ratio_by_input_samples']*100;pss=[x['total_pss_kib']/1024 for x in endurance['samples']]
    (dest/'交付记录.md').write_text(f'''# AND-001 Android前台收音与恢复

实施、自审：Codex。按用户明确“先用模拟器，真机后接”的要求调整验证范围，见[实施调整](../../技术方案实施调整.md)。Android15/API35 Google APIs x86_64，Pixel6轮廓MemoWeave_API35与Pixel4轮廓MemoWeave_QA_API35；同一系统镜像，不能说成两种物理机型。宿主麦克风与摄像头关闭。AGP8.7.3、Kotlin2.1.0、JDK17/Gradle8.9、Compose应用及实际AudioRecord/微音前台服务；[公开契约与平台依据](../../../specs/android/foreground-capture.md)。

V1：模拟器真实AudioRecord输入、可见按钮开始、前台通知/后台继续、暂停后采样不再增长、继续与停止共2项instrumentation通过。另实际操作系统麦克风与通知权限对话，允许后在再次点击开始前无收音事件和缓存增长。通知权限缺失不打开收音；非导出服务、没有有效单次grant、无用户动作均不能开麦。启动前显示准备中，实际AudioRecord启动后才显示收音；系统silenced与低能量分开，静音不冒称权限故障。物理输入路由只报告实际观察，未验证蓝牙/远场。

V2：真实墙钟{endurance['wall_seconds']:.3f}秒，7次采样均FGS运行；实际样本时长对墙钟覆盖率{ratio:.4f}%，进程PSS {min(pss):.2f}–{max(pss):.2f}MiB。后台、模拟器熄屏/唤醒和返回应用后仍连续。该30分钟为接VAD/编码缓存前的AudioRecord+FGS基线，独立APK SHA已保存；不冒称完整语音/记忆联合耐久、自然间隔讲话或整机电量成绩。后续完整管线另有公开语音功能/性能测试。

V3：实际force-stop后打开应用先解释上次中断，不重开AudioRecord；通知/权限负例后FGS未运行。当前源码已接本机加密缓存启动恢复，在后台核对后才允许开始；采集状态独立于整理/回执。真实应用系统进程死亡及缓存恢复在AND-002另行验证。手机已存/PC已存/PC已整理分开，缺主机ACK时后二者均0。

构建/Android Lint通过（0错误；固定依赖版本、必要同步commit及待发行图标等警告保留，不隐藏）。同一系统镜像上的短测、强停、权限对话是模拟器实测；两类物理设备、30分钟自然讲话、来电/蓝牙/OEM省电及电量温度均待用户接手机。卡状态完成指用户指定的模拟器MVP范围，不宣称真实手机已支持。完整同步UI、权威时间线/对话以及整机Root尚待接线，Goal保持active。
''',encoding='utf8')
    out=ROOT/'evals/modules/AND/fgs-probe.md';out.parent.mkdir(parents=True,exist_ok=True);out.write_text('# Android前台收音验收\n\n先构建Android app与androidTest APK，在API35模拟器运行 `tools/build/android-probe.py`（可用环境变量MEMOWEAVE_ANDROID_SERIAL选择隔离QA设备）；权限对话运行 `verify-android-permission-ui.py`。30分钟基线由 `android-endurance.py` 执行真实墙钟，不能缩短/快进后算30分钟。范围及真机待验证项见[交付记录](../../../docs/交付记录/AND-001/交付记录.md)。\n',encoding='utf8')
    print(json.dumps({'card':'AND-001','wall_seconds':endurance['wall_seconds'],'coverage_percent':ratio,'physical_phone_claim':False}))
if __name__=='__main__':main()

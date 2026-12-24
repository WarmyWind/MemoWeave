"""Archive actual Android controls/client tests; authored host ACKs are labelled explicitly."""
from pathlib import Path
import hashlib,json,re,shutil
ROOT=Path(__file__).resolve().parents[2]

def main():
    names=['android-sync-build.log','android-control-ui-tests.log','android-talkback-test.log','android-phone-controls-tests.log','android-sync-contract-client.log','android-sync-contract-server.log','android-client-rust-tests.log','sync-wire-after-client-kotlin.log']
    logs={name:(ROOT/'.local'/name).read_text(encoding='utf8',errors='replace') for name in names}
    assert 'BUILD SUCCESSFUL' in logs[names[0]]
    ui=logs[names[1]];assert 'OK (3 tests)' in ui and 'actions=30' in ui and 'entries=app,notification,locked' in ui
    assert 'repeated_active_acks=5 capture_interruptions=0 real_pause_stopped=true' in ui
    assert 'font_scale=1.5 actual_system_accessibility_service=true' in ui
    assert 'OK (1 test)' in logs[names[2]] and 'actual_service=true touch_exploration=true real_double_tap_start_pause_resume_stop=true' in logs[names[2]]
    assert 'OK (2 tests)' in logs[names[3]] and 'transport_without_ack=100 premature_primary=0 premature_processed=0' in logs[names[3]]
    assert 'OK (1 test)' in logs[names[4]] and 'ack_origin=explicit_contract_fixture_not_primary_storage' in logs[names[4]]
    assert 'primary_durability_claim=false' in logs[names[5]]
    assert 'test result: ok.' in logs[names[6]] and 'FAILED' not in logs[names[6]]
    dest=ROOT/'docs/交付记录/AND-003';ev=dest/'evidence';ev.mkdir(parents=True,exist_ok=True)
    for name in names:
        content=logs[name]
        # Upstream OpenSSL missing-PDB linker warnings are huge; preserve the actual test result.
        content='\n'.join(l for l in content.splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n'
        (ev/name).write_text(content,encoding='utf8')
    paths=list((ROOT/'apps/android/app/src').rglob('*.kt'))+list((ROOT/'crates/sync/src').glob('*.rs'))+[ROOT/'specs/sync/messages.schema.json',ROOT/'specs/sync/kotlin/PinnedChannel.kt',ROOT/'specs/sync/kotlin/WireCodec.kt',ROOT/'apps/android/app/build.gradle.kts']
    (ev/'source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(paths)},indent=2)+'\n',encoding='utf8')
    pause=int(re.search(r'pause_ms=(\d+)',ui)[1])
    summary={'actual_android_api':35,'control_entries':3,'pause_rounds_per_entry':5,'stop_rounds_per_entry':5,'actual_control_actions':30,'duplicate_active_acks':5,'capture_interruptions':0,'remote_pause_single_ms':pause,'transport_without_ack':100,'premature_primary_or_processed':0,'actual_talkback_touch_exploration':True,'font_scale':1.5,'actual_public_audio_ogg_bytes':76888,'authored_host_ack_fixture':True,'primary_durability_claim':False,'physical_phone_claim':False}
    (ev/'metrics.json').write_text(json.dumps(summary,indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text(f'''# AND-003 通知控制、同步客户端与分级回执

实施、自审：Codex。使用API35 Pixel4轮廓独立模拟器emulator-5556，宿主麦克风关闭；按用户要求先完成模拟器MVP，实体设备后续接入。[客户端规范](../../../specs/android/sync-client.md)。

V1：实际Android ReceiptLedger执行100次无ACK传输投影、Processed先于Stored、错误manifest hash/receipt、重开状态等负例；提前显示PC已存/已整理均0。真实AndroidKeyStore Ed25519私钥、TLS1.3、Silero/Opus/AEAD缓存经NativeSyncClient向Rust协议端上传2份真实Ogg共76888字节，主机控制ACK先于任何内容；只收到Stored时2份保持未整理。第二连接先清理指定源再上传/查询，剩余1源收到Processed42；第三连接幂等且已删源不重传。这里的主机Stored/Processed是**明确编写的契约回复，不是真实主机持久化或记忆处理**，不可计入SYN-003成绩。

V2：控制版本/epochs单调、相同版本hash绑定、重放不延长截止、boot变化拒用旧单调许可；active不自动开麦、binary-only不撤销独立文字作用域、已完成清理不重复执行。真实持续AudioRecord下5次相同active ACK无中断，新pause实际关流并返回停止位置，单次耗时{pause}ms（不是P95）。控制内存拒绝先于持久/物理清理，失败不回成功，缓存保存前核对删除代际，上传逐块重查当前拒绝。WorkManager仅重试短期同步，状态索引不反复解密全库。

V3：应用内、通知栏、安全PIN锁屏通知三个真实入口，分别暂停5轮/停止5轮，共30次。每次实际AudioRecord关闭，停止后采样数不再增加；通知只包含通用状态/动作。锁屏专项临时启用系统“显示静默通知”、即时锁定，结束恢复设置/清除测试PIN。系统隐藏低优先通知时需解锁操作，此项不冒称所有默认锁屏都可见。修复旧Activity协程取消误标缓存失败，以及启动准备与物理停采的竞争；权限读取前后都检查。

V4：1.5倍字体下真实系统可访问性树可触达开始/暂停/继续/停止；另独立测试启用已安装系统TalkBack，触摸探索实际生效，焦点+真实双击完成四项动作，关闭网络后执行，测试恢复原设置。未评估合成语音可理解性，不以普通UiAutomator点击代替TalkBack操作。3项UI、2项控制/回执、1项真实TLS客户端、1项真实TalkBack instrumentation通过；构建/Lint、Rust同步契约和既有Kotlin跨语言消息回归通过。

audio-core-v1/receipt-state-v1补充固定16k输入/核心坐标、质量缺口与已存回执查询，旧28消息语义保持；捕获时间锚定真实AudioRecord启动，不将模型加载耗时算入音频。生产主机可靠ACK、全链路整理、1000次故障续传由SYN-003继续；完整手机时间线/对话由AND-005实施，完整P0 Goal仍active。
''',encoding='utf8')
    (ROOT/'evals/modules/AND/sync.md').write_text('# Android控制和同步客户端验收\n\n隔离API35模拟器顺序运行PhoneControlTest、CaptureControlsUiTest、TalkBackTest，以及 `tools/build/verify-android-sync-client.py`。后者连接真实TLS协议测试端，ACK内容是明确的编写回复，不能算主机持久化/整理。构建命令及来源/限制见[交付记录](../../../docs/交付记录/AND-003/交付记录.md)。由 `record-android-sync-evidence.py` 检查实际成功标志并归档。\n',encoding='utf8')
    print(json.dumps(summary))

if __name__=='__main__':main()

"""Archive actual public-process/virtual-input WASAPI probes without retaining raw samples."""
from pathlib import Path
import json,hashlib,re,subprocess,shutil
ROOT=Path(__file__).resolve().parents[2]
def main():
    log=(ROOT/'.local/wac-10min-matrix.log').read_text(encoding='utf8');last=json.loads(log.splitlines()[-1]);assert last['passed']
    folder=Path(last['directory']).resolve();assert folder.is_relative_to((ROOT/'.local').resolve())
    report=json.loads((folder/'result.json').read_text(encoding='utf8'));assert report['seconds_per_configuration']==600
    assert all(row['actual_wasapi'] and row['wall_seconds']>=600 for row in [report['process'],report['muted_virtual_microphone'],*report['dual']])
    tests=(ROOT/'.local/wac-native-control-final.log').read_text(encoding='utf8',errors='replace');assert 'test result: ok. 2 passed;' in tests and 'denied_before_copy=10 physical_stop_success=10' in tests
    clippy=(ROOT/'.local/wac-clippy.log').read_text(encoding='utf8');assert 'Finished `dev`' in clippy and 'error:' not in clippy
    dest=ROOT/'docs/交付记录/WAC-001';evidence=dest/'evidence';evidence.mkdir(parents=True,exist_ok=True)
    for name in ['devices.json','result.json','process.log','microphone.log','dual-process.log','dual-microphone.log','player.json']:shutil.copyfile(folder/name,evidence/name)
    for name in ['wac-10min-matrix.log','wac-10min-input.json','wac-native-control-tests.log','wac-native-control-final.log','wac-hresult-tests.log','wac-final-smoke.log','wac-clippy.log']:
        content=(ROOT/'.local'/name).read_text(encoding='utf8',errors='replace');content='\n'.join(l for l in content.splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n';(evidence/name).write_text(content,encoding='utf8')
    pins=json.loads((ROOT/'.local/wac-10min-input.json').read_text(encoding='utf8'));source_commit='e9b551d';matches={}
    for path,expected in pins['sources'].items():
        raw=subprocess.check_output([str(ROOT/'.tools/mingit/cmd/git.exe'),'show',f'{source_commit}:{path}'],cwd=ROOT)
        matches[path]=hashlib.sha256(raw).hexdigest()==expected or hashlib.sha256(raw.replace(b'\n',b'\r\n')).hexdigest()==expected
    assert all(matches.values()),matches
    final={p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in (ROOT/'crates/capture-audio-windows/src').rglob('*.rs')}
    (evidence/'source-trace.json').write_text(json.dumps({'long_probe_source_commit':source_commit,'pinned_source_matches':matches,'long_probe_binary_sha256':pins['binary_sha256'],'final_source_sha256':final,'post_long_probe_changes':'Rust formatting, non-Send COM apartment type marker and SDK HRESULT mapping unit test; final 3x3s actual route smoke and 10 real process revocations repeated.'},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text('''# WAC-001 Windows原生音频探路

实施、自审：Codex。Windows11 build26200、WASAPI共享模式；三种配置各真实墙钟600秒：独立静音虚拟麦克风、独立公开播放器进程树回环、两轨同时。不是自然环境麦克风录音，也未启动整机混音采集。公开FLEURS源、锁定SHA和播放器PID见证据；原音尾部仅在ignored .local用于核对，不进归档/git。

进程轨44.1kHz双声道，独立和双轨均599.99秒样本、0 discontinuity；明确静音的Steam虚拟麦克风44.1kHz单声道，独立598.593秒/341次discontinuity，双轨598.983秒/225次discontinuity。虚拟输入非完整无损覆盖，所有原生间断标志均保留；普通安静不冒充流故障。首尾100ns QPC、device frame position与原格式独立，不把原轨采样号当16k模型偏移。WAC-002必须将这些间断转成精确gap及模型坐标，不能据本卡说完整持久语音管线已完成。

源范围负例：仅进程/窗口范围不能打开端点混音，实际初始化前拒绝。原生进程选取固定创建时间和句柄，复用/错误创建时间拒绝；10次真实进程回环撤权均复制前拒绝、实际Stop成功，空闲自身进程返回静音而非其他播放器声音。最终两项Native测试通过；10轮停止最大耗时约50.8ms（单次组最大，不是用户整机P95）。缺设备实际返回MissingDevice；占用、权限、失效、格式等有独立HRESULT分类，真实独占/Windows隐私总开关未在本次环境强行改变。

8个当前活动音频端点已枚举。保护声音、物理耳机/插拔、自然麦克风和独占矩阵保留未验证；当前明确支持本机进程回环、显式端点共享API及被测虚拟输入，未知路径不能注册成已验证能力。系统全混音包含全部端点声音，进程树也不等于单个窗口/浏览器标签；见[范围规范](../../../specs/windows-audio/native-capture.md)。麦克风探针只选择并暂时静音指定虚拟端点，结束恢复其原状态，不更改默认设备。

修复Rust PROPVARIANT自动析构错误释放借用blob造成的实际堆损坏：借用variant不移交释放权，异步完成器保持参数Arc到完成/超时。COM对象留在原线程；完成30分钟矩阵后只格式化代码并增加不可Send的COM apartment类型标记，最终三配置3秒实测和10次实际撤权重新通过。长测二进制/source SHA及对应e9b551d源码可核对；最终Clippy通过。

本卡完成原生探路/契约/支持矩阵，未声称WAC-002/003/004、真实Root授权和持续ASR已经完成。长时Android仍在独立运行，完整MVP Goal active。
''',encoding='utf8')
    matrix={'schema_version':1,'host':'Windows11 build26200','tested':['wasapi_shared_virtual_microphone_muted','wasapi_process_tree_loopback','simultaneous_separate_tracks','process_creation_pin','deny_before_copy','whole_endpoint_scope_denial'],'unverified':['natural_physical_microphone','headphone_bluetooth','physical_route_unplug','exclusive_owner','windows_global_privacy_toggle','protected_content'],'system_mix_window_only_grant':'denied','virtual_microphone_discontinuities_observed':True,'root_wiring_ready':False}
    path=ROOT/'specs/windows-audio/support-matrix.json';path.write_text(json.dumps(matrix,indent=2)+'\n',encoding='utf8')
    (ROOT/'evals/modules/WAC').mkdir(parents=True,exist_ok=True)
    (ROOT/'evals/modules/WAC/device-probe.md').write_text('# Windows音频原生探针\n\n`verify-windows-audio.py --seconds 600` 三配置各10分钟；显式实际NativeControl测试需要 `cargo test -p memoweave-capture-audio-windows --test native_control -- --include-ignored --nocapture`。只用公开播放器进程及静音虚拟输入；不采集自然环境。间断/未验证范围及源码对应见[交付记录](../../../docs/交付记录/WAC-001/交付记录.md)。\n',encoding='utf8')
    print(json.dumps({'configurations':3,'wall_seconds_per_configuration':600,'actual_native_revocations':10,'public_process_discontinuities':0,'virtual_microphone_discontinuities':341,'ambient_audio_persisted':False}))
if __name__=='__main__':main()

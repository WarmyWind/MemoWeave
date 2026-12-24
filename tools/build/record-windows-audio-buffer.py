"""Archive scalar public-WASAPI/SQLCipher evidence; never copy raw voice or probe keys/databases."""
from pathlib import Path
import hashlib,json,shutil,subprocess,sys
ROOT=Path(__file__).resolve().parents[2];sys.path.insert(0,str(ROOT/'tools/build'));from run import environment
def clean(source,target):
    text=source.read_text(encoding='utf8',errors='replace');target.write_text('\n'.join(l for l in text.splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n',encoding='utf8')
def main():
    final=json.loads((ROOT/'.local/wac-bounded-actual-final.log').read_text(encoding='utf8').splitlines()[-1]);assert final['passed'];folder=Path(final['folder']).resolve();assert folder.is_relative_to(ROOT/'.local')
    report=json.loads((folder/'result.json').read_text(encoding='utf8'));capture=report['capture'];assert report['actual_wasapi'] and capture['wall_ms']>=80000 and capture['native_stop_succeeded'];assert capture['budget']['peak_frames']<=30*44100 and capture['budget']['peak_bytes']<=64*1024*1024
    assert sum(g['end_frame']-g['first_frame'] for g in capture['gaps'] if g['reason']=='backpressure')+report['worker']['accepted_native_frames']==capture['frames'];assert report['sql_source_count']==report['worker']['actual_ing_accepted_sources']
    workspace=(ROOT/'.local/system-audio-workspace-tests.log').read_text(encoding='utf8',errors='replace');assert 'Doc-tests memoweave_understanding' in workspace and 'test result: FAILED' not in workspace and 'error:' not in workspace
    dest=ROOT/'docs/交付记录/WAC-002';ev=dest/'evidence';ev.mkdir(parents=True,exist_ok=True)
    for name in ['result.json','input-trace.json','independent-wav-decode.json','player.json','probe.log']:shutil.copyfile(folder/name,ev/name)
    for name in ['wac-bounded-actual.log','wac-bounded-actual-fixed.log','wac-bounded-actual-final.log','wac-native-positions.log','wac-unit-tests.log','wac-idn-clippy.log','system-audio-workspace-tests.log']:clean(ROOT/'.local'/name,ev/name)
    current={p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in (ROOT/'crates/capture-audio-windows').rglob('*.rs')};(ev/'final-source-sha256.json').write_text(json.dumps(current,indent=2)+'\n',encoding='utf8')
    env=environment()
    for args,path in [(['chunk'],'capture.schema.json'),([], 'stored-metadata.schema.json')]:
        process=subprocess.run(['cargo','run','--quiet','-p','memoweave-capture-audio-windows','--bin','capture-schema','--',*args],cwd=ROOT,env=env,capture_output=True);assert process.returncode==0,process.stderr.decode('utf8',errors='replace')[-1000:]
        (ROOT/'specs/windows-audio'/path).write_text(json.dumps(json.loads(process.stdout),ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text('''# WAC-002 分轨、时间映射、有界缓冲与真实ING

执行、自审：Codex。Windows11 build26200，Ryzen5600X；明确选择的公开FLEURS播放器进程树，44.1kHz双声道，未采自然环境麦克风或全端点混音。真实WASAPI生产pump、Rubato重采样、SQLCipher/AEAD SourceStore，不是造回执。固定最终二进制和源码SHA见input-trace；raw/WAV/数据库及探针固定测试key均仅在ignored .local，归档只含标量/公开来源元数据。

V1：16/44.1/48/96kHz双声道已知脉冲，半开16k样本数正确、峰值误差≤3样本；12kHz→16k下采样混叠衰减>40dB。真实native WAV由独立libsndfile解码，44100Hz/2声道/441000帧、最大幅度0.0503235。原rate/声道/位深、QPC及boot/单调锚和16k模型偏移分别保存；块内Evidence从0起，不将全流偏移错作块内定位。未知QPC保留Unknown发生时间，内部任一包时间错误不可被首尾正常掩盖。

V2：真实80秒采集，worker收到首块后实际阻塞60秒。最终固定版本在workspace测试并行负载下捕获3526677帧/7997包，墙钟80004ms；原轨预算峰值1323000帧=30秒、10584000字节，队列及inflight全部计入。精确QPC时间轴backpressure半开区间[1323000,3526677)，丢失2203677帧约49.97秒，未假报覆盖。持久成功1323000帧=30秒，和缺口相加等于实际捕获帧。三个来源，收尾worker耗时另29076ms；原生Stop早已成功，不等SQL/模型结束才停采。debug/并行负载下10秒块重采样最大3915ms，不是release性能承诺。较早无并行负载运行四来源、resample最大1663ms，也保留证据。

首次实际测试失败，105秒被驱动超时：Windows进程回环每包device_position实际均为0，旧buffer误拒绝后续包。原始失败与8包实际position/QPC证据保留。修复后ProcessTree显式QPC派生帧位置，保留原device_position=0和basis，至多吸收1帧量化抖动，不冒充设备提供精确帧号。端点/麦克风仍用device frame。新增实际差异回归与精确缺口测试通过；只有discontinuity标志而缺少区间证据时end=None。

V3：每个真实WASAPI片段投递10次，最终3条来源、3个不同WAV内容、稳定entity回执，没有重复来源。另独立ING测试十次重投递一条source、memory_seq只增1；保持Received/Transcript Pending，没有虚报ASR或Processed。RunOnly另测0持久来源，end_run后不可读；撤权后提交和raw读取都拒绝。

四个缓冲/DSP测试、两个ING集成测试、原生门禁/HRESULT测试通过；原生10轮撤权由WAC-001已有实测支撑。workspace全部all-features测试通过，Clippy全部targets/features通过；链接器缺调试PDB警告不影响结果。FND/POL/ING显式新增system_audio类型和独立权限，消费者ASR/身份/工作/任务/报告均更新，Schema/TS/Kotlin重建；手机SYN仍只收microphone，不放大手机音源。

本卡交付buffer/pump/ingest/resample及公开契约；预计文件名capture.rs实际按职责拆为pump.rs和ingest.rs。Root授权UI、WTS锁屏、物理插拔、2h联合性能分别仍待WAC-003/004及OPS，不据本卡宣称MVP完成。
''',encoding='utf8')
    print(json.dumps({'actual_wasapi':True,'actual_ing_sources':report['sql_source_count'],'peak_seconds':capture['budget']['peak_frames']/44100,'archived_raw_audio':False}))
if __name__=='__main__':main()

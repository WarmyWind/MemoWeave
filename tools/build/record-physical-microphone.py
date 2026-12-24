"""Freeze the physical phone speaker -> USB microphone -> local ASR smoke."""
from pathlib import Path
import hashlib,json
ROOT=Path(__file__).resolve().parents[2]
def main():
    out=ROOT/'evals/modules/WAC/evidence-progress/physical-microphone';out.mkdir(parents=True,exist_ok=True)
    actual=json.loads((ROOT/'artifacts/audio/physical-microphone.json').read_text(encoding='utf8'))
    playback=json.loads((ROOT/'.local/physical-microphone/playback.json').read_text(encoding='utf8'))
    binary=json.loads((ROOT/'artifacts/audio/physical-microphone-binary.json').read_text(encoding='utf8'))
    assert actual['actual_microphone'] and actual['phone_speaker_public_playback'] and actual['observed']['recognized_units']>0
    assert actual['stopped']['input_stopped'] and not actual['stopped']['cleanup_pending']
    assert playback['physical_phone_browser'] and playback['playing_event'] and playback['ended_event'] and playback['not_pcm_injection']
    assert len(playback['public_inputs'])==10
    assert hashlib.sha256((ROOT/binary['path']).read_bytes()).hexdigest()==binary['sha256']
    for name,value in [('actual.json',actual),('playback.json',playback),('test-binary.json',binary)]:
        (out/name).write_text(json.dumps(value,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    first=ROOT/'.local/physical-microphone/first-stop-pending.json'
    (out/'first-stop-pending.json').write_bytes(first.read_bytes())
    for name,src in [('test.log','.local/physical-microphone/pc-test.log'),('controller.log','.local/1115-phone-speaker.log'),('player.log','.local/physical-microphone/phone-player.log')]:
        (out/name).write_bytes((ROOT/src).read_bytes())
    sources=['crates/app-runtime/tests/physical_microphone.rs','tools/build/phone-audio-speaker.py','evals/modules/WAC/phone-player-cdp.cjs']
    (out/'source-sha256.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in sources},indent=2)+'\n',encoding='utf8')
    p=ROOT/'docs/任务卡/_data/WAC.json';cards=json.loads(p.read_text(encoding='utf8'))
    for c in cards:
        if c['id']=='WAC-005':c['status']='in_progress'
    p.write_text(json.dumps(cards,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    p=ROOT/'docs/交付记录/WAC-005/交付记录.md';p.parent.mkdir(parents=True,exist_ok=True)
    p.write_text('''# WAC-005 实体麦克风短时验证

2026-11-15；实施/自审Codex。手机Chrome经同局域网播放10条SHA锁定公开AISHELL片段，电脑实际选择Microphone (ATR USB microphone)，同一默认Root实际WASAPI→ING/RET/STO/UND、本地Silero/SenseVoice。不是PCM注入或进程回环。输入、二进制、模型路线与实测见[冻结证据](../../../evals/modules/WAC/evidence-progress/physical-microphone/actual.json)。

实际约55.84秒，2672928原生帧、7份保存片段、7个识别单元、1个观察聚合、处理失败0；结束时有12个gap interval，保留缺口，不宣称全覆盖。单次模型准备约5002ms；停止请求返回5.26ms仍为cleanup_pending，真实结束/等待清理合计36.73ms，未把发出停止请求当停止完成。这些单次值不是p95或十分钟性能。

首次真实运行已得到4识别单元，但测试错误地把停止后的首个Pending状态要求为Stopped而失败。原结果保留；按既有异步停止协议等待实际input_stopped/cleanup_pending清零后，重跑相同10条公开输入通过。未修改来源内容迎合识别结果。原手机播放器首次UI树未就绪，改为仅操作本次公开测试标签的Android Chrome CDP；结束暂停并关闭该标签，撤销本次ADB端口转发，未关闭用户其他标签。

状态in_progress：已证明短时实体收音和本地识别/停止，未证明CER、关键字段正确、物理拔插恢复或十分钟CPU/RSS/延迟性能，整卡未接受。
''',encoding='utf8')
    print(json.dumps({'physical_microphone_passed':True,'public_inputs':10,'recognized_units':actual['observed']['recognized_units'],'stop_request_ms':actual['stop_request_ms'],'actual_stopped_ms':actual['stop_ms'],'gaps':actual['stopped']['gap_intervals'],'card_accepted':False}))
if __name__=='__main__':main()

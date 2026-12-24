"""Record real-device progress without accepting untested acoustic/sync scope."""
from pathlib import Path
import hashlib,json
ROOT=Path(__file__).resolve().parents[2]
def main():
    src=ROOT/'.local/physical-phone';out=ROOT/'evals/modules/AND/evidence-progress/physical-phone';out.mkdir(parents=True,exist_ok=True)
    actual=json.loads((src/'result.json').read_text(encoding='utf8'))
    assert actual['passed'] and actual['physical_audio_record'] and len(actual['checks'])==7
    assert all(c['passed'] for c in actual['checks'])
    (out/'actual.json').write_text(json.dumps(actual,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    for name in ['first-launch','recording','stopped']:(out/(name+'.png')).write_bytes((src/(name+'.png')).read_bytes())
    (out/'first-cold-window-not-ready.json').write_bytes((src/'first-six-checks-result.json').read_bytes())
    (out/'source-sha256.json').write_text(json.dumps({'tools/build/phone-physical-smoke.py':hashlib.sha256((ROOT/'tools/build/phone-physical-smoke.py').read_bytes()).hexdigest()},indent=2)+'\n',encoding='utf8')
    p=ROOT/'docs/任务卡/_data/AND.json';cards=json.loads(p.read_text(encoding='utf8'))
    for c in cards:
        if c['id']=='AND-006':c['status']='in_progress'
    p.write_text(json.dumps(cards,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    p=ROOT/'docs/交付记录/AND-006/交付记录.md';p.parent.mkdir(parents=True,exist_ok=True)
    p.write_text('''# AND-006 真实手机基础验证

2026-11-15；实施/自审Codex。实际设备23049RAD8C、Android15/API35；用户已接USB并明确授权真机测试。APK SHA-256及不含序列号明文的设备记录见[实际证据](../../../evals/modules/AND/evidence-progress/physical-phone/actual.json)。

七项实际检查通过：安装哈希一致、启动不自动录音、明确按钮和系统权限后AudioRecord计数推进、后台4→9秒、暂停10秒计数保持、恢复、停止与PC回执零、冷开无服务/不恢复录音（安装与启动合并为一项）。这是短时真机流程，不是自然语音质量、长时性能或端间同步通过。

设备曾返回INSTALL_FAILED_USER_RESTRICTED；用户手动安装后实际核对同一APK，不绕过系统安装限制。首次安全锁屏不读取其他界面；后续已解锁。前六项通过后冷启动首次读取窗口过早而失败，保留记录；仅补跑冷启动等待及实际无ServiceRecord检查，未重复全部录音，也不改写成一次完整连续七项运行。

状态in_progress。公开声学材料的手机收音/缓存、拒绝权限、OEM长期限制与多端同步等仍待验证，未接受整卡。所有录音已明确停止，手机保留真实缓存，不清除应用或其他资料。
''',encoding='utf8')
    print(json.dumps({'physical_phone_checks':7,'accepted':False,'card':'AND-006'}))
if __name__=='__main__':main()

"""Thirty-minute wall-clock AudioRecord/FGS emulator probe; no host audio recording."""
from pathlib import Path
import importlib.util
import json
import re
import time

ROOT=Path(__file__).resolve().parents[2]
spec=importlib.util.spec_from_file_location('android_probe',ROOT/'tools/build/android-probe.py')
p=importlib.util.module_from_spec(spec);spec.loader.exec_module(p)
DEST=ROOT/'.local/android-endurance';DEST.mkdir(parents=True,exist_ok=True)


def measure():
    p.shell('input','keyevent','224');p.shell('input','keyevent','82');p.launch()
    xml=p.tree();text=' '.join(n.get('text','') for n in xml.iter('node'))
    matched=re.search(r'输入时长 (\d+) 秒',text);assert matched,text
    assert '正在收音' in text or '环境安静' in text,text
    p.shell('input','keyevent','3');p.shell('input','keyevent','223')
    return int(matched[1])


def main():
    p.shell('am','force-stop',p.PACKAGE)
    for permission in ['android.permission.RECORD_AUDIO','android.permission.POST_NOTIFICATIONS']:p.shell('pm','grant',p.PACKAGE,permission)
    p.launch();p.click('开始收音');time.sleep(1)
    start=time.monotonic();rows=[]
    for index in range(7):
        target=start+index*300
        while time.monotonic()<target:time.sleep(min(1,target-time.monotonic()))
        seconds=measure();elapsed=time.monotonic()-start
        services=p.shell('dumpsys','activity','services',p.PACKAGE);assert 'isForeground=true' in services
        memory=p.shell('dumpsys','meminfo',p.PACKAGE)
        pss=re.search(r'TOTAL PSS:\s+(\d+)',memory)
        row={'elapsed_seconds':elapsed,'input_seconds':seconds,'foreground':True,'total_pss_kib':int(pss[1]) if pss else None}
        rows.append(row);(DEST/'progress.json').write_text(json.dumps(rows,indent=2)+'\n',encoding='utf8')
        print(json.dumps(row),flush=True)
    p.shell('input','keyevent','224');p.shell('input','keyevent','82');p.launch();p.click('停止收音');time.sleep(.5);p.no_capture()
    elapsed=time.monotonic()-start;ratio=(rows[-1]['input_seconds']-rows[0]['input_seconds'])/(rows[-1]['elapsed_seconds']-rows[0]['elapsed_seconds'])
    result={'wall_seconds':elapsed,'samples':rows,'coverage_ratio_by_input_samples':ratio,'passed':.98<=ratio<=1.02,'scope':'API35 emulator AudioRecord+FGS; host mic disabled; not speech, battery, OEM or natural phone quality'}
    (DEST/'result.json').write_text(json.dumps(result,indent=2)+'\n',encoding='utf8');assert result['passed'],result


if __name__=='__main__':main()

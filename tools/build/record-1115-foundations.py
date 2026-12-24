"""Freeze the limited graph/notification/permission module acceptance evidence."""
from pathlib import Path
import hashlib,json,re,subprocess,time
import psutil
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/OPS/evidence-progress/1115-foundations'
OUT.mkdir(parents=True,exist_ok=True)

def clean(p):
    return '\n'.join(l for l in p.read_text(encoding='utf8',errors='replace').splitlines() if not any(v in l for v in ['LNK4099','sqlcipher_mlock','libopenssl_sys','linker stdout:']))+'\n'

def main():
    binary=max((ROOT/'target/debug/deps').glob('projection-*.exe'),key=lambda p:p.stat().st_mtime)
    log=ROOT/'.local/1115-graph-rss.log'
    with log.open('w',encoding='utf8') as output:
        child=subprocess.Popen([str(binary),'ten_thousand_node_read_projection_is_bounded_and_measured','--exact','--nocapture'],stdout=output,stderr=subprocess.STDOUT,cwd=ROOT)
        rss=[]
        process=psutil.Process(child.pid)
        while child.poll() is None:
            try:rss.append(process.memory_info().rss)
            except psutil.Error:break
            time.sleep(.02)
        assert child.wait()==0
    measurements=clean(log)
    assert 'GRAPH_PERF' in measurements and rss
    (OUT/'graph-rss.log').write_text(measurements,encoding='utf8')
    for name in ['1115-graph-notice-tests','1115-permissions-tests','1115-new-modules-clippy','1115-root-tests','1115-graph-native']:
        s=clean(ROOT/f'.local/{name}.log')
        assert 'test result: FAILED' not in s and '\nerror:' not in s and 'error[' not in s,name
        (OUT/f'{name}.log').write_text(s,encoding='utf8')
    native=json.loads((ROOT/'artifacts/desktop/graph-notice-native.json').read_text(encoding='utf8'))
    assert len(native['checks'])==10 and all(c['passed'] for c in native['checks']) and not native['page_errors']
    assert hashlib.sha256((ROOT/native['binary_file']).read_bytes()).hexdigest()==native['binary_sha256']
    (OUT/'native.json').write_text(json.dumps(native,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    for name in ['graph','notifications']:
        (OUT/f'{name}.png').write_bytes((ROOT/f'artifacts/desktop/graph-notice-native-{name}.png').read_bytes())
    values=sorted(rss)
    match=re.search(r'p50_ms=([0-9.]+) p95_ms=([0-9.]+)',measurements)
    metrics=dict(graph_nodes=10000,graph_edges=19998,graph_runs=30,graph_debug=True,graph_p50_ms=float(match[1]),graph_p95_ms=float(match[2]),graph_rss_samples=len(rss),graph_process_rss_p95_mib=values[min(len(values)-1,int(len(values)*.95))]/2**20,graph_process_rss_peak_mib=max(rss)/2**20,
        module_tests=11,session_permission_tests=4,permission_matrix_cells=27,root_ordinary_executions=sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',clean(ROOT/'.local/1115-root-tests.log')))),native_checks=10,
        accepted=['GRA-001','GRA-002','NTF-001','NTF-002','POL-005'],not_accepted=['GRA-003','GRA-004','NTF-003','NTF-004','UIW-009','UIW-010'],MVP_complete=False,
        limits='Synthetic graph scale, real Core module tests; native uses an authored Win32 note and actual WGC/OCR/Qwen. No natural assignment, business-event navigation, all-producer notifications or system Toast acceptance. Screenshots retain the first native layout; subsequent auto-centering is a presentation-only follow-up.')
    (OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8')
    source_paths=['crates/memory-graph/src/lib.rs','crates/memory-graph/tests/projection.rs','crates/notifications/src/lib.rs','crates/notifications/tests/center.rs','crates/policy/src/session_permissions.rs','crates/policy/tests/session_permissions.rs']
    (OUT/'source-sha256.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in source_paths},indent=2)+'\n',encoding='utf8')
    descriptions={
        'GRA-001':['事件/人物/文档/录音/转录/图片信封往返，未知人物不发明绑定。','重复/悬空/自环/非法证据及未知字段拒绝；空图可用。','300节点/600边上限和显式截断；读取前后策略/删除代际核对。'],
        'GRA-002':['实际投影提供两跳邻域、稳定排序和证据键。','无权人物及两端边先移除，不能作为隐藏桥；在途撤权拒读。','10000节点/19998边，30次热debug投影及独立进程RSS见指标；不称默认应用SLA。'],
        'NTF-001':['6类来源/8类处理状态与封闭标题/动作，稳定任务和尝试ID。','终态不被迟到运行覆盖；新尝试不受旧尝试影响。','10000次进度归并为一条；容量溢出显式计数，未读失败保留。'],
        'NTF-002':['8线程200任务各50更新，10000次实际归并，200条独立结果。','关闭失败后新尝试重新显示且未读；已读成功先回收。','结构拒绝原始异常/凭据字段，进度分子大于分母拒绝。'],
        'POL-005':['三档×9影响类型共27格逐格验证，基础权限独立。','参数改变/重复消费/跨会话/撤权/过期/档位变更/时钟倒退均拒绝旧票据。','完全访问仍受真实来源许可与后端控制能力约束；模型批准字段拒绝。'],
    }
    for cid,checks in descriptions.items():
        mid=cid[:3];p=ROOT/'docs/任务卡/_data'/f'{mid}.json';cards=json.loads(p.read_text(encoding='utf8'))
        for card in cards:
            if card['id']==cid:card['status']='done'
        p.write_text(json.dumps(cards,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
        record=ROOT/'docs/交付记录'/cid/'交付记录.md';record.parent.mkdir(parents=True,exist_ok=True)
        lines=[f'# {cid} 模块交付记录','','实施/自审：Codex；2026-11-15（Asia/Shanghai）。产品V1.4/技术V0.2/UX V0.5。Windows11、Rust1.99.1，真实模块实现；受控契约真值，不冒充自然业务准确率。','','| 指标 | 实测结果 |','| --- | --- |']
        lines += [f'| V{i} | {v} |' for i,v in enumerate(checks,1)]
        lines += ['','源码hash、测试日志、实际次数与性能见[冻结证据](../../../evals/modules/OPS/evidence-progress/1115-foundations/metrics.json)。严格Clippy通过。', '', '本卡范围内通过，状态done。图谱真实业务事件往返、全部通知生产者、Pi实际执行门与系统通知分别由后续卡验收；模块通过不代表相关界面或整个MVP通过。','']
        record.write_text('\n'.join(lines),encoding='utf8')
    for mid,ids in {'GRA':['GRA-003'],'NTF':['NTF-003'],'UIW':['UIW-009','UIW-010']}.items():
        p=ROOT/'docs/任务卡/_data'/f'{mid}.json';cards=json.loads(p.read_text(encoding='utf8'))
        for c in cards:
            if c['id'] in ids:c['status']='in_progress'
        p.write_text(json.dumps(cards,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
        for cid in ids:
            p=ROOT/'docs/交付记录'/cid/'交付记录.md';p.parent.mkdir(parents=True,exist_ok=True)
            p.write_text(f'# {cid} 实施中记录\n\n2026-11-15：默认应用已接有界真实采集观察图谱与后台交办分析通知。实际WebView2十项通过，见[冻结证据](../../../evals/modules/OPS/evidence-progress/1115-foundations/metrics.json)。\n\n状态in_progress：尚缺真实业务事件/完整人物事实联动、大图界面及全部通知生产者/故障检查，不能据此接受整卡。\n',encoding='utf8')
    print(json.dumps(metrics))

if __name__=='__main__':main()

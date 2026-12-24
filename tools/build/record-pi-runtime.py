"""Archive actual Pi/local-model evidence and accept only the runtime cards."""
from pathlib import Path
import hashlib,json
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/AGT/evidence/runtime'
OUT.mkdir(parents=True,exist_ok=True)
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def log(p):
    b=p.read_bytes()
    return b.decode('utf-16' if b[:2] in (b'\xff\xfe',b'\xfe\xff') else 'utf8')
def main():
    actual=json.loads((ROOT/'artifacts/agent/local-pi.json').read_text(encoding='utf8'))
    assert len(actual['checks'])==4 and all(c['passed'] for c in actual['checks'])
    assert actual['source_sha256']==sha(ROOT/'workers/agent/host.mjs')
    assert actual['package_versions']=={'pi_agent_core':'1.5.2','pi_ai':'1.5.2'}
    tests=log(ROOT/'.local/1115-pi-host-tests.log')
    assert '# pass 7' in tests and '# fail 0' in tests
    (OUT/'actual.json').write_text(json.dumps(actual,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    (OUT/'host-tests.log').write_text(tests,encoding='utf8')
    (OUT/'local.log').write_text(log(ROOT/'.local/1115-pi-local.log'),encoding='utf8')
    # Keep the first harness reporting failure; never reinterpret it as a pass.
    failure=ROOT/'artifacts/agent/local-pi-failure.json'
    if failure.exists():(OUT/'first-reporting-failure.json').write_bytes(failure.read_bytes())
    sources=['workers/agent/host.mjs','workers/agent/protocol.mjs','workers/agent/package.json','workers/agent/package-lock.json','workers/agent/test/protocol.test.mjs','workers/agent/test/host.test.mjs','evals/modules/AGT/local-pi.mjs']
    (OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in sources},indent=2)+'\n',encoding='utf8')
    node=json.loads((ROOT/'.tools/agent-node/install.json').read_text(encoding='utf8'))
    metrics={'accepted':['AGT-001','AGT-002'],'ordinary_tests':7,'actual_checks':4,'setup_ms':actual['setup_ms'],'work_including_cancel_ms':actual['work_ms'],'cancel_waiting_tool_ms':actual['cancel_ms'],'pi_version':'1.5.2','node':node,'tool_is_controlled_fixture':True,'production_root_agent_connected':False,'MVP_complete':False}
    (OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8')
    p=ROOT/'docs/任务卡/_data/AGT.json';cards=json.loads(p.read_text(encoding='utf8'))
    for card in cards:
        if card['id'] in metrics['accepted']:
            card['status']='done';card['outputs']=['workers/agent/','specs/agent/','evals/modules/AGT/']
    p.write_text(json.dumps(cards,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    descriptions={
        'AGT-001':['JSONL闭合协议、分块UTF8、未知字段/命令、256KiB超限输入与本地模型地址限制均通过。','实际Qwen产生memory_search工具调用，由管道返回明确受控工具结果；worker不持主库和工具执行权。','真实Pi工具等待取消结清，单独故障测试确认shutdown后实际进程退出；版本1.5.2和依赖integrity固定。'],
        'AGT-002':['实际Pi agent-core和pi-ai驱动本地Qwen回答，单次准备/工作耗时见冻结指标，不冒充p95。','不存在模型服务时明确failed，无假正文；初始化拒绝外部地址和凭据字段。','在实际模型等待工具时取消，待回调终止；重开/退出与上下文/轮次/工具调用/输出上限已约束。'],
    }
    for cid,items in descriptions.items():
        p=ROOT/'docs/交付记录'/cid/'交付记录.md';p.parent.mkdir(parents=True,exist_ok=True)
        lines=[f'# {cid} Pi运行时交付记录','','2026-11-15；实施/自审Codex。Windows11、项目私有Node22.23.5、实际Pi1.5.2、本地Qwen3-4B-Q4_K_M/llama-server。','','| 指标 | 实测 |','| --- | --- |']+[f'| V{i} | {text} |' for i,text in enumerate(items,1)]
        lines+=['','[实际指标与版本](../../../evals/modules/AGT/evidence/runtime/metrics.json)、[协议](../../../specs/agent/stdio-v1.md)。七项普通检查和四项真实检查通过。首次实际运行功能检查通过但报告用readFileSync读2.5GB模型失败；已改分块SHA，保留首次失败并实际重跑。','','仅接受独立协议/运行时卡。工具返回是明确编写的受控测试真值，不是已接RET的真实记忆；生产Root、POL-006/AGT-003执行门、默认对话/配置和外部模型仍待后续卡。无自然业务质量或MVP完成结论。','']
        p.write_text('\n'.join(lines),encoding='utf8')
    print(json.dumps(metrics))
if __name__=='__main__':main()

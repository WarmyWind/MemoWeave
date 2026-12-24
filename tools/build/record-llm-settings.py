"""Freeze verified LLM configuration evidence; never accept unfinished Agent work."""
from pathlib import Path
import hashlib,json
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/MDL/evidence/llm-settings'
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def log(p):
    b=p.read_bytes();s=b.decode('utf-16' if b[:2] in (b'\xff\xfe',b'\xfe\xff') else 'utf8')
    return '\n'.join(x for x in s.splitlines() if not any(k in x for k in ['LNK4099','libopenssl_sys','sqlcipher_mlock','linker stdout:']))+'\n'
def main():
    source=ROOT/'artifacts/desktop/llm-settings-native.json';actual=json.loads(source.read_text(encoding='utf8'))
    assert len(actual['checks'])==8 and all(c['passed'] for c in actual['checks']) and not actual['page_errors']
    latest=ROOT/'.local/1115-llm-native-final.log';text=log(latest)
    assert all('PASS '+c['name'] in text for c in actual['checks']) and source.stat().st_mtime_ns>=latest.stat().st_mtime_ns-2_000_000_000
    assert sha(ROOT/actual['binary_file'])==actual['binary_sha256']
    assert actual['actual_local_qwen'] and all(r['public_ping'] for r in actual['requests'])
    assert 7500<=actual['metrics']['timeout_ms']<12500
    files={'native.log':'.local/1115-llm-native-final.log','node-protocol-tests.log':'.local/1115-llm-probe-node-tests.log','settings-and-path-tests.log':'.local/1115-llm-final-tests.log','root-tests.log':'.local/1115-llm-root-tests.log','clippy.log':'.local/1115-llm-clippy.log','native-build.log':'.local/1115-llm-native-build.log','frontend-build.log':'.local/1115-llm-ui-build.log'}
    OUT.mkdir(parents=True,exist_ok=True)
    for dest,original in files.items():
        text=log(ROOT/original)
        if dest=='node-protocol-tests.log':assert '# pass 5' in text and '# fail 0' in text
        if dest=='root-tests.log':assert 'test result: ok. 2 passed; 0 failed;' in text
        if dest=='settings-and-path-tests.log':assert 'test result: ok. 4 passed; 0 failed;' in text and 'canonical_unicode_disk_path' in text
        if dest in ('clippy.log','native-build.log'):assert 'Finished `dev` profile' in text
        (OUT/dest).write_text(text,encoding='utf8')
    (OUT/'actual.json').write_text(json.dumps(actual,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    for p in (ROOT/'.local').glob('1115-llm-native-*-failure.*'):
        (OUT/p.name).write_text(log(p) if p.suffix=='.log' else p.read_text(encoding='utf8'),encoding='utf8')
    for name in ['llm-settings-local-connected.png','llm-settings-cold-restored.png']:(OUT/name).write_bytes((ROOT/'artifacts/desktop'/name).read_bytes())
    sources=['crates/model-gateway/src/llm_settings.rs','crates/model-gateway/src/pi_probe.rs','crates/model-gateway/tests/llm_settings.rs','crates/app-runtime/src/desktop_llm.rs','crates/app-runtime/tests/desktop_llm.rs','crates/app-runtime/src/desktop_root.rs','crates/desktop-api/src/lib.rs','workers/agent/probe.mjs','workers/agent/test/probe.test.mjs','apps/windows/src/features/settings/LlmSettingsPane.tsx','apps/windows/src/features/settings/settings.css','evals/modules/UIW/llm-settings-native.cjs','specs/models/pi-runtime.json']
    (OUT/'source-sha256.json').write_text(json.dumps({s:sha(ROOT/s) for s in sources},indent=2)+'\n',encoding='utf8')
    metrics={'accepted':['MDL-005'],'rust_settings_tests':4,'rust_path_tests':1,'rust_default_root_tests':2,'node_protocol_tests':5,'actual_native_checks':8,'native':actual['metrics'],'observed_diagnostic_requests':len(actual['requests']),'only_fixed_public_diagnostic_text':True,'external_authenticated_positive_tested':False,'production_Pi_agent_connected':False,'MVP_complete':False}
    (OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8')
    p=ROOT/'docs/任务卡/_data/MDL.json';cards=json.loads(p.read_text(encoding='utf8'));next(c for c in cards if c['id']=='MDL-005')['status']='done';p.write_text(json.dumps(cards,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    receipt=ROOT/'docs/交付记录/MDL-005/交付记录.md';receipt.parent.mkdir(parents=True,exist_ok=True)
    receipt.write_text('''# MDL-005 Pi LLM配置与凭据保护交付记录

2026-11-15；实施与自审Codex。真实Windows默认Root、WebView2、DPAPI/ProtectedDocument、Pi-ai1.5.2、私有Node22.23.5及本地Qwen3-4B。

| 指标 | 结果 |
| --- | --- |
| V1 保存/检测/恢复 | 原生界面保存提供方/地址/模型；实际Pi API向本地Qwen发送固定公开短句并收到响应；本机无密钥也通过。外部HTTPS配置保存/真实应用重开保持模型与受保护密钥状态，回读只有掩码。未使用真实外部付费账号作成功连接测试。 |
| V2 URL/错误密钥/超时 | 四项存储测试覆盖非法URL、修订冲突、改站点解除旧凭据、损坏配置保护；五项Node协议测试含固定提示、401、禁止重定向和两个实际Pi API适配器。原生坏密钥不回显服务端错误，实际挂起连接单次超时且无暗中重试，取消等待拥有的进程退出。 |
| V3 未授权背景出网 | 保存/重开后记忆、采集、Agent均未开启；受控本地诊断端逐请求核对仅固定公开提示、无tools或工作正文。外部缺密钥检测返回0请求，配置自身不产生后台模型调用。后续正常Agent调用仍须经过来源/会话/出口授权。 |

[冻结指标](../../../evals/modules/MDL/evidence/llm-settings/metrics.json)、[真实原生结果及请求摘要](../../../evals/modules/MDL/evidence/llm-settings/actual.json)、[契约](../../../specs/models/llm-settings.md)。7项Rust测试、5项Node协议测试、8项真实原生检查、前端构建与严格Clippy通过。耗时为单次诊断/取消/冷启动，不冒充p95。

只接受配置、凭据和显式连接诊断这一卡。默认Pi对话、正常工作工具、三档执行批准、技能与真实交付由后续AGT/POL/UIW卡继续；连接通过不代表这些已就绪。外部配置可恢复不等于真实外部账号调用已验证。首轮误用旧构建的原生失败及Node不兼容Windows verbatim路径的失败均保留，修正后实际重跑。
''',encoding='utf8')
    print(json.dumps(metrics))
if __name__=='__main__':main()

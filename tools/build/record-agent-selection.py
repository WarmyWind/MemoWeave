"""Freeze verified Agent choice and local Pi/Codex execution; accept only its two cards."""
from pathlib import Path
import hashlib
import json

ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/MDL/evidence/agent-selection'


def sha(path):
    h=hashlib.sha256()
    with path.open('rb') as stream:
        for block in iter(lambda:stream.read(1024*1024),b''):h.update(block)
    return h.hexdigest()


def clean(path):
    body=path.read_bytes();text=body.decode('utf-16' if body[:2] in (b'\xff\xfe',b'\xfe\xff') else 'utf8')
    return '\n'.join(line for line in text.splitlines() if not any(word in line for word in ('LNK4099','libopenssl_sys','sqlcipher_mlock','linker stdout:')))+'\n'


def main():
    artifact=ROOT/'artifacts/desktop/agent-selection-native.json'
    native=json.loads(artifact.read_text(encoding='utf8'))
    log=ROOT/'.local/1115-agent-selection-native.log'
    assert len(native['checks'])==8 and all(c['passed'] for c in native['checks']) and not native['page_errors']
    assert all('PASS '+c['name'] in clean(log) for c in native['checks'])
    assert artifact.stat().st_mtime_ns>=log.stat().st_mtime_ns-2_000_000_000
    assert sha(ROOT/native['binary_file'])==native['binary_sha256']
    assert native['actual_installed_codex'] and native['actual_pi'] and native['isolated_codex_home']
    assert any(b.get('kind')=='paragraph' and 'Codex代理已连接' in b.get('text','') for b in native['metrics']['codex_answer']['blocks'])
    assert native['visible_answer_verified'] is True
    assert native['selection']['choice']['backend']=='codex'
    binding=native['selection']['choice']['binding']
    assert '代理 安装目录' in binding['executable'] and sha(Path(binding['executable']))==binding['executable_sha256']
    assert binding['provider']=='memoweave_local' and binding['model']=='changed-local-model'
    assert native['model_sha256']=='7485fe6f11af29433bc51cab58009521f205840f5b4ae3a32fa7f92e8534fdf5'
    OUT.mkdir(parents=True,exist_ok=True)
    logs={
        'selection-store.log':('.local/1115-agent-selection-store-tests.log',['test result: ok. 3 passed;']),
        'root-selection.log':('.local/1115-agent-selection-root-tests.log',['test result: ok. 3 passed;']),
        'bridge-faults.log':('.local/1115-agent-selection-exe-tests.log',['test result: ok. 3 passed;']),
        'context-regression.log':('.local/1115-agent-selection-context-tests.log',['test result: ok. 11 passed; 0 failed; 5 ignored;']),
        'binding-and-schema.log':('.local/1115-agent-binding-tests.log',['Ran 5 tests','\nOK\n']),
        'actual-local-format.log':('.local/1115-agent-local-format.log',['"nonempty_correct_paragraph": true','"schema_verified": true']),
        'native.log':('.local/1115-agent-selection-native.log',['PASS '+c['name'] for c in native['checks']]),
        'clippy.log':('.local/1115-agent-selection-clippy.log',['Finished `dev` profile']),
        'frontend-build.log':('.local/1115-agent-selection-ui-build.log',['built in']),
        'native-build.log':('.local/1115-agent-selection-native-build.log',['Finished `dev` profile']),
    }
    for name,(source,markers) in logs.items():
        body=clean(ROOT/source);assert all(marker in body for marker in markers),source
        (OUT/name).write_text(body,encoding='utf8')
    (OUT/'native.json').write_text(json.dumps(native,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    format_probe=json.loads((ROOT/'artifacts/execution/local-codex-report.json').read_text(encoding='utf8'))
    assert not format_probe['source_data_authorization_claim']
    (OUT/'actual-local-format.json').write_text(json.dumps(format_probe,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    (OUT/'agent-selection-codex-answer.png').write_bytes((ROOT/'artifacts/desktop/agent-selection-codex-answer.png').read_bytes())
    for name in ['1115-agent-selection-unit-variant-failure.log','1115-agent-selection-first-failure.json','1115-agent-selection-bind-failure.json','1115-agent-selection-model-failure.json','1115-agent-selection-large-file-recording-failure.json']:
        path=ROOT/'.local'/name
        if path.exists():(OUT/name).write_text(clean(path),encoding='utf8')
    paths=['crates/model-gateway/src/agent_selection.rs','crates/model-gateway/src/agent_discovery.rs','crates/model-gateway/tests/agent_selection.rs','crates/app-runtime/src/desktop_root_selection.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_root_agent.rs','crates/app-runtime/src/desktop_agent.rs','crates/app-runtime/src/desktop_discovery.rs','crates/app-runtime/src/desktop_pi.rs','crates/app-runtime/src/codex_dispatch.rs','crates/app-runtime/tests/desktop_selection.rs','crates/execution/src/adapters/codex.rs','crates/desktop-api/src/lib.rs','workers/execution/bridge.py','workers/execution/handshake.py','workers/execution/codex_appserver.py','workers/execution/discover.py','apps/windows/src/bridge.ts','apps/windows/src/features/settings/ExternalAgentsPane.tsx','apps/windows/src/features/chat/ConversationPane.tsx','apps/windows/src/features/chat/BuiltinChatPane.tsx','apps/windows/src/features/chat/ChatPane.tsx','evals/modules/MDL/agent_binding.py','evals/modules/UIW/agent-selection-native.cjs']
    paths+=['crates/execution/tests/bridge_faults.rs','evals/faults/fake_codex_bridge.py','evals/modules/EXE/local_codex_report.py','evals/modules/EXE/local-codex-report.cjs']
    (OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in paths},indent=2)+'\n',encoding='utf8')
    metrics={'accepted':['MDL-006','UIW-014'],'rust_tests':20,'python_binding_and_schema_tests':5,'native_checks':8,'additional_actual_local_format_case':1,'native':native['metrics'],'actual_Qwen_in_both_agents':True,'isolated_copy_of_installed_Codex':True,'global_configuration_modified':False,'external_computer_file_tools_complete':False,'p95_or_release_build_SLA':False,'MVP_complete':False}
    (OUT/'metrics.json').write_text(json.dumps(metrics,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    for module,ids in {'MDL':['MDL-006'],'UIW':['UIW-014']}.items():
        path=ROOT/f'docs/任务卡/_data/{module}.json';cards=json.loads(path.read_text(encoding='utf8'))
        for card in cards:
            if card['id'] in ids:card['status']='done'
        path.write_text(json.dumps(cards,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
        for cid in ids:
            receipt=ROOT/f'docs/交付记录/{cid}/交付记录.md';old=receipt.read_text(encoding='utf8')
            old=old.replace('进行中，未接受整卡。','当前状态：已验收（2026-11-15，正文验收复核通过）。下文保留早期增量、撤回与复核记录，最终证据见末尾。',1)
            receipt.write_text(old,encoding='utf8')
            if '代理选择与真实本地双适配器' not in old:
                receipt.write_text(old+'''
## 2026-11-15 代理选择与真实本地双适配器

本卡本轮接受。MDL提供受保护的代理选择/CAS修订与原生程序、SHA、版本、协议、模型配置绑定；OPS把设置选择接到实际会话路由；UIW支持Pi/Codex切换、单独的外部问题授权、冷恢复和配置不匹配时拒绝。选择不自动开启记忆、采集或外部问题发送，不复制第三方凭据。未知/未装CLI不会伪装成可用代理，外部三档工具执行仍明确禁用。

20项Rust检查、5项真实程序绑定/生成约束检查、8项真实桌面检查及严格Clippy、前后端构建通过。实际安装的Codex.exe按相同SHA复制到含中文/空格的私有测试目录，通过真实协议启动；测试私有CODEX_HOME只配置到本机Qwen Responses服务，Pi也使用同一真实本地Qwen。没有改用户全局Codex配置，不以静态返回代替模型。旧Pi批准、在途Codex回答、过期选择和变化后的模型配置均被阻断；冷启动恢复实际选择，无静默改回Pi。

保留了首次枚举未知字段、传输提供方写死OpenAI、模型捏造引用编号和大文件证据哈希失败。修正提供方绑定，生成约束仅允许实际Q1/C1/S标签，Core独立引用检查不放宽。回答指令保留C1工作事实，避免把内部元数据当问题回答。文件摘要采用分块读取，不把2.5GB模型读入单个Buffer。

[冻结指标](../../../evals/modules/MDL/evidence/agent-selection/metrics.json)、[逐项原生证据](../../../evals/modules/MDL/evidence/agent-selection/native.json)、[实现及验收映射](../../../specs/agent/agent-selection.md)。首次绑定包含2.5GB词表模型完整性核验，按一次debug实测记录；重复选择复用已核对组件并重新握手，不把此耗时当推理p95。外部电脑/文件工具、统一交付及完整权限门仍由AGT/POL/EXE剩余卡负责；本卡接受不代表MVP完成。
''',encoding='utf8')
            current=receipt.read_text(encoding='utf8')
            if '正文验收复核通过' not in current:
                receipt.write_text(current+'''
## 2026-11-15 正文验收复核通过

在非空段落、预期回复及实际界面显示三项直接校验通过后重新接受本卡。生成约束至少一段正文，Core也独立拒绝空正文；JSONL故障端口绕过生成约束提交空blocks时同样被拒绝。为本地模型提供固定ReportAST格式说明，UTF-8长度小于8192字节，使用既有协议开销预算预留，不改模型输出或引用。新增一次真实Codex/本地Qwen格式试验，并随后通过完整原生链路。新的原生截图等待实际答案显示，不以传输回执或旧界面作为完成证据。此前撤回的初始证据保留在evidence-progress/agent-selection-initial，最终结论以evidence/agent-selection为准。
''',encoding='utf8')
    print(json.dumps({'accepted':metrics['accepted'],'rust_tests':20,'python_tests':5,'native_checks':8}))


if __name__=='__main__':main()

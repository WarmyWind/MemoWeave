"""Freeze actual default Pi/Core retrieval without accepting unfinished approval cards."""
from pathlib import Path
import hashlib,json
ROOT=Path(__file__).resolve().parents[2];OUT=ROOT/'evals/modules/AGT/evidence-progress/default-readonly'
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def clean(p):
 b=p.read_bytes();s=b.decode('utf-16' if b[:2] in (b'\xff\xfe',b'\xfe\xff') else 'utf8');return '\n'.join(x for x in s.splitlines() if not any(k in x for k in ('LNK4099','libopenssl_sys','sqlcipher_mlock','linker stdout:')))+'\n'
def main():
 native=json.loads((ROOT/'artifacts/desktop/default-pi-native.json').read_text(encoding='utf8'));actual=json.loads((ROOT/'artifacts/agent/default-pi.json').read_text(encoding='utf8'))
 assert len(native['checks'])==5 and all(c['passed'] for c in native['checks']) and not native['page_errors']
 text=clean(ROOT/'.local/1115-default-pi-native.log');assert all('PASS '+c['name'] in text for c in native['checks'])
 assert (ROOT/'artifacts/desktop/default-pi-native.json').stat().st_mtime_ns>=(ROOT/'.local/1115-default-pi-native.log').stat().st_mtime_ns-2_000_000_000
 assert sha(ROOT/native['binary_file'])==native['binary_sha256']
 assert actual['actual_core_RET'] and actual['actual_local_qwen'] and actual['citations']>0 and actual['memory_off_clears_worker_and_visible_history']
 logs={'core-broker-tests.log':'.local/1115-pi-core-tests.log','core-protocol-tests.log':'.local/1115-pi-core-protocol-tests.log','actual-root.log':'.local/1115-default-pi-actual.log','native.log':'.local/1115-default-pi-native.log','clippy.log':'.local/1115-default-pi-clippy.log','native-build.log':'.local/1115-default-pi-native-build.log','frontend-build.log':'.local/1115-default-pi-ui-build.log'}
 OUT.mkdir(parents=True,exist_ok=True)
 for dest,original in logs.items():
  text=clean(ROOT/original)
  if dest=='actual-root.log':assert 'test result: ok. 2 passed; 0 failed; 0 ignored;' in text
  if dest=='core-protocol-tests.log':assert '# pass 12' in text and '# fail 0' in text
  if dest=='core-broker-tests.log':assert 'test result: ok. 4 passed; 0 failed;' in text and 'test result: ok. 1 passed; 0 failed;' in text
  if dest in ('clippy.log','native-build.log'):assert 'Finished `dev` profile' in text
  (OUT/dest).write_text(text,encoding='utf8')
 for name,value in [('native.json',native),('actual-root.json',actual)]: (OUT/name).write_text(json.dumps(value,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
 (OUT/'default-pi-native-answer.png').write_bytes((ROOT/'artifacts/desktop/default-pi-native-answer.png').read_bytes())
 for name in ['1115-default-pi-path-keyword-failure.log','1115-default-pi-native-settings-load-failure.json']:
  p=ROOT/'.local'/name
  if p.exists():(OUT/name).write_text(clean(p) if p.suffix=='.log' else p.read_text(encoding='utf8'),encoding='utf8')
 paths=['crates/agent-host/src/pi_process.rs','crates/agent-host/src/lib.rs','crates/app-runtime/src/desktop_pi.rs','crates/app-runtime/src/desktop_llm.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/tests/desktop_pi.rs','workers/agent/host.mjs','workers/agent/protocol.mjs','specs/models/pi-runtime.json','apps/windows/src/features/chat/BuiltinChatPane.tsx','apps/windows/src/features/chat/ConversationPane.tsx','apps/windows/src/features/chat/chat.css','evals/modules/UIW/default-pi-native.cjs']
 (OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in paths},indent=2)+'\n',encoding='utf8')
 metrics={'accepted':[],'rust_broker_and_protocol_tests':5,'rust_default_root_tests':2,'node_tests':12,'native_checks':5,'actual_root':actual,'native':native['metrics'],'file_approval_UI_complete':False,'event_scoped_Pi_retrieval_complete':False,'MVP_complete':False}
 (OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8')
 for module,ids in {'AGT':['AGT-003'],'POL':['POL-006'],'UIW':['UIW-011','UIW-012','UIW-013']}.items():
  p=ROOT/f'docs/任务卡/_data/{module}.json';cards=json.loads(p.read_text(encoding='utf8'))
  for c in cards:
   if c['id'] in ids:c['status']='in_progress'
  p.write_text(json.dumps(cards,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
  for cid in ids:
   p=ROOT/f'docs/交付记录/{cid}/交付记录.md';p.parent.mkdir(parents=True,exist_ok=True)
   old=p.read_text(encoding='utf8') if p.exists() else f'# {cid} 增量记录\n\n进行中，未接受整卡。\n'
   if '默认Pi只读工作切片' not in old:
    p.write_text(old+'''\n## 2026-11-15 默认Pi只读工作切片

实际默认Root/Pi/本地Qwen使用已入库公开FancyZones文档，经真实RET返回可核对原话。7项Rust测试、12项Node测试、5项实际原生检查及严格Clippy通过：普通问答、三档到Core、实际检索与按需右栏、关闭记忆清除历史/引用及在途停止。三档目前只作用于已注册的记忆读取工具，文件/高影响批准UI和外部代理执行仍待完成；没有Pi事件限定检索、完整关联资料补充或会话冷恢复结论。

[冻结指标](../../../evals/modules/AGT/evidence-progress/default-readonly/metrics.json)、[原生结果](../../../evals/modules/AGT/evidence-progress/default-readonly/native.json)、[接口与剩余范围](../../../specs/agent/default-pi-readonly.md)。保持进行中，不把这个切片当整卡/MVP完成。
''',encoding='utf8')
 print(json.dumps({'accepted':[],'rust_tests':7,'node_tests':12,'native_checks':5}))
if __name__=='__main__':main()

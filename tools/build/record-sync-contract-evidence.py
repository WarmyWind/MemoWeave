"""Freeze SYN-001 bilateral wire conformance and separate ACK projections."""
from pathlib import Path
import hashlib,json
ROOT=Path(__file__).resolve().parents[2]
def filtered(name):return '\n'.join(l for l in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n'
def main():
    names=['sync-rust-contract.log','sync-kotlin-contract.log','sync-contract-clippy.log'];logs={n:filtered(n) for n in names}
    assert '3 passed; 0 failed' in logs[names[0]] and 'SYNC_WIRE messages=28 valid=11 rejected=17 roundtrip_exact=true' in logs[names[0]]
    assert 'SYNC_RECEIPTS transport_successes=100 premature_pc_or_processed=0' in logs[names[0]]
    assert 'BUILD SUCCESSFUL' in logs[names[1]] and 'Finished' in logs[names[2]]
    result=next(json.loads(l) for l in logs[names[1]].splitlines() if l.startswith('{"language":"kotlin"'))
    assert result['messages']==28 and result['valid']==11 and result['premature_pc_or_processed']==0 and result['transport_successes_without_pc_ack']==100
    fixtures=json.loads((ROOT/'specs/sync/wire-fixtures.json').read_text(encoding='utf8'))
    assert [(r['id'],r['ok']) for r in result['rows']]==[(r['id'],r['valid']) for r in fixtures]
    dest=ROOT/'docs/交付记录/SYN-001';ev=dest/'evidence';ev.mkdir(parents=True,exist_ok=True)
    for n,s in logs.items():(ev/n).write_text(s,encoding='utf8')
    (ev/'kotlin-result.json').write_text(json.dumps(result,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    paths=['crates/sync/src/contracts.rs','crates/sync/tests/wire.rs','specs/sync/messages.schema.json','specs/sync/wire-fixtures.json','specs/sync/kotlin/SyncMessages.kt','specs/sync/kotlin/WireCodec.kt','specs/sync/kotlin/ReceiptProgress.kt','specs/sync/kotlin/SchemaValidator.kt']
    (ev/'source-sha256.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text('''# SYN-001 配对/控制/分片/回执契约

实施、自审：Codex。已冻结[线协议Schema](../../../specs/sync/messages.schema.json)、[控制状态机](../../../specs/sync/state-machine.md)，Rust强类型实现与Kotlin生成DTO/实际解码器均可检查。此卡只验收契约；TLS设备信任、网络持久化、真实Android录音、断点续传仍由后续卡实现，不能冒称双端MVP已通。

V1：28条明确编写的双方消息真值，11合法消息在Rust与实际JVM/Kotlin解码、编码后JSON值完全相等；17非法消息双方一致拒绝。覆盖旧/未来协议、未知必需能力/控制/字段、跨设备来源伪装、分块几何/上限/重复缺块、JS不安全序号、知识水位零、缺控制、逆序校时、暂停无停止位置及手机伪造UserCorrection。空结构变体保持额外字段拒绝；Kotlin可空字段按Rust实际编码规则生成，不丢弃显式null。

V2：FND来源自然键实际计算表明跨设备相同片段序号不碰撞，同设备重试不变。manifest约束256KiB分块、128MiB总上限、连续编号/精确末块长度/SHA结构。内容JSON不含任意文件/主库路径。协议只验证结构与顺序，不以声明的身份或回执自授认证；SYN-002必须绑定TLS信任设备，SYN-003必须绑定真实持久化收据。

V3：Rust和实际Kotlin客户端投影各模拟100次网络发送成功，PC已存/已整理误报0；只有手机回执时不显示主机已存，仅主机存储ACK后仍未整理；相同存储收据+有效memory_seq才显示已整理，逆序旧整理水位不倒退。控制版本/删除epoch不匹配或重连时内容门拒绝；控制更新重新关门，撤销不能由旧ACK恢复。纯状态投影不是实际磁盘ACK或TLS证明。

3项Rust聚焦集成、28条Kotlin实际JVM消息、双端回执投影、工作区严格Clippy、模块边界及公共24真值三语言契约通过。当前17个Rust包/桌面宿主归属在22模块边界内，新增SYN只引用FND/POL公开契约，无跨表访问。本卡不把之前完整工作区回归冒称新增网络/手机测试，也不降低后续真实适配器门禁。
''',encoding='utf8')
    (ROOT/'evals/modules/SYN/wire-contract.md').write_text('# SYN 双端契约复现\n\n运行 `cargo test -p memoweave-sync -- --nocapture`；再通过tools/build/run.py运行Gradle项目evals/modules/SYN/kotlin的run任务。双方28消息、11合法/17拒绝，完整JSON往返一致；各100次网络成功不提升持久化/整理。源码与限制见[交付记录](../../../docs/交付记录/SYN-001/交付记录.md)。未启动TLS监听或采集硬件。\n',encoding='utf8')
    print(json.dumps({'card':'SYN-001','wire_messages':28,'languages':['rust','kotlin'],'mvp_complete':False}))
if __name__=='__main__':main()

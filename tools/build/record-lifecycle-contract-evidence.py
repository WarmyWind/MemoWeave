"""Archive lifecycle selector contracts and actual MEM binary-only consumer rejection."""
from pathlib import Path
import hashlib,json
ROOT=Path(__file__).resolve().parents[2]
def filtered(name):return '\n'.join(l for l in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n'
def main():
    names=['lifecycle-contract-tests.log','lifecycle-contract-clippy.log'];logs={n:filtered(n) for n in names}
    for n,s in logs.items():assert 'error:' not in s and 'test result: FAILED' not in s,n
    assert '4 passed; 0 failed' in logs[names[0]] and 'Doc-tests memoweave_memory' in logs[names[0]] and 'Finished' in logs[names[1]]
    assert 'LIF_SELECTORS cases=5 same_event_sources=3 independent_feedback_preserved=1 binary_does_not_select_text=true' in logs[names[0]]
    assert 'LIF_REGISTRY missing_capability_cases=7 unknown_type_denied=true physical_cleanup_claim=false' in logs[names[0]]
    raw=(ROOT/'.local/lifecycle-contract-schema.log').read_text(encoding='utf8',errors='replace');schema=json.loads(raw[raw.index('\n{')+1:]);assert schema['title']=='LifecyclePreview'
    (ROOT/'specs/lifecycle/selectors.schema.json').write_text(json.dumps(schema,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    dest=ROOT/'docs/交付记录/LIF-001';ev=dest/'evidence';ev.mkdir(parents=True,exist_ok=True)
    for n,s in logs.items():(ev/n).write_text(s,encoding='utf8')
    paths=['crates/lifecycle/src/selectors.rs','crates/lifecycle/src/participants.rs','crates/lifecycle/tests/contract.rs','crates/core-domain/src/ports.rs','crates/memory/src/lifecycle.rs','crates/memory/tests/repository.rs','specs/lifecycle/selectors.schema.json']
    (ev/'source-sha256.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text('''# LIF-001 删除选择器与公共参与者契约

实施、自审：Codex。冻结[选择器Schema](../../../specs/lifecycle/selectors.schema.json)与[参与者协议](../../../specs/lifecycle/participant-protocol.md)。FND提供方添加明确BinaryOnly/AllArtifacts选择、默认空能力和依赖inspect端口；旧命令缺字段仍为原AllArtifacts。MEM消费者明确拒绝BinaryOnly；LIF不导入业务模块或跨表读写。尚未实施全局持久tombstone/物理清理，本卡不冒称LIF-002完成。

V1：5类选择器在明确编写的同源图真值上核对。忘掉整件事闭合3份双录/重导入来源，包括没有重复事件标签的同源别名；一份独立反馈属于另一事件，保留。单源/原件只选指定SourceRef，原件标BinaryOnly；撤权与只读导出不同。实际MEM/SQLCipher回归证明BinaryOnly返回Unsupported且memory_seq不变、合法文字事实仍可读；旧AllArtifacts拒读/幂等行为保持。非内容目录组限制为有界ASCII标识符。

V2：未知类型未注册时拒绝启用持久化；版本/依赖/失效/清理/导出/重评估/二进制能力逐一缺失的7例全部拒绝。声明完整的契约端口可启用，能力后续丢失再次拒绝。测试端口仅为本契约的明确替身，不执行物理清理、不提供真实清理成绩；实际业务适配器仍须在LIF-002及OPS装配验证。MEM现有apply仅失效，默认不声明完整cleanup能力。

V3：本机管理副本、离线手机、受管理备份、独立导出分别为待清理、待设备回执、待备份重写/作废、管理范围外；没有已擦除状态。目录revision/epochs变化或预览目标遭改动均拒绝旧预览。导出只读不撤权。手机是否真正收到控制、独立文件是否人工删除均不由本卡假定。

LIF新增4项契约测试、MEM全模块实际存储回归及工作区全部target/all-features严格Clippy通过，公共结构保持兼容。物理删除、缓存/向量/FTS/WAL清理和100轮竞争均留在LIF-002及后续门禁，不以此处测试替身结果顶替。Goal保持active，MVP尚未完成。
''',encoding='utf8')
    out=ROOT/'evals/modules/LIF/selectors.md';out.parent.mkdir(parents=True,exist_ok=True);out.write_text('# 生命周期选择器契约\n\n运行 `cargo test -p memoweave-lifecycle -p memoweave-memory -- --nocapture`。4项LIF契约与MEM实际SQLCipher回归；五选择器、同源闭合、七能力缺失拒绝、离线/导出边界见[交付记录](../../../docs/交付记录/LIF-001/交付记录.md)。清理参与者是明确契约替身，未执行LIF-002全局物理清理。\n',encoding='utf8')
    print(json.dumps({'card':'LIF-001','selector_kinds':5,'missing_capability_cases':7,'physical_cleanup_claim':False}))
if __name__=='__main__':main()

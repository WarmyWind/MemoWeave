"""Record PRC-001 contract validation, without treating fixtures as model quality."""
from pathlib import Path
import hashlib,json
ROOT=Path(__file__).resolve().parents[2]
def main():
    names=['procedure-contract-tests-final.log','procedure-contract-clippy-final.log'];logs={n:'\n'.join(l for l in (ROOT/'.local'/n).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n' for n in names}
    assert '6 passed; 0 failed' in logs[names[0]] and 'Finished' in logs[names[1]]
    for log in logs.values():assert 'test result: FAILED' not in log and 'error:' not in log
    dest=ROOT/'docs/交付记录/PRC-001';ev=dest/'evidence';ev.mkdir(parents=True,exist_ok=True)
    for name,log in logs.items():(ev/name).write_text(log,encoding='utf8')
    paths=[p.relative_to(ROOT).as_posix() for base in ['crates/procedures','specs/procedures'] for p in (ROOT/base).rglob('*') if p.is_file()]+['specs/common/module-registry.json','docs/任务卡/_data/registry.json']
    (ev/'source-sha256.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text('''# PRC-001 方法知识、变量与适用性契约

实施/自审复核：Codex，2026-11-14。Windows11 build26200，Rust1.99.1。本卡交付C-PRC-v1 Rust类型与3份由Schemars生成的JSON Schema；来源/范围使用C-ING与C-POL公开端口。源hash见evidence/source-sha256.json，接口详见[契约说明](../../../specs/procedures/contracts.md)。

| 指标 | 实际验证 | 结果 |
| --- | --- | --- |
| V1 | 编写的单次观察、明确讲解及100次重复；五状态迁移；模型伪造confirmed、导入文档伪装确认、旧确认与改定义 | 观察只为候选；讲解进待核对；不按重复数自动确认。精确UserCorrection确认绑定版本/hash/用途，旧证据/旧版本/失权/改定义均拒绝；停用与重验状态清当前确认 |
| V2 | 客户Entity、期间Period、资料FileReference的定义；附加旧客户/月份/路径/default_value及错误数字/范围/位置 | 类型化定义存在，模板不含实际默认旧值；未知属性拒绝。NaN/指数/单位/多小数点等9种数字负例、反向期间/非法来源位置/零版本拒绝；本次值绑定由PRC-003实现 |
| V3 | 给方法或适用性结构注入读写根、网络授权、shell、工具、坐标、output_root | 7类额外授权字段拒绝；crate没有执行/文件/网络适配器，已确认知识不会构造POL/EXE授权 |

6项契约测试、严格Clippy、Schema生成、模块归属/依赖检查通过。实际执行层级是Rust契约与编写的EvidenceResolver回复，不是自然工作提炼、用户真实点击、模型质量或持久化回归。步骤引用/顺序、前置输出、重复变量、验证点和未知例外原因有正反例；存在引用不自动证明步骤语义正确。

首版冻结前补齐PRC对ING/POL直接类型依赖，计划/工程注册表同步；仅读公开接口，无跨表迁移。无持久业务对象，不能宣称生命周期支持或生产方法已启用。后续PRC-002负责实例提炼/去重/存储与当前来源校验，PRC-003负责作用域确认、本次变量、版本/例外及上下文贡献。

复核结论：满足PRC-001契约层要求，可置done。MVP与方法实际学习/复用能力尚未完成。
''',encoding='utf8')
    print(json.dumps({'card':'PRC-001','contract_tests':6,'schemas':3,'actual_extraction_quality_claim':False,'mvp_complete':False}))
if __name__=='__main__':main()

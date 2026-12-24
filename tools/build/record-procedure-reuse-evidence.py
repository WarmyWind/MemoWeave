"""Archive PRC-003 deterministic context and real database regressions."""
from pathlib import Path
import hashlib,json
ROOT=Path(__file__).resolve().parents[2]
def clean(name):
    return '\n'.join(x for x in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in x and 'linker stdout:' not in x)+'\n'
def main():
    logs={n:clean(n) for n in ['procedure-three-final-tests.log','procedure-three-clippy-final.log']}
    assert '11 passed; 0 failed' in logs['procedure-three-final-tests.log']
    assert '12 passed; 0 failed; 1 ignored' in logs['procedure-three-final-tests.log']
    assert 'Finished' in logs['procedure-three-clippy-final.log']
    assert all('test result: FAILED' not in s and '\nerror:' not in s for s in logs.values())
    dest=ROOT/'docs/交付记录/PRC-003'; ev=dest/'evidence';ev.mkdir(parents=True,exist_ok=True)
    for name,value in logs.items():(ev/name).write_text(value,encoding='utf8')
    paths=[p for p in (ROOT/'crates/procedures').rglob('*') if p.is_file()]+[ROOT/'specs/procedures/reuse.md']
    (ev/'source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text('''# PRC-003 方法确认、本次变量与适用性

实施与自审复核：Codex，2026-11-14。Windows11 build26200、Rust1.99.1、SQLCipher4.10。代码、完整结果与 SHA 在 evidence；公开端口、迁移 3 及限制见[实现说明](../../../specs/procedures/reuse.md)。

| 指标 | 输入和操作 | 实际结果 |
| --- | --- | --- |
| V1 | 编写的旧客户/月份/文件与两次不同当前绑定；字面模板替换、缺参/重复/错类型/失效文件 | 只输出本次类型化值，无历史参数回落；缺关键输入拒绝默认步骤；不解释代码/路径，不产生执行授权 |
| V2 | 前提 False/Unknown、未核对例外、真实分支条件 True；来源不在范围、预算不足、生成中停用 | 返回缺口/例外，无默认步骤；不输出过期 Ready 内容。是确定性契约测试，条件真值由 Root 权威提供，不计自然语义判断质量 |
| V3 | 确认/编辑/停用、模板版本变化；真实 ING 源改修订；SQLCipher 两线程竞争更新、关闭重开、旧确认10次重放 | 版本变化需重验；历史追加4版本，旧确认重放不覆盖修订3；竞争仅1成功，重启保持修订2且不增行；来源变化正文拒读，限制性操作只返回元数据 |

11 项契约/上下文测试、12 项真实存储及受控提炼测试、严格 Clippy 通过；实际模型专项在本次默认测试中明确 ignored，PRC-002 已有独立运行记录，不把替身计作模型成功。R1 方法无 SQL 行/commit，结束清理并拒绝同 RunId 重建。SQLCipher 高并发测试出现 Windows VirtualLock 1453，未宣称全部数据库内存被锁页。

Root 当前头/当前参数绑定是不可由自由查询文本替代的公开接入点；桌面真实点击及全局生命周期装配属于后续集成。本卡未启用无完整生命周期支持的全局持久类型。自审结论：PRC-003 模块要求通过，可置 done，MVP 尚未完成。
''',encoding='utf8')
    print('PRC-003 evidence archived; module checks passed; MVP incomplete')
if __name__=='__main__':main()

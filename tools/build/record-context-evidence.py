"""Archive UND-004 deterministic context and source-backed boundary evidence."""
import json
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]

def filtered(name):
    return '\n'.join(x for x in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in x and 'linker stdout:' not in x)+'\n'

def main():
    module=filtered('context-module-tests.log');lint=filtered('context-clippy.log');workspace=filtered('workspace-context-tests.log')
    assert 'test result: ok. 7 passed;' in module and 'thirty_second_ttl_window_switch_boot_and_clock_rollback' in module
    assert 'repeated_sources_and_summaries_never_add_independent_support' in module
    for body in (module,lint,workspace):assert 'error:' not in body and 'test result: FAILED' not in body
    assert 'Finished' in lint and 'Doc-tests memoweave_understanding' in workspace
    dest=ROOT/'docs/交付记录/UND-004';evidence=dest/'evidence';evidence.mkdir(parents=True,exist_ok=True)
    for name,body in [('module-tests.log',module),('workspace-tests.log',workspace),('workspace-clippy.log',lint)]:
        (evidence/name).write_text(body,encoding='utf8')
    (dest/'交付记录.md').write_text('''# UND-004 版本化时效情境与指代

本卡模块实现与验证完成；Core真实装配与UI自由目标链路尚未完成。实施及自审为Codex。规范：[情境与指代](../../../specs/understanding/context.md)。

V1：受控来源中，清晰当前对象自动选中；可见窗口仍需文件绑定，不能把预算.docx标题升级成文件读取许可。Core明确绑定对象/修订后沿原情境ID递增；旧CAS拒绝。近期唯一候选可关联，两个竞争对象只询问名称/项目；历史唯一候选也不自动选择，旧/撤权文件候选与伪造版本不能被选中。

V2：29,999ms仍有效、30,000ms到期；过期“这个”要求重新获取。切换前台代次后旧对象只作历史提示，旧前台代次请求由Core门禁拒绝；boot变化、墙钟回滚不能复活。新捕获/当前前台带旧修订CAS生成新快照。候选近期窗口为5分钟，超时不能自动引用。来源修订、撤权与序列化最后门禁也阻止旧快照交接。

V3：OwnReplay、AgentOutput、Unknown均无提出新交办资格；所有情境/指代结果均不新增独立支持。模块既有Episode回归实际验证同源重投/摘要仍只有一个支持组、SelfReplay/ModelInference不能作为独立观察。此处没有伪称已经跑通真实扬声器回放捕获/系统origin登记或任务UI；这些由Root/WAC/EXE后续装配。

7项新增来源支撑回归、理解模块全部默认测试、工作区all-features与严格Clippy通过。临时情境十次重投保持修订，SQL memory_seq不变，结束不可读且不能跨范围查询；来源原文仍由ING拥有。测试用受控原文和模拟单调时钟保证边界准确，不是新跑本地模型、自然用户指代质量或端到端性能测量。MVP Goal继续active。
''',encoding='utf8')
    print(json.dumps({'card':'UND-004','focused_tests':7,'mvp_complete':False}))

if __name__=='__main__':main()

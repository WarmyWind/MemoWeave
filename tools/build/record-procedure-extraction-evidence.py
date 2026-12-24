"""Archive actual native/local-model evidence, keeping fixture tests separate."""
from pathlib import Path
import hashlib,json
ROOT=Path(__file__).resolve().parents[2]
def filtered(name):return '\n'.join(l for l in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n'
def main():
    names=['procedure-actual-native-final.log','procedure-candidate-lifecycle-tests.log','procedure-final-clippy.log','procedure-model-workspace-tests.log','model-native-path-tests.log']
    logs={n:filtered(n) for n in names}
    assert 'PRC_ACTUAL native_file_preparation_runs=2' in logs[names[0]] and '1 passed; 0 failed' in logs[names[0]]
    assert '8 passed; 0 failed; 1 ignored' in logs[names[1]] and 'Finished' in logs[names[2]]
    assert 'Doc-tests memoweave_understanding' in logs[names[3]]
    for log in logs.values():assert 'test result: FAILED' not in log
    report=json.loads((ROOT/'artifacts/procedures/native-workflow-candidate.json').read_text(encoding='utf8'));assert report['actual_local_model'] and report['actual_appcontainer'] and report['independent_executed_instances']==3 and report['candidate']['state']=='candidate'
    assert len(report['candidate']['draft']['steps'])>=2 and report['candidate']['draft']['exceptions'] and report['candidate']['draft']['unknowns']
    dest=ROOT/'docs/交付记录/PRC-002';ev=dest/'evidence';ev.mkdir(parents=True,exist_ok=True)
    for name,log in logs.items():(ev/name).write_text(log,encoding='utf8')
    (ev/'actual-native-workflow-candidate.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    for name in ['procedure-actual-native-model.log','procedure-actual-native-release-diagnostic.log','procedure-actual-native-fixed.log']:(ev/('failed-'+name)).write_text(filtered(name),encoding='utf8')
    paths=[p.relative_to(ROOT).as_posix() for p in (ROOT/'crates/procedures').rglob('*') if p.is_file()]+['crates/model-gateway/src/local_provider.rs','crates/model-gateway/tests/install_paths.rs','specs/procedures/examples-extraction.md','specs/models/native-install-paths.md']
    (ev/'source-sha256.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text(f'''# PRC-002 实例、候选提炼与当前来源重检

负责人/自审复核：Codex，2026-11-14。Windows11 build26200、Ryzen5600X/32GB/RTX3090、Rust1.99.1、SQLCipher4.10、本地Qwen3-4B-Q4_K_M/llama.cpp AppContainer，实际模型身份`{report['model_identity']}`。代码/原资料SHA见evidence，接口与迁移见[实现说明](../../../specs/procedures/examples-extraction.md)。

| 指标 | 实际输入/动作 | 结果与验证层级 |
| --- | --- | --- |
| V1 | 固定SHA两份PowerToys公开工程文档；程序真实读/hash校验/写草稿/独立回读2次，另真实输入NotFound；本地Qwen提炼 | 3个独立执行实例，至少2个有双实例原话支持的短动作，例外独立保留、业务原因未知、不自动确认；实际release提炼及校验/候选保存{report['elapsed_ms']}ms，本次有并行工作区编译负载。是本机程序的操作，不是自然人的业务经历 |
| V2 | 实际另打开模板但未做准备；单元控制权威另分别给出模板/讲解分类 | 模板不算执行，模型不授予执行证明；真实结果执行计数仍3。Root的类型化非反序列化权威端口负责证明，普通材料不能自报已执行 |
| V3 | 同一实例100重放/重启；候选20重放；源改修订/撤权；R1结束 | 实例及候选稳定ID，不增独立例数；原历史保留而过期正文拒读；临时3实例+1候选结束移除、SQL行/commit为0 |

8项PRC-002实际存储/受控模型回归、PRC-001的6项契约回归、1次真实AppContainer模型专项、完整工作区和严格Clippy通过。受控返回值只计校验机制，不计本地模型质量；真实提炼只有1份三实例开发输入，不报告泛化精确率/P95。新来源模板、编造动作、同实例重复支持、未知别名、反转可比较顺序、例外引普通来源及推理中撤权均拒绝。

首次真实生产端口失败的Windows verbatim broker路径已经用同一公开请求单变量复现；保留失败日志，兼容安装路径拼写后真正重测成功。复杂重复quote输出还出现合并/重复步骤，严格校验拒绝；改为动作+别名并由Core独立定位，使用原生产者知道的准确动作切片，不手工填模型结果。详见[原生路径修复](../../../specs/models/native-install-paths.md)。MDL新错误码均为封闭类别，不记录异常/来源正文。

新增PRC迁移1/2、实例/候选当前依赖和R1内存集合；PRC→STO/MDL为声明的公开提供方依赖，计划/工程注册表同步。尚未启用PRC全局生命周期持久类型，Root生产装配必须接删除/导出/重评估端口。方法确认、当次变量/版本/高风险例外和上下文贡献仍由PRC-003完成；本卡不创建目录/网络/工具授权，不声称完整长流程或自然业务理解已验证。

复核结论：满足PRC-002短阶段实例/候选层要求，可置done。整机MVP未完成。
''',encoding='utf8')
    print(json.dumps({'card':'PRC-002','actual_native_normal_runs':2,'actual_exception_runs':1,'actual_model_inferences_accepted':1,'examples':3,'candidate_steps':len(report['candidate']['draft']['steps']),'elapsed_ms':report['elapsed_ms'],'mvp_complete':False}))
if __name__=='__main__':main()

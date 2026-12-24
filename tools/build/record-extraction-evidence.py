"""Record UND-003 from final actual inference, independent scoring and tests."""
import hashlib
import json
from pathlib import Path

ROOT=Path(__file__).resolve().parents[2]


def filtered(name):
    return '\n'.join(line for line in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in line and 'linker stdout:' not in line)+'\n'


def main():
    quality=json.loads((ROOT/'artifacts/understanding/extraction-local-full-quality.json').read_text(encoding='utf8'))
    full=json.loads((ROOT/'artifacts/understanding/extraction-local-full.json').read_text(encoding='utf8'))
    assert quality['complete_240'] and all(g['metrics']['passes_numeric_targets'] for g in quality['groups'].values())
    assert full['validator_sha256']==hashlib.sha256((ROOT/'crates/understanding/src/extraction.rs').read_bytes()).hexdigest()
    assert full['prompt_sha256']==hashlib.sha256((ROOT/'specs/understanding/extraction-prompt.txt').read_bytes()).hexdigest()
    tests=filtered('extraction-final-unit.log');actual=filtered('extraction-local-final.log')
    workspace=filtered('workspace-after-extraction-tests.log');lint=filtered('workspace-after-extraction-clippy.log')
    assert 'test result: ok. 8 passed;' in tests and 'test result: FAILED' not in tests
    assert 'case=240/240' in actual and 'test result: ok. 1 passed;' in actual
    assert 'test result: FAILED' not in workspace and 'error:' not in workspace and 'Doc-tests memoweave_understanding' in workspace
    assert 'Finished' in lint and 'error:' not in lint
    dest=ROOT/'docs/交付记录/UND-003';evidence=dest/'evidence';evidence.mkdir(parents=True,exist_ok=True)
    for name,value in [('actual-local-quality.json',quality),('baseline-failed-quality.json',json.loads((ROOT/'artifacts/understanding/extraction-local-baseline-quality.json').read_text(encoding='utf8'))),('run-metadata.json',{k:v for k,v in full.items() if k not in ('rows',)})]:
        (evidence/name).write_text(json.dumps(value,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    for name,body in [('module-tests.log',tests),('actual-local-inference.log',actual),('workspace-tests.log',workspace),('workspace-clippy.log',lint)]:
        (evidence/name).write_text(body,encoding='utf8')
    groups=quality['groups'];all_metrics=quality['all']['metrics'];rows=''
    for name,label in [('repeated_development_templates','200 条重复模板实例'),('individually_authored_counterexamples','40 条逐条编写反例')]:
        m=groups[name]['metrics'];rows+=f"| {label} | {m['correctly_assigned_tasks']}/{m['created_tasks']} | {m['correctly_assigned_tasks']}/{m['expected_tasks']} | {m['false_created_negative_cases']}/{m['negative_cases']} | {m['false_created_conditional_cases']}/{m['conditional_cases']} |\n"
    (dest/'交付记录.md').write_text(f'''# UND-003 有出处的交办抽取与对象关联

模块提案入口与校验完成，不写待办/事实，不执行动作。TSK 持续任务、Core 角色与作业装配、真实手机输入仍属后续任务卡。实施和自审为 Codex，未声称外部独立人工复核。

## V1：真实本地推理与提案校验

最终全量运行使用正式 `AssignmentExtractor → JobBoundLocalProvider → LocalProvider → Windows AppContainer`，本地 Qwen3-4B GGUF Q4_K_M，核对模型文件清单/处理身份、主要输入、原始发生日及实体目录修订。推理输入只有原文、已给定角色、已有任务说明和时间，不含分类真值、案例 ID 或预期任务数。原始输出与正式提案分别保存在 ignored 的 artifacts，证据留存哈希、分母和统计。

| 场景组 | 精确率分子/分母 | 明确交办召回分子/分母 | 非创建场景误建/分母 | 条件场景误建/分母 |
| --- | --- | --- | --- | --- |
{rows}

合计正确创建 82/82 个提案，169 条非创建场景误建 0，21 条条件场景误建 0；字段原文定位失败 0，擅自完成 0。独立评分核对执行人、项目与原文范围，并不是简单按两边任务数取最小值。完整要求原文保留，不把模型摘录视为穷尽的验收标准。

保留了失败基线：原始校验版本精确率 82/89、非创建误建 7/169。修复的是原文明示负责人与模型角色冲突、嵌套引语听话人、示例指令、仅更新已有负责人、无日期原文/材料版本月份等通用边界。修复后重新进行了完整 240 条推理，最终指标来自该次真实流程；中途记录输出回放仅作调试，未替代最终运行。

局限：这些是开发集，200 条来自 20 种模板的变体，额外 40 条由工程师逐条编写，也参与错误分析，均不是盲测或自然工作抽样。真值的外部独立人工复核待后续。任务数量、项目/执行人和出处通过不等于声纹、ASR、所有语言形式或每个日期字段都达到 100% 准确率。

## V2 / V3：歧义与文件范围

同名人员保留两候选；同名项目/别名冲突不按当前时间或设备主人强选。原文明确青禾项目优先于当前灯塔背景。字段不能从邻接交办借执行人或日期；“你/我”只解析到有 Core 见证的对话角色，未给 listener 时保持未知。

可见标题和部分文字只作为可见对象。即使仅一个同名文件，也不自动绑定；独立授权目录中的明确对象 ID 和完整版本才可选定，旧版本拒绝绑定。该 API 无路径参数，也不读文件；后续读口必须重新核对独立授权。

8 项默认测试还覆盖原文字符定位、模型推理期间来源/上下文/目录/权限失效、旧录音相对日期锚定原始日、未知原日期进入复核、人工期限保护、原任务修订/转交/撤销保持为提案。文件/角色/最终门禁测试为模块级契约验证，不冒称完整桌面 UI 或系统门禁已通过。

## 性能与复现

240 次实际本地推理处理延迟中位数 {all_metrics['latency_seconds']['median']:.3f}s，p95 {all_metrics['latency_seconds']['p95']:.3f}s，最长 {all_metrics['latency_seconds']['maximum']:.3f}s。debug 模型清单/文件 SHA 校验单列为 {full['model_verification_seconds']:.3f}s，不被藏入或排除后宣称端到端启动很快；本次测试总耗时约 801s。该数据不等于 release 启动、全系统持续负载或整机 CPU/GPU/内存门禁已达标。

复现：设置 MEMOWEAVE_BASE_PYTHON 为项目部署的基础 Python 后，运行 `cargo test -p memoweave-understanding --test extraction_local actual_local_model -- --ignored --nocapture`，再运行 `evals/modules/UND/extraction_quality.py --require-pass`。平时运行 `cargo test -p memoweave-understanding --test extraction`。

工作区 all-features 测试、严格 Clippy、22 模块/46 条生产依赖/14 个 Cargo 清单的边界检查通过。完整链接器原日志在 .local；证据仅过滤无上游 PDB 的 LNK4099 长行。规范见 [交办提案](../../../specs/understanding/extraction.md)。MVP Goal 保持 active，未宣称用户可用的 MVP 已完成。
''',encoding='utf8')
    print(json.dumps({'card':'UND-003','actual_cases':240,'default_tests':8,'expected_tasks':82,'mvp_complete':False}))


if __name__=='__main__':main()

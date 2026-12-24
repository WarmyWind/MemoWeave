"""Retain SPC acceptance evidence; raw third-party transcript bodies remain local."""
from datetime import datetime,timezone
import hashlib
import json
from pathlib import Path
import subprocess
import shutil

ROOT=Path(__file__).resolve().parents[2]
def write(path,text):
    path.parent.mkdir(parents=True,exist_ok=True);path.write_text(text,encoding='utf8')
def read(path):return json.loads((ROOT/path).read_text(encoding='utf8'))
def filtered(path):return '\n'.join(line for line in (ROOT/path).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in line and 'linker stdout:' not in line)+'\n'
def main():
    logs={name:filtered(path) for name,path in {'tests':'.local/speech-tests-final.log','clippy':'.local/speech-clippy-final.log','kotlin':'.local/speech-kotlin.log','real':'.local/spc-real-pipeline.log'}.items()}
    assert 'test result: FAILED' not in logs['tests'] and 'test renewed_source_grant_does_not_revive_old_operation_stamp ... ok' in logs['tests']
    assert 'producer_metadata_is_versioned_and_obeys_artifact_availability_and_witness_policy ... ok' in logs['tests']
    assert 'error:' not in logs['clippy'] and 'Finished' in logs['clippy']
    assert 'kotlin_sample_exact_fixtures=13 tolerance_samples=0' in logs['kotlin']
    assert 'real_local_asr=passed actual_appcontainer_64MiB_failure=pending' in logs['real']
    real=read('artifacts/speech/real-pipeline.json');assert real['exit_code']==0
    selection=read('artifacts/speech/asr-selection.json');assert selection['selection_revision']==2
    digest=hashlib.sha256((ROOT/'artifacts/speech/asr-selection.json').read_bytes()).hexdigest()
    models=[]
    for name in ('sensevoice','whisper-small'):
        report=read(f'artifacts/performance/asr-comparison-{name}.json');assert report['selection_sha256']==digest and report['selection_revision']==2
        # Keep all numeric results, identities and per-record matching outcomes;
        # no entire publisher utterances/hypotheses in tracked evidence.
        compact={k:v for k,v in report.items() if k!='rows'}
        compact['rows']=[{k:v for k,v in row.items() if k not in ('truth','hypothesis')} for row in report['rows']]
        models.append(compact)
    evidence=ROOT/'docs/交付记录'
    for card in ('SPC-001','SPC-002','SPC-003'):
        target=evidence/card/'evidence';target.mkdir(parents=True,exist_ok=True)
        write(target/'tests.log',logs['tests']);write(target/'clippy.log',logs['clippy'])
    write(evidence/'SPC-001/evidence/asr-comparison.json',json.dumps(models,ensure_ascii=False,indent=2)+'\n')
    write(evidence/'SPC-001/evidence/real-pipeline.json',json.dumps(real,ensure_ascii=False,indent=2)+'\n')
    write(evidence/'SPC-001/evidence/real.log',logs['real'])
    write(evidence/'SPC-002/evidence/kotlin.log',logs['kotlin'])
    shutil.copyfile(ROOT/'artifacts/speech/kotlin-segments.json',evidence/'SPC-002/evidence/kotlin-segments.json')
    boundary=read('artifacts/speech/real-boundary-comparison.json');assert boundary['samples']==104 and boundary['all_boundaries_equal']
    write(evidence/'SPC-002/evidence/real-boundary-comparison.json',json.dumps(boundary,indent=2)+'\n')
    write(evidence/'SPC-003/evidence/real-pipeline.json',json.dumps(real,ensure_ascii=False,indent=2)+'\n')
    for mode,dest in [(None,'asr.schema.json'),('capabilities','capabilities.schema.json'),('segments','segment.schema.json')]:
        command=[str(ROOT/'target/debug/speech-schema.exe')]+([mode] if mode else [])
        result=subprocess.run(command,cwd=ROOT,check=True,capture_output=True)
        json.loads(result.stdout);(ROOT/'specs/speech'/dest).write_bytes(result.stdout.replace(b'\r\n',b'\n'))
    result=subprocess.run([str(ROOT/'target/debug/ingestion-schema.exe'),'representation'],cwd=ROOT,check=True,capture_output=True)
    value=json.loads(result.stdout);assert value['title']=='RepresentationView'
    (ROOT/'specs/ingestion/representation.schema.json').write_bytes(result.stdout.replace(b'\r\n',b'\n'))
    notes='完整构建日志在.local；摘要过滤上游OpenSSL缺失PDB的LNK4099长行。实施与自审为Codex，实际模型和语言适配器均分别验证；没有将默认ignored跳过记为通过。'
    write(evidence/'SPC-001/交付记录.md',f'''# SPC-001交付记录

状态：本卡技术探路完成；MVP与MDL联合质量/资源门禁未完成。{notes}

| 验证 | 实测与证据 |
| --- | --- |
| V1 | 同一104份独立录音：72段AISHELL-4会议、32份FLEURS不同句子，839.988625秒。逐句参考和预测在本机artifacts/performance/asr-comparison-*.json；来源、时间段、音频SHA与关键词清单在evals/modules/SPC/asr-selection.manifest.json，可用下载锁重建。两个模型均本地CPU4线程。 |
| V2 | SenseVoice热词/字级对齐均Unsupported，契约负例两次请求后端调用数0。输出仅输入块时间，语言与校准置信度未知，原始识别与ContextRevision分存。 |
| V3 | 真实AppContainer ASR与GGUF校订通过；实际64MiB worker加载失败返回Pending，来源Received、原始音频保留，代码路径未注册云端适配器。操作系统网络拒绝证据沿用MDL-002，不以替身测试冒充隔离证据。 |

固定SenseVoice候选用于后续MVP接线：真实会议参考CER12.8980%，Whisper small为41.5542%；RTFp95分别0.036974、0.429121。当前日期仅3个相对短语，SenseVoice3/3、Whisper3/3；会议否定词32/32与29/32，混合术语15/16与11/16。不能把小分母当任务指标达标。两模型均有丢词/实体错误风险，待UND/VAL任务级评测。

FLEURS分层样本原始印刷参考CER分别17.4184%与27.0607%。严格字面日期比较SenseVoice0/12、Whisper12/12，主要包含汉字数词与阿拉伯数字格式差异，未据此声称日期语义错误率；人名完整跨度分别7/10和4/10，混合术语2/6和3/6。英文印刷括注可能未发声，独立标注且不算发声术语分母；原始参考CER仍含这些文字并明确这一限制。SenseVoice采样RSS约483MB、Whisper约1.31GB，不是连续采样峰值或整机预算。

修订1由于FLEURS提示句ID重复、文件名覆盖和弱实体/时间标签作废，未用其验收；修订2按源标注规则重选并冻结，两模型对相同SHA音频重新测量。没有按模型预测好坏剔除录音。原始语料不随安装包分发，AISHELL许可来源差异按更严格的本地非商用测试范围处理。

硬件：Windows11 build26200 / Ryzen5600X / 32GB / RTX3090（该比较未用GPU）。精确模型版本、许可、逐句数值与分母见[evidence/asr-comparison.json](evidence/asr-comparison.json)。真实集成共95.68秒，含debug全权重校验，不作为转写延迟或冷启动指标。

实现：crates/speech；规范：specs/speech/asr.schema.json、README.md；研究基线：evals/modules/SPC/asr-baseline.md。语料/模型训练重叠未知，未给出真实用户工作质量或跨设备结论。
''')
    write(evidence/'SPC-002/交付记录.md',f'''# SPC-002交付记录

状态：本卡完成。{notes}

V1/V2：13组样本精确边界通过：静音、短句保留、前置静音、音频末尾、部分帧、短停顿连接、自然结束后新句、长连续语音强制切分、15秒后短停顿、迟滞、静音残帧、正常质量阈值、跨强制边界迟滞。最大输入480000样本，核心区间不重复；上下文垫片独立记录。任意137样本块拼接保留1801个原始样本，补零不计入valid_samples，跳帧/NaN/结束后输入拒绝。

V3：Rust与实际JVM Kotlin实现使用同一specs/speech/segment-fixtures.json，13/13通过，容差0样本。此外同104份真实音频经本地Silero产生概率帧，两端实际算法输出141个切段，全部边界严格一致；真实模型VAD计算4.3437秒/839.9886秒音频，模型加载0.0855秒。Kotlin输出见[evidence/kotlin-segments.json](evidence/kotlin-segments.json)，真实音频核对见[evidence/real-boundary-comparison.json](evidence/real-boundary-comparison.json)。两实现共享概率帧以隔离边界算法；不据此声称Android原生ONNX/麦克风已验证，VAD对人工人声区间的准确率也另测。

实现crates/speech/src/segmenter.rs和specs/speech/kotlin/Segmenter.kt。FrameAssembler负责512帧与残帧；Segmenter不持有音频正文，只输出样本坐标和质量。Silero的真实算子已在MDL-002独立验证，其持续采集状态适配仍须后续WAC/AND装配。
''')
    write(evidence/'SPC-003/交付记录.md',f'''# SPC-003交付记录

状态：本模块版本链路完成；实际TSK持久化消费与系统时延仍由后续集成门禁验收。{notes}

| 验证 | 结果 |
| --- | --- |
| V1 | 周五→下周五→时间边界修订，ING加密库保持同utterance_id与TranscriptSegment序号，1条语句3个修订。初建creates_utterance=true，其余false，文字和时间变更分开；下游按该契约更新既有对象。未虚构尚未实现的TSK仓库结果。 |
| V2 | UserCorrection精确来源把王明改为王铭，旧模型提案与时间边界改动只留下冲突，有效值/用户确认保留；重启后仍一致。校订来源被排除时ING证据读取与SPC扩展读取均拒绝，原音独立可用；转录过期时扩展与正文同时隐藏。 |
| V3 | Store层与ModelProvider接线均回放10次：只1次有效提交/1次后端调用；同ID不同PCM/文字冲突，未知输入修订拒绝。真实ASR路径也回放10次，实际GGUF finalizer回写同一语句。RunOnly的库序号保持0，结束后正文/扩展均消失。 |

操作提交必须使用OPS提供的SpeechCommitGate，绑定作业租约和最初POL代际。测试确认来源重新获准仍不能复活旧操作；该测试是端口契约，物理C0取消和全局队列装配仍未完成。原始识别、模型校订、用户校订分别保存；当前人工确认保护整句，未伪称逐字段编辑已实现。

SourceStore新增可选表示扩展与依赖，在同一表示事务保存，不创建另一份SPC持久化正文。旧JSON无extensions可读；消费者Schema、表示大小及依赖上限有验证。用户/邻句文本修订只需转录可用，新的原音识别要求原音当前可用。物理历史删除仍待LIF。

代码：crates/speech/src/transcription.rs、revisions.rs；ING提供方接口变更见specs/ingestion/representation-extensions.md。协议替身、真实模型和Kotlin的证据分列，结果不是完整秘书闭环验收。
''')
    baseline=ROOT/'evals/modules/SPC/asr-baseline.md'
    write(baseline,'''# 本地ASR对照基线（2026-11-13）

当前选择SenseVoiceSmall作为MVP的本地接线候选，依据是同一固定真实会议样本的字面CER和CPU速度；完整质量/联合预算仍待MDL-004与UND/VAL。结果和限制见[SPC-001交付记录](../../../docs/交付记录/SPC-001/交付记录.md)。

复现：先运行evals/fixtures/public/aishell4.py及既有FLEURS资料获取，再运行prepare_asr.py，依次运行compare_asr.py sensevoice和compare_asr.py whisper-small。实际推理阶段不调用下载或网络服务。原始音频和逐句全文位于ignored data/artifacts；manifest保留引用、SHA与分母供重建。

主要原始资料：[AISHELL-4 OpenSLR111](https://www.openslr.org/111/)、[发布方基线工程](https://github.com/felixfuyihui/AISHELL-4)、[FLEURS发布方数据卡](https://huggingface.co/datasets/google/fleurs)、[sherpa Whisper导出与推理文档](https://k2-fsa.github.io/sherpa/onnx/pretrained_models/whisper/index.html)。权重许可与确切revision见specs/models的候选manifest。Whisper为多语small，不是small.en。
''')
    print(json.dumps({'at':datetime.now(timezone.utc).isoformat(),'cards':['SPC-001','SPC-002','SPC-003'],'real_adapter_exit_code':real['exit_code'],'samples':len(selection['samples']),'source_manifest_sha256':digest},ensure_ascii=False))

if __name__=='__main__':main()

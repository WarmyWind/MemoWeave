"""Record ING-003 source association checks and explicit simulation limits."""
import hashlib
import json
import math
from pathlib import Path
import statistics

ROOT=Path(__file__).resolve().parents[2]


def filtered(name):
    return '\n'.join(line for line in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in line and 'linker stdout:' not in line)+'\n'


def main():
    report=json.loads((ROOT/'artifacts/ingestion/duplicate-replay-results.json').read_text(encoding='utf8'))
    manifest=json.loads((ROOT/'artifacts/ingestion/duplicate-replay.json').read_text(encoding='utf8'))
    assert hashlib.sha256((ROOT/'artifacts/ingestion/duplicate-replay.json').read_bytes()).hexdigest()==report['manifest_sha256']
    assert (report['positive_pairs'],report['true_merges'],report['negative_pairs'],report['false_merges'])==(20,20,80,0)
    tests=filtered('canonical-final-tests.log');actual=filtered('canonical-public-final.log');workspace=filtered('workspace-canonical-final-tests.log');lint=filtered('workspace-canonical-final-clippy.log')
    assert 'test result: ok. 6 passed;' in tests and 'test result: FAILED' not in tests
    assert 'test result: ok. 1 passed;' in actual and 'test result: FAILED' not in actual
    assert 'test result: FAILED' not in workspace and 'error:' not in workspace and 'Doc-tests memoweave_understanding' in workspace
    assert 'Finished' in lint and 'error:' not in lint
    dest=ROOT/'docs/交付记录/ING-003';evidence=dest/'evidence';evidence.mkdir(parents=True,exist_ok=True)
    performance={}
    for key in ('classify_ms','commit_ms','review_ms'):
        values=sorted(r[key] for r in report['pairs'] if r[key] is not None)
        performance[key]={'samples':len(values),'median':statistics.median(values),'p95':values[math.ceil(len(values)*.95)-1],'maximum':max(values)}
    compact={'pairs':len(manifest['pairs']),'unique_real_clips':len({p[side]['sample_id'] for p in manifest['pairs'] for side in ('left','right')}),'selection_sha256':manifest['selection_sha256'],'asr_report_sha256':manifest['asr_report_sha256'],'input_sha256':report['manifest_sha256'],'limits':manifest['limits']}
    for name,value in [('public-pair-results.json',report),('input-metadata.json',compact),('performance.json',performance)]:
        (evidence/name).write_text(json.dumps(value,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    for name,body in [('module-tests.log',tests),('public-pair-replay.log',actual),('workspace-tests.log',workspace),('workspace-clippy.log',lint)]:
        (evidence/name).write_text(body,encoding='utf8')
    (dest/'交付记录.md').write_text(f'''# ING-003 重复来源、可撤销关联与独立性

ING 层实现完成。模块仅管理来源关联，不写任务或执行；TSK 候选合并和 Core 的事件/清理装配仍由后续卡验收。实施、自审为 Codex，无外部独立人工审核声明。

## V1：100 组合成与 100 组公开音频转录配对

默认测试构造 100 个合成契约配对，覆盖长对齐与精确重叠、同句异时、不同对话、短句重复及自身回放：20/20 同源关联，80 个反例误合并 0。该组不是实际音频质量测试。

额外真实材料回放导入 40 段冻结的 AISHELL-4/FLEURS WAV 与既有实际 SenseVoice 输出，SHA 校验后在真实 SourceStore/SQLCipher 内构造 100 组配对。原录制日期保持未知，发生时刻、两台设备与 origin 是明确的仿真元数据，不冒充自然双端采集。结果同源归并 20/20 = 100%，反例误合并 0/80，全部 100 组中错误合并 0/100；短句/未知依据列为 Possible，没有自动合并。指标分母较小，且同一音频可用于不同反例，不能当作 100 场独立录音的泛化准确率。

传输幂等由稳定 SourceRef 保证（ING-002 的重投验证继续保留）；同字节查询只返回当前范围允许的元数据引用；同一事件则另外要求足够长且多样的原文对齐、独立设备、真实音频 sample 区间与低不确定性发生时间重叠。导入时刻、相邻窗口、同一句短命令、说话人名字、模型置信度都不是同源充分条件。

## V2：可撤销组与稳定来源

关联边、成员历史、组投影及 source.canonical.changed 在单写事务内更新，图 generation/CAS 防止丢更新。重复同一操作 100 次返回同一回执；不同请求不得复用同一 ID。合并、明确确认拆分、重启均保留 SourceRef、解析修订和成员映射历史。历史按来源索引查询。group_status 重验当前边，转录修订令旧关联进入复核并保留保守重复家族，不会凭证明过期自动增加独立支持。

所有关联回执的 creates_business_event 固定 false；测试确认没有 task/execution/reminder 事件。此处验收 ING 来源 ID/组映射及下游契约，不宣称尚未实现的 TSK 任务候选库已经整合。TSK-002 继续核对实际任务 ID 与双录去重。

## V3：支持数量与范围

两个双录来源归并后只形成一个 canonical 支持组；第三条独立反馈仍是另一组，合计 2 而非 3。撤销关联必须有 UserCorrection 的具体结构化确认；任意语句或模型声称用户同意不被接受。

RunOnly 使用会话图与 SourceStore 内存投影；合并、100 次重投、明确拆分和再次读取旧回执均不写 SQL/outbox/blob，来源不能以 LongTerm 读取。结束会话清空图历史和来源；撤权在最终提交前切断时，持久化及临时图均不改变。实际设备同步、生命周期物理清理和 Core 事件扇出不由本卡冒领。

## 性能与验证

公开材料 100 组回放中，关联判定 p95 {performance['classify_ms']['p95']:.3f}ms（100 次）、写入 p95 {performance['commit_ms']['p95']:.3f}ms（20 次）、关联有效性复核 p95 {performance['review_ms']['p95']:.3f}ms（20 次）。这是 debug Rust、热 SQLCipher 只读池及小关联分量，计时不包含音频导入或既有 ASR 推理；不能替代大历史/完整连续采集性能门禁。全部真实材料导入、处理、验证约 27 秒。

6 项默认测试、额外实际公开材料回放、工作区 all-features 测试和严格 Clippy 通过。复现先运行 evals/modules/ING/duplicate_replay.py，再运行 `cargo test -p memoweave-ingestion --test canonical_links actual_public_audio -- --ignored --nocapture`；默认测试直接运行对应 test target。Schema 与行为规范见 [来源关联](../../../specs/ingestion/canonical-links.md)。MVP Goal 仍 active。
''',encoding='utf8')
    print(json.dumps({'card':'ING-003','default_tests':6,'public_pairs':100,'distinct_real_clips':40,'mvp_complete':False}))


if __name__=='__main__':main()

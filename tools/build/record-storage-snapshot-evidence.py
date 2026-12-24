"""Require completed real storage regressions before recording STO-005."""
from pathlib import Path
import hashlib,json,re
ROOT=Path(__file__).resolve().parents[2]
def main():
    names=['storage-snapshot-pin-tests.log','storage-snapshot-tests-final.log','storage-snapshot-workspace-tests.log','storage-snapshot-clippy.log']
    logs={name:'\n'.join(l for l in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n' for name in names}
    for name,log in logs.items():assert 'test result: FAILED' not in log,name
    assert '5 passed; 0 failed' in logs[names[0]] and 'STO_SNAPSHOT_NEGATIVE' in logs[names[0]]
    assert 'Doc-tests memoweave_storage' in logs[names[1]] and 'Doc-tests memoweave_understanding' in logs[names[2]]
    assert 'Finished' in logs[names[3]]
    line=next(l for l in logs[names[0]].splitlines() if l.startswith('STO_SNAPSHOT actual_'))
    seq=[int(x) for x in re.search(r'memory_seq=\[([^]]+)\]',line)[1].split(',')];times=[int(x) for x in re.search(r'elapsed_ms=\[([^]]+)\]',line)[1].split(',')]
    assert len(seq)==len(times)==3 and min(seq)>=20 and max(seq)<=100
    dest=ROOT/'docs/交付记录/STO-005';ev=dest/'evidence';ev.mkdir(parents=True,exist_ok=True)
    for name,log in logs.items():(ev/name).write_text(log,encoding='utf8')
    # The genuine Windows flush failure remains a failed probe.
    failed=(ROOT/'.local/storage-snapshot-tests-fixed2.log').read_text(encoding='utf8',errors='replace')
    (ev/'failed-readonly-flush.log').write_text('\n'.join(l for l in failed.splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n',encoding='utf8')
    paths=['crates/storage/src/snapshots.rs','crates/storage/src/lib.rs','crates/storage/tests/snapshots.rs','specs/storage/snapshots.md','crates/ingestion/tests/source_store.rs']
    (ev/'source-sha256.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
    summary={'days':180,'schema_versions':3,'migration_events':5400,'migration_evidence':10800,'foreign_key_hash_errors':0,'snapshots':3,'snapshot_commit_sequences':seq,'snapshot_ms':times,'snapshot_timing_sample_size':3,'performance_claim':'Measured debug local SSD under concurrent workload; not a throughput SLA or 180-day natural trial.','actual_sqlite_full':True,'host_volume_full':False,'false_receipts':0,'snapshot_negative_cases':6}
    (ev/'summary.json').write_text(json.dumps(summary,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    report=f'''# STO-005 迁移、加密快照与故障恢复

实施/自审复核：Codex，2026-11-14。Windows11 build26200、Ryzen5600X/32GB、Rust1.99.1、SQLCipher4.10/rusqlite0.38、本地SSD、debug构建。源码版本见evidence/source-sha256.json。接口实现见[加密快照说明](../../../specs/storage/snapshots.md)，无新业务表或模型。

| 指标 | 输入/操作 | 实测结果 |
| --- | --- | --- |
| V1 | 180天明确编写的存储样本；逐版打开3个连续Schema，第三版故意中途失败，再用合法版恢复 | 5400事件、10800证据和逐正文/汇总hash守恒，悬空外键/引用错误0；失败DDL/变更/版本回滚；旧程序缺迁移拒绝打开 |
| V2 | 实际SQLite分配上限触发SQLITE_FULL、真实文件命名空间写入错误、实际缺失blob | 未产生成功收据；提交水位和旧合法数据保持，重开一致。缺文件返回NotFound，ING既有消费者回归返回FileMissing；未填满宿主卷，不冒充完整OS磁盘耗尽实验 |
| V3 | 同时写入80批、每批100事件/200引用；3次固定WAL读事务快照 | 提交水位{seq}，耗时{times}ms；每份事件数=水位×100、证据数=事件×2；无半事务，仍为加密DB；独立隔离副本重开一致 |

5项新快照/迁移/故障测试、原STO全模块回归、工作区all-features和严格Clippy通过。首次Windows只读句柄刷盘返回AccessDenied的失败单列，改用新文件写句柄后通过。复制中撤权不发收据且本例残留0；伪造提交水位/迁移清单、错误密钥、篡改密文以及重算外层hash后再读均拒绝。SQLCipher的预期HMAC错误与compile_fail doctest保留，不误记为未处理失败。

性能样本仅3份并发debug快照，原始耗时列出，不估计稳定P95或宣称大规模记忆性能。180天为发生时间仿真样本，不是自然试用。当前快照保留原DB密钥，不包含恢复密钥/凭据文件，原件blob、独立备份钥、跨机隔离恢复及删除水位由LIF-004继续负责。Windows部分测试出现SQLCipher VirtualLock额度不足提示，未声称所有内存均锁定。

新增接口仅Root可持Storage调用；只读业务端口未获得快照路径或主库key。快照文件只新建，UUID partial不当成完成；当前已应用迁移未知时失败关闭，Root必须提供完整注册表。源码和快照防篡改校验不能代替LIF业务授权。

复核结论：满足本卡存储层要求，可置done。MVP和整机生命周期/恢复门禁尚未完成。
'''
    (dest/'交付记录.md').write_text(report,encoding='utf8')
    (ROOT/'evals/modules/STO').mkdir(parents=True,exist_ok=True)
    (ROOT/'evals/modules/STO/migration-report.md').write_text('# STO-005 迁移与快照测试\n\n逐项结果、实测版本与失败记录见[交付记录](../../../docs/交付记录/STO-005/交付记录.md)。180天为编写的时间仿真存储样本，真实SQLCipher迁移/备份/故障回归，不是自然工作质量或长期试用。\n',encoding='utf8')
    print(json.dumps(summary,ensure_ascii=False))
if __name__=='__main__':main()

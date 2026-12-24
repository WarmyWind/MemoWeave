"""Record IDN-004 only from actual module/consumer/worker evidence, never vectors."""
from pathlib import Path
import hashlib,json,re
ROOT=Path(__file__).resolve().parents[2]
def clean(name):return '\n'.join(s for s in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in s and 'linker stdout:' not in s)+'\n'
def main():
    tests=clean('identity-feedback-final-tests.log');lint=clean('identity-feedback-final-clippy.log');actual=clean('identity-feedback-native.log')
    required=['manual_identity_is_local_persistent','wrong_confirmation_cannot_commit','delete_original_keeps_features','whole_source_deletion_rebuilds','unified_lifecycle_withdraws','explicitly_reenrolling_revoked','guarded_matching_reloads','binary_only_keeps_confirmed','local_identity_reassessment_updates_unconfirmed']
    assert all(name in tests for name in required) and '12 passed; 0 failed; 3 ignored' in tests and '31 passed; 0 failed; 1 ignored' in tests
    assert 'Finished' in lint and 'IDN_ACTUAL_LIFECYCLE' in actual and '1 passed; 0 failed' in actual
    assert all('test result: FAILED' not in s and '\nerror:' not in s and 'error[' not in s for s in [tests,lint,actual])
    report=json.loads((ROOT/'artifacts/identity/feedback-native.json').read_text());assert report['actual_appcontainer_vad_cam'] and report['actual_sqlcipher'] and report['strict_enrollments']==3 and report['new_inferences_during_controls_and_ten_replays']==0 and report['feature_erasure_remaining_vectors']==0
    pin=json.loads((ROOT/'.local/identity-feedback-native-source-pin.json').read_text());assert all(hashlib.sha256((ROOT/p).read_bytes()).hexdigest()==sha for p,sha in pin.items()),'Actual worker source pin changed; review/re-run before recording'
    dest=ROOT/'docs/交付记录/IDN-004';ev=dest/'evidence';ev.mkdir(parents=True,exist_ok=True)
    for name,text in [('module-and-consumer-tests.log',tests),('clippy.log',lint),('actual-worker-lifecycle.log',actual)]:(ev/name).write_text(text,encoding='utf8')
    for name in ['identity-feedback-first-tests.log','identity-feedback-withdrawal-tests.log','identity-feedback-clippy-first.log']:(ev/('failed-'+name)).write_text(clean(name),encoding='utf8')
    (ev/'actual-worker-metrics.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n',encoding='utf8');(ev/'actual-worker-source-pin.json').write_text(json.dumps(pin,indent=2)+'\n',encoding='utf8')
    paths=[p for p in (ROOT/'crates/identity').rglob('*') if p.is_file()]+[ROOT/'crates/tasks/src/upsert.rs',ROOT/'crates/tasks/src/upsert/commands.rs',ROOT/'crates/tasks/tests/cases/identity_feedback.rs']+[p for p in (ROOT/'specs/identity').glob('*') if p.is_file()]
    (ev/'source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text('''# IDN-004 局部纠错、撤销与样本删除

实施/自审复核：Codex，2026-11-14。Windows11 build26200、Rust1.99.1、SQLCipher4.10，实际AppContainer内本地Silero/CAM++ CPU4线程，模型身份与源SHA见evidence。接口/迁移2/3及边界见[实现说明](../../../specs/identity/revisions-lifecycle.md)。本卡前置从质量卡IDN-003调整为已冻结登记接口IDN-002，依据见[依赖记录](../../../specs/identity/feedback-dependency-change.md)；没有降低自动匹配质量门槛。

| 指标 | 实际操作 | 结果 |
| --- | --- | --- |
| V1 | 实际SQLCipher/ING/MEM/IDN人工修正，UND验证器与TSK消费者重评估；未确认/人工确认交办人各一场景 | 未确认任务同ID更新交办人；已确认字段保持原值并生成明确冲突候选；目录姓名不改，另一音段身份不变。错误初始识别和转写/角色为受控契约真值，不冒充自然识别错误率 |
| V2 | 独立删除登记原音、撤销全部特征；统一FND participant原音/整段清理；实际3段严格AMI登记后删一来源并重建 | 只删原音后特征仍可用；撤销后当前匹配端口拒绝旧profile缓存，SQL中可用向量0，独立获准原音可读；整段删除只复用剩余特征，不调用模型重提取；旧历史清理，blob删除队列完成后才回完成 |
| V3 | 十次旧观察/修正/删除重放、新阈值标签、实际表示重解析、R1结束、重建仓储读取 | 人工边界不被旧自动结果覆盖；撤回历史反馈清旧历史并回待核对，不恢复旧错认；新明确反馈可提交；已失权来源无法重新登记且新增推理0。显式reenroll_voice须新同意，旧同意在重新登记后仍拒绝 |

八个新增身份/生命周期场景组通过；TSK两种确认场景通过。IDN/TSK/Root/LIF消费者普通回归77项通过，忽略项未计为执行；其中实际本地模型生命周期测试另行显式执行并通过：3段公开AMI、6次真实推理，清理/十次重放新增推理0。发布者仅日精度日期保留，测试发生时间标记simulation_override；不宣称自然用户同意、现场录音或声纹准确率。实际耗时见JSON，向量/PCM未入git。严格Clippy通过，首次类型/生命周期事务失败与修正日志保留。

EnrollmentSample.feature新增可空擦除态，旧非空记录仍读取为Some；消费者与生成Schema同步。匹配每次复核当前profile/修订、来源与Root作业；Root仍须绑定真实MDL输出和当前提交门。身份修订与声纹登记通过一个IDN生命周期参与者公开，导出明确不包含声纹/登记样本/身份负反馈，业务事实由MEM导出。跨模块只使用公开接口，无生产依赖新增，TSK的IDN仅为dev测试依赖。

模块验收不表示全局启动器、桌面反馈操作、在途上下文和页面失效传播已装配，也不代表SSD/WAL/旧备份已无可恢复副本；这些由后续Root/UI/STO/LIF门禁继续验证。IDN-003自动认人覆盖失败仍保持in_progress，未借本卡放行。自审：V1/V2/V3所需模块、实际模型/存储和消费者层级通过，可置done；MVP仍未完成。
''',encoding='utf8')
    print(json.dumps({'IDN004':'module_and_consumer_accepted','regression_tests':sum(int(x) for x in re.findall(r'test result: ok\. (\d+) passed;',tests)),'real_worker_controls':report['strict_enrollments'],'IDN003':'still_in_progress','MVP':'incomplete'}))
if __name__=='__main__':main()

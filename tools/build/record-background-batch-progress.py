"""Freeze real background-batch progress without accepting the unfinished card."""
from pathlib import Path
import hashlib
import json

ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/ING/evidence-progress/background-batches'


def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()


def clean(path):
    raw=path.read_bytes();text=raw.decode('utf-16' if raw[:2] in (b'\xff\xfe',b'\xfe\xff') else 'utf8')
    return '\n'.join(s for s in text.splitlines() if not any(k in s for k in ('LNK4099','libopenssl_sys','sqlcipher_mlock','linker stdout:')))+'\n'


def main():
    native=json.loads((ROOT/'artifacts/desktop/batch-background-native.json').read_text(encoding='utf8'))
    assert len(native['checks'])==5 and all(c['passed'] for c in native['checks']) and not native['page_errors']
    latest_log=ROOT/'.local/1115-batch-background-native-final.log'
    assert all('PASS '+c['name'] in clean(latest_log) for c in native['checks']), 'native run has not finished'
    assert (ROOT/'artifacts/desktop/batch-background-native.json').stat().st_mtime_ns >= latest_log.stat().st_mtime_ns-2_000_000_000, 'stale native artifact'
    assert native['actual_process_tree_kill'] and native['actual_local_ocr_asr']
    assert sha(ROOT/native['binary_file'])==native['binary_sha256']
    cold=json.loads((ROOT/'artifacts/import/batch-cold-root.json').read_text(encoding='utf8'))
    assert cold['completed_before_shutdown']==20 and cold['completed_after_reopen']==100 and cold['source_permission_metadata_masked']
    cancel=json.loads((ROOT/'artifacts/import/batch-cancel.json').read_text(encoding='utf8'))
    assert cancel['passed'] and all(r['late_representation_writes']==0 for r in cancel['rows'])
    logs={
        'ledger-tests.log':('.local/1115-batch-jobs-tests.log',[3]),
        'actual-root.log':('.local/1115-batch-root-actual-final.log',[3]),
        'actual-single-file-regression.log':('.local/1115-batch-import-actual-regression.log',[6,5]),
        'native.log':('.local/1115-batch-background-native-final.log',[]),
        'clippy.log':('.local/1115-batch-background-clippy.log',[]),
        'native-build.log':('.local/1115-batch-background-native-build.log',[]),
        'frontend-build.log':('.local/1115-batch-ui-build.log',[]),
    }
    OUT.mkdir(parents=True,exist_ok=True)
    for dest,(source,counts) in logs.items():
        text=clean(ROOT/source)
        for n in counts:assert f'test result: ok. {n} passed; 0 failed; 0 ignored;' in text,source
        if dest in ('clippy.log','native-build.log'):assert 'Finished `dev` profile' in text
        (OUT/dest).write_text(text,encoding='utf8')
    for name,value in [('native.json',native),('actual-root.json',cold),('actual-cancel.json',cancel)]:
        (OUT/name).write_text(json.dumps(value,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    for name in ['batch-background-preview.png','batch-background-running.png','batch-background-finished.png']:
        (OUT/name).write_bytes((ROOT/'artifacts/desktop'/name).read_bytes())
    failure=ROOT/'.local/1115-batch-background-first-navigation-failure.json'
    if failure.exists():(OUT/'first-native-navigation-failure.json').write_bytes(failure.read_bytes())
    (OUT/'first-native-navigation-failure.log').write_text(clean(ROOT/'.local/1115-batch-background-native.log'),encoding='utf8')
    sources=['crates/ingestion/src/batch_jobs.rs','crates/ingestion/src/source_lifecycle.rs','crates/ingestion/tests/batch_jobs.rs','crates/app-runtime/src/desktop_batch_imports.rs','crates/app-runtime/src/desktop_imports.rs','crates/app-runtime/src/import_jobs.rs','crates/app-runtime/src/schema.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/tests/desktop_batches.rs','crates/desktop-api/src/lib.rs','apps/windows/src/features/import/BatchImports.tsx','apps/windows/src/bridge.ts','evals/modules/UIW/batch-background-native.cjs']
    (OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in sources},indent=2)+'\n',encoding='utf8')
    metrics={'accepted':[],'in_progress':['ING-007'],'tests_passed':17,'actual_native_checks':5,'root':cold,'cancel':cancel,'native':native['metrics'],'native_process_kill':True,'actual_local_ocr_asr':True,'agent_answer_during_import_tested':False,'automatic_UND_MEM_workflow_complete':False,'NTF_003_complete':False,'MVP_complete':False}
    (OUT/'metrics.json').write_text(json.dumps(metrics,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    receipt=ROOT/'docs/交付记录/ING-007/交付记录.md';receipt.parent.mkdir(parents=True,exist_ok=True)
    receipt.write_text('''# ING-007 后台批量处理增量记录

2026-11-15；实施与自审Codex；仍进行中，未接受整卡。Windows11、实际默认Root/WebView2、DPAPI/SQLCipher、Import AppContainer及本地OCR/SenseVoice。

| 验证指标 | 已完成证据与边界 |
| --- | --- |
| V1 混合100份与界面可用 | 原生COM选择94份显式编写Markdown、3份SHA锁定公开工作文档、1份公开语音、1张公开图片和坏PDF。99项实际读取、1项格式失败，真实音频/图片产生非空转录/OCR。可切换时间线/对话/设置并查询进度；未在导入同时运行真实Agent回答。 |
| V2 20项后恢复 | 独立默认Root在恰好完成20项、下一原生进程阻塞时关闭，再冷开完成100项；前20项revision/attempt保持。另有实际应用进程树强制终止与重开，已确认项未重复，剩余混合文件恢复。 |
| V3 取消/撤权/失败 | 真实原生解析在途取消与关闭记忆后，迟到文本写入0，原件已存状态保留；坏PDF真实重试仍失败。实际来源删除擦除批次文件名/别名/mtime/result；单独撤回来源权限也遮蔽其元数据。完整模型退出通知和UND/MEM自动整理仍待接线。 |

[冻结指标](../../../evals/modules/ING/evidence-progress/background-batches/metrics.json)、[实际原生结果](../../../evals/modules/ING/evidence-progress/background-batches/native.json)、[契约与剩余范围](../../../specs/ingestion/background-batches.md)。17项Rust测试（含显式运行的原有单文件/R1/原生作业检查）、5项真实原生检查、前端构建及严格Clippy通过；不同Root与WebView查询延迟及冷启动分列在指标中，不混成整机p95。

批次账本归ING，OPS共用原有保留/租约/本地解析/索引流程；列表只返回固定状态计数，逐项信息按需读取。原件实际接收后才Queued，未保存输入恢复时MissingInput，Parsed仍表示等待工作整理。第一轮原生自动化因切页后未重新选中批次而超时，保留失败；修正导航后实际重跑通过。曾修正测试迁移链不完整及Clippy发现的条件写法，不作为功能成果。

整卡仍需：完整后台UND/MEM工作流、NTF-003所有实际生产者与故障通知、导入同时真实Agent问答。关联内容等待选择、版本家族和采用冲突属于后续卡。此记录不表示ING-007或MVP完成。
''',encoding='utf8')
    print(json.dumps({'tests_passed':17,'native_checks':5,'in_progress':'ING-007','accepted':[]}))


if __name__=='__main__':main()

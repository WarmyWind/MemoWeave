"""Archive bounded import-intent integration evidence; no user file contents."""
from pathlib import Path
import hashlib,json
ROOT=Path(__file__).resolve().parents[2]
def clean(name):
    return '\n'.join(l for l in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n'
def main():
    names=['import-intent-final-tests.log','import-intent-clippy-final.log']
    logs={n:clean(n) for n in names}
    assert '30 passed; 0 failed; 1 ignored' in logs[names[0]] and 'import_intent_cases::' in logs[names[0]]
    assert 'Finished' in logs[names[1]]
    assert all('test result: FAILED' not in s and 'error[' not in s and '\nerror:' not in s for s in logs.values())
    dest=ROOT/'docs/交付记录/ING-005';ev=dest/'evidence';ev.mkdir(parents=True,exist_ok=True)
    for name,body in logs.items():(ev/name).write_text(body,encoding='utf8')
    for name in ['ing-import-intent-first-check.log','import-intent-full-tests.log']:(ev/('failed-'+name)).write_text(clean(name),encoding='utf8')
    paths=['crates/ingestion/src/import_intent.rs','crates/ingestion/src/lib.rs','crates/tasks/tests/assignment.rs','crates/tasks/tests/cases/import_intent.rs','specs/ingestion/import-intent.md','evals/modules/ING/import-to-memory.md']
    (ev/'source-sha256.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text('''# ING-005 历史导入、用途与记忆交接

实施/自审：Codex，2026-11-14；Windows 11 build26200、Rust1.99.1、SQLCipher4.10。接口边界见[实现说明](../../../specs/ingestion/import-intent.md)，逐项操作见[验证说明](../../../evals/modules/ING/import-to-memory.md)，代码 SHA 和实际构建/回归日志在 evidence。

| 指标 | 实际操作 | 结果 |
| --- | --- | --- |
| V1 | 10-12 原话明天、11-13 导入；真实 MEM/TSK 写入、10 次提醒轮询、无日期对照 | 期限 10-13、获知 11-13；零旧通知/提醒计划；未知原日期保持 Review，不按导入日推算 |
| V2 | 相同字节改名、前版不同内容、正式模板；真实 byte_references、MEM 保护人工期限；10 次重复旧提案 | 指纹识别引用，未将相同字节合并业务事件；版本待核对，人工期限不变；模板旧日期不固定为本次值，NoTask；gate 撤销旧计划拒绝 |
| V3 | R1 用途采用到当前任务，再结束 TSK/MEM/ING | 当前 run 可读；长期来源读取拒绝；TSK SQL 业务表零、memory_seq 不变；结束后来源计划和任务均不可读 |

新增三个跨模块场景组通过；ING 与 TSK 现有模块回归和严格 Clippy 通过。忽略的真实模型/公开解析测试没有被计为本次执行，沿用各卡独立已有证据。抽取输出/角色为受控契约输入，本卡不增加真实模型质量结论。首次编译类型错误及修正保留，未掩盖失败。

生产模块依赖未增加：ING 不读取 MEM/UND/TSK 私表，测试在消费者侧装配；没有新增 wire DTO/迁移。Root 在交接前调用 revalidate、消费者提交再检查权限/CAS。统一启动器/导入 UI/完整生命周期仍在后续系统装配范围，本卡不代表整机 MVP 完成。自审：V1/V2/V3 的模块和公开接口集成验收通过，可置 done。
''',encoding='utf8')
    print('ING-005 archived: historical import/proposal/reminder contracts passed; MVP remains incomplete')
if __name__=='__main__':main()

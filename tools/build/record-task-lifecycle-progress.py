"""Archive task-owned lifecycle tests/performance; never mark the MVP complete."""
from pathlib import Path
import hashlib
import json
import re

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "evals/modules/TSK/evidence-progress/lifecycle"


def clean(name):
    return "\n".join(line for line in (ROOT / ".local" / name).read_text(encoding="utf8", errors="replace").splitlines() if "LNK4099" not in line and "linker stdout:" not in line) + "\n"


tests = clean("task-lifecycle-final-tests.log")
lint = clean("task-lifecycle-final-clippy.log")
perf = clean("task-lifecycle-performance-isolated.log")
for log in [tests, lint, perf]:
    assert "test result: FAILED" not in log and "\nerror:" not in log and "error[" not in log
assert "Finished" in lint
for case in ["actual_duplicate_merge_backup", "writer_rechecks_authority", "reparse_preserves_explicit", "reused_lifecycle_operation"]:
    assert case in tests
metrics = json.loads(re.search(r"TASK_LIFECYCLE_PERF (\{[^\n]+\})", perf)[1])
assert metrics["actual_sqlcipher"] and metrics["seed_tasks"] == 200
assert metrics["inspect_samples"] == 30 and not metrics["model_called"]
passed = sum(map(int, re.findall(r"test result: ok\. (\d+) passed;", tests)))
OUT.mkdir(parents=True, exist_ok=True)
for name, content in [("tests.log", tests), ("clippy.log", lint), ("performance.log", perf), ("initial-unsupported-scope-failure.log", clean("task-lifecycle-tests-second.log"))]:
    (OUT / name).write_text(content, encoding="utf8")
(OUT / "metrics.json").write_text(json.dumps(metrics, indent=2) + "\n", encoding="utf8")
paths = ["crates/tasks/src/task_lifecycle.rs", "crates/tasks/src/upsert.rs", "crates/tasks/src/upsert/commands.rs", "crates/tasks/src/upsert/task_associations.rs", "crates/tasks/tests/cases/lifecycle.rs", "crates/tasks/tests/assignment.rs", "crates/tasks/Cargo.toml", "crates/app-runtime/src/schema.rs", "specs/tasks/lifecycle.md"]
(OUT / "source-sha256.json").write_text(json.dumps({p: hashlib.sha256((ROOT / p).read_bytes()).hexdigest() for p in paths}, indent=2) + "\n", encoding="utf8")
(OUT.parent.parent / "lifecycle-progress.md").write_text(f'''# 任务生命周期端口与实测

2026-11-14，Codex 实施与自审。已实现 [TSK 生命周期端口 v2](../../../specs/tasks/lifecycle.md)：真实 SQLCipher、ING/MEM/TSK 和 FND ParticipantRegistry 消费者；TSK 迁移 4 已加入统一 Root schema。夹具的模型提案、时钟、角色与授权是明确的控制输入，不作为模型质量或生产授权接线通过。

本轮任务/Root 普通执行 {passed} 次通过，包含 example 重复执行和子进程守卫；ignored 未当作实际运行。严格 Clippy 通过。11 个新增功能用例覆盖删除/排除、冷构造拒绝来源、候选、真实拆合备份、确认保留/撤销、重解析、用途边界、操作冲突、分页导出、最终授权撤回与事务回滚。首轮误将长期来源传给 R1，ING 正确拒绝；原失败留档，现验证严格范围及真实 end_run，不放宽提供方权限。

独立性能运行是 debug 构建、200 条实际持久任务，30 次依赖扫描 p50 {metrics['inspect_p50_ms']:.2f} ms、p95 {metrics['inspect_p95_ms']:.2f} ms；清理 100 个来源的单次耗时 {metrics['cleanup_single_ms']:.2f} ms。初始化耗时 {metrics['seed_ms']:.2f} ms 单列，不混入查询计时。来源和任务文本为编写的合同用例，未调用模型；本次不是互联网语料质量测试或万条长期性能验收，现有真实语料结果另存 VAL/SPC/SCR/IDN。

日志、指标、对应源码 SHA 见 [evidence-progress/lifecycle](evidence-progress/lifecycle)。生产 Root 的 LIF 屏障、到期调度和全部模块取消/等待仍未接齐，LIF-003 与 MVP 均未完成，Goal 保持 active。独立 RAM 提醒缓存仍需由 Root 的会话结束组合统一结束；本端口删除持久待发送计划并使旧代次失效，不宣称完成全局取消。
''', encoding="utf8")
print(json.dumps({"ordinary_test_executions": passed, "performance": metrics, "MVP_complete": False}))

"""Record real profile bootstrap and the unified LIF migration fix."""
from pathlib import Path
import hashlib
import json
import re

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/OPS/evidence-progress/profile-foundation'


def clean(name):
    return '\n'.join(s for s in (ROOT / '.local' / name).read_text(encoding='utf8', errors='replace').splitlines() if 'LNK4099' not in s and 'linker stdout:' not in s) + '\n'


tests = clean('profile-and-schema-final-tests.log')
lint = clean('profile-final-clippy.log')
required = ['ROOT_PROFILE actual_dpapi=true actual_sqlcipher=true', 'ROOT_PROFILE_MISSING cases=4', 'ROOT_PROFILE_AUTH actual_dpapi_tamper_denied=true',
            'ROOT_PROFILE_POLICY actual_policy_gate=true no_fixture_allow=true', 'ROOT_PROFILE_ORPHAN cases=2', 'ROOT_PROFILE_CRASH actual_child_exit=73',
            'LIF_SCHEMA accepted_portable_v2_preserved=true retention_v3=true temporary_v4=true', 'LIF_SCHEMA conflicting_unreleased_prototype_rejected=true',
            'LIF_PORTABLE objects=9 originals=1', 'R1_CRASH actual_child_exit=73', 'CHAT_SCOPE same_message=true same_r1_run=true']
assert all(marker in tests for marker in required)
for body in [tests, lint]:
    assert 'test result: FAILED' not in body and 'error[' not in body and '\nerror:' not in body
assert 'Finished' in lint
executions = sum(map(int, re.findall(r'test result: ok\. (\d+) passed;', tests)))
opening = list(map(float, re.findall(r'\bopen_ms=([\d.]+)', tests)))
OUT.mkdir(parents=True, exist_ok=True)
(OUT / 'tests.log').write_text(tests, encoding='utf8')
(OUT / 'clippy.log').write_text(lint, encoding='utf8')
(OUT / 'initial-data-route-enum-mismatch.log').write_text(clean('profile-second-check.log'), encoding='utf8')
paths = [
    'crates/app-runtime/src/profile.rs', 'crates/app-runtime/src/schema.rs', 'crates/app-runtime/src/lib.rs',
    'crates/app-runtime/Cargo.toml', 'crates/app-runtime/tests/profile_bootstrap.rs', 'crates/app-runtime/tests/artifact_handoff.rs',
    'crates/lifecycle/src/lib.rs', 'crates/lifecycle/src/export.rs', 'crates/lifecycle/src/retention.rs',
    'crates/lifecycle/src/temporary_scope.rs', 'crates/lifecycle/tests/migration_upgrade.rs',
    'crates/lifecycle/tests/retention.rs', 'crates/lifecycle/tests/temporary_crash.rs',
    'specs/lifecycle/retention-temporary.md', 'specs/operations/local-profile.md',
]
(OUT / 'source-sha256.json').write_text(json.dumps({p: hashlib.sha256((ROOT / p).read_bytes()).hexdigest() for p in paths}, indent=2) + '\n', encoding='utf8')
metrics = {'ordinary_test_executions': executions, 'not_unique_scenarios': True, 'actual_profile_open_ms': opening,
           'actual_dpapi': True, 'actual_sqlcipher': True, 'actual_process_exit_codes': [73], 'supported_lif_versions': [1,2,3,4],
           'unreleased_conflicting_prototype_auto_migrated': False, 'profile_is_default_desktop_launcher': False, 'MVP_complete': False}
(OUT / 'metrics.json').write_text(json.dumps(metrics, indent=2) + '\n', encoding='utf8')
(ROOT / 'evals/modules/OPS/profile-foundation-progress.md').write_text(f'''# 真实本机资料与统一迁移基础

2026-11-14，Codex实施/自审。继续MVP Goal，OPS-002尚未满足上游质量/集成前置，未将其置done或伪装为系统就绪；本次先完成Root资料基础与LIF提供方兼容修复。默认Windows启动器仍为DisconnectedCore，后续必须接入真实工厂及每能力就绪检查。

LocalProfile使用实际随机主密钥、当前Windows用户DPAPI、受认证技术身份、SQLCipher和排他文件句柄，未引用固定密钥或测试Setup。Root owner仅为技术ID，未自动生成MEM人物、工作记录或任何权限。实际POL默认拒绝，记忆授权不升级感知/执行/云端；期限写门通过当前POL决定，撤销即拒绝。网络路径/相对路径、Windows保留文件别名、损坏或缺失关键资料拒绝，不用新密钥/新空库掩盖丢失。认证完成标记也验证主库丢失；未发布资料头半写恢复只处理本模块技术文件。真实exit(73)后旧身份可解封、系统锁释放。

装配时发现LIF保留期限原型错误重用了既有导入/备份版本2。保留已接受的LIF-2及SQL校验不变，期限/临时运行改为3/4，新增唯一migrations入口，Root实际Schema与集成测试共享注册。真实旧LIF-2库关闭→升级→重开，导入原字节不变；冲突原型库拒绝，不静默重解释版本。早期阶段证据继续保留其原型编号，本次归档记录当前受支持链。

Root与LIF本轮{executions}次普通测试执行通过，包含example复用和子进程入口的空守卫，不作独立业务场景数量；真实崩溃由父测试验证。另有实际LIF portable往返、保留期限/10000条元数据热读、临时清理与只读对话范围回归，ignored未当执行。严格Clippy通过。当前资料基础打开样本{opening}ms，仅表示真实资料/加密/Schema/POL初始化，未包含模型校验、后台感知或发布启动上限，不与此前54秒调试权重验证混用。

尚需默认入口、业务提供方实际装配、完整生命周期参与者、定时清理、模型/Agent配置、来源控制和手机结果同步；IDN质量失败、WAC真实设备边界及其他P0缺口继续保留。未宣称已启用生产持久化类型、全部能力、30天自然试用或MVP完成。契约见[本机资料](../../../specs/operations/local-profile.md)和[LIF期限/临时运行](../../../specs/lifecycle/retention-temporary.md)，证据见[evidence-progress/profile-foundation](evidence-progress/profile-foundation)；Goal保持active。
''', encoding='utf8')
print(json.dumps(metrics))

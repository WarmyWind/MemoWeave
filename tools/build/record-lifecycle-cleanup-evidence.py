"""Archive actual lifecycle cleanup, SQLCipher races and native local BGE checks."""
import hashlib
import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def main():
    names = ['lifecycle-pipeline-tests.log', 'lifecycle-all-clippy.log',
             'lifecycle-bge-real.log', 'lifecycle-workspace-tests.log']
    logs = {}
    for name in names:
        raw = (ROOT / '.local' / name).read_text(encoding='utf8', errors='replace')
        value = '\n'.join(line for line in raw.splitlines()
                          if 'LNK4099' not in line and 'linker stdout:' not in line) + '\n'
        assert 'error:' not in value and 'test result: FAILED' not in value, name
        logs[name] = value
    pipeline = logs[names[0]]
    for marker in ['LIF_ACTUAL four_adapters=true marker_rows=0',
                   'LIF_BLOCKED actual_ing_adapter=true deny_before_physical=true',
                   'LIF_CANONICAL actual_link_adapter=true controlled_speech_aliases=2']:
        assert marker in pipeline, marker
    race = re.search(r'LIF_RACES rounds=100 seed=20261114 resurrected=0 accepted_before_deletion=(\d+) indexed_before_deletion=(\d+) elapsed_ms=([\d.]+)', pipeline)
    assert race and int(race[1]) >= 34 and int(race[2]) >= 34
    assert 'Finished' in logs[names[1]]
    assert 'LIF_BGE actual_appcontainer=true removed_source_vectors=0 independent_vectors=1 invalid_active_generation=false' in logs[names[2]]
    assert '1 passed; 0 failed; 0 ignored' in logs[names[2]]
    dest = ROOT / 'docs/交付记录/LIF-002'
    evidence = dest / 'evidence'
    evidence.mkdir(parents=True, exist_ok=True)
    for name, content in logs.items():
        (evidence / name).write_text(content, encoding='utf8')
    paths = [p for parent in ['crates/lifecycle', 'crates/ingestion', 'crates/memory',
                              'crates/understanding', 'crates/retrieval']
             for p in (ROOT / parent).rglob('*.rs')]
    (evidence / 'source-sha256.json').write_text(json.dumps({
        p.relative_to(ROOT).as_posix(): hashlib.sha256(p.read_bytes()).hexdigest()
        for p in sorted(paths)}, indent=2) + '\n', encoding='utf8')
    metrics = {'race_rounds': 100, 'seed': 20261114, 'resurrected': 0,
               'adopted_before_deletion': int(race[1]),
               'indexed_before_deletion': int(race[2]), 'elapsed_ms': float(race[3]),
               'actual_adapters': ['ING', 'MEM', 'UND', 'RET'],
               'new_inference_in_race': False, 'native_bge_checked': True}
    (evidence / 'metrics.json').write_text(json.dumps(metrics, indent=2) + '\n', encoding='utf8')
    (dest / '交付记录.md').write_text(f'''# LIF-002 先行拒绝与实际反向清理

实施、自审：Codex。Windows11/NTFS，Rust1.99.1、SQLCipher4.10，真实ING/MEM/UND/RET公开参与者组合；提供方各自拥有迁移和私有表，LIF不跨表清理。公共变更、迁移和消费者验证见各模块specs中的lifecycle-cleanup文档。

V1：实际ING适配器故意阻塞在物理清理前，来源数据库尚未删除时读取已经拒绝；另一独立删除仍可完成。元数据拒绝账本持久化后才能确认，重启继续拒绝，失败回执保持pending并可幂等重试。失效回调失败不假报完成。RunOnly/未知用途拒绝写入持久删除账本。旧ContextPackage、期间扫描、模型返回及索引消费在epoch变化后拒绝。

V2：单一支持事实撤回；多来源事实仅从仍有效的独立精确证据重新校验并生成新修订，不继承原确认和核验。不同日期反例不保留旧值。ING按确切修订清除依赖表示，后来的独立表示保留；真实Windows文件锁导致blob待清理，解锁重试后归零。实际四模块正文列扫描私有标记为0，独立事件保留。受控中文TTS音频及增益变体，经真实CanonicalLinks登记为2份同源别名，忘掉事件后两份文字/加密原件均移除；这不是自然双麦或新ASR质量成绩。

V3：固定种子20261114打乱100轮（34轮先采纳、33轮先删、33轮并发），实际Memory提交、FTS写入和删除执行；已有{race[1]}次采纳、{race[2]}次索引成功发生在删除前，最终复活0，耗时{race[3]}ms。模型返回为明确编写的类型化输出重放，未运行新Qwen推理，不能作为模型质量成绩。重试幂等，16类模块正文列及FTS自然键检查无残留。

另显式运行ignored真实本地BGE/AppContainer测试：固定公开Kubernetes材料产生2个实际向量，删除来源A后A向量0、独立C向量1；受影响代次退出active，不把残缺向量集当完整索引。默认集成4项+契约4项+持久账本4项、MEM/ING提供方实际存储测试、生产代码全工作区测试及最终严格Clippy通过。BGE独立运行通过，无跳过冒充成绩。公共三语言契约24例/5检查通过。

本卡local_complete仅覆盖已装配本机参与者。备份、离线手机、管理外导出、WAL/SSD取证级擦除和系统恢复不在本卡成绩内。当前适配器尚不声明export能力，完整持久类型启用仍受注册门禁限制，后续LIF/OPS必须补齐；未据此宣称应用已装配或MVP完成。
''', encoding='utf8')
    out = ROOT / 'evals/modules/LIF/deletion.md'
    out.write_text('''# 真实删除与并发验收

运行 `cargo test -p memoweave-lifecycle -p memoweave-memory -- --nocapture`；真实BGE另运行 `cargo test -p memoweave-lifecycle --test actual_pipeline actual_local_bge_vectors -- --ignored --nocapture`。需要已下载的固定公开语料、本地BGE、Python/JobBound AppContainer环境。

四模块实际适配器、100轮固定种子并发、受控同源音频及SQLCipher残留扫描见[交付记录](../../../docs/交付记录/LIF-002/交付记录.md)。类型化模型返回重放不是新推理质量测评；合同替身测试与实际适配器证据分别记录。
''', encoding='utf8')
    print(json.dumps(metrics))


if __name__ == '__main__':
    main()

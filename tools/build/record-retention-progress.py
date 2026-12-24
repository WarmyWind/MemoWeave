"""Keep partial LIF-003 evidence without claiming absent Root/device cleanup."""
import hashlib
import json
import re
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]
def clean(name):return '\n'.join(l for l in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n'
tests=clean('lifecycle-retention-final-tests.log');lint=clean('lifecycle-retention-final-clippy.log')
assert 'R1_CRASH actual_child_exit=73' in tests and 'RETENTION_PERF ' in tests and 'registered_additional_owner_is_not_omitted' in tests
assert 'test result: FAILED' not in tests and 'error[' not in tests and 'Finished' in lint and '\nerror:' not in lint
metrics=json.loads(next(line.split('RETENTION_PERF ',1)[1] for line in tests.splitlines() if line.startswith('RETENTION_PERF ')))
passed=sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',tests)))
out=ROOT/'evals/modules/LIF/evidence-progress';out.mkdir(parents=True,exist_ok=True)
for name,body in [('retention-tests.log',tests),('retention-clippy.log',lint),('initial-retention-migration-failure.log',clean('lifecycle-retention-tests-second.log'))]:(out/name).write_text(body,encoding='utf8')
(out/'retention-metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8')
paths=[p for p in (ROOT/'crates/lifecycle/src').rglob('*.rs')]+[ROOT/'crates/lifecycle/tests/retention.rs',ROOT/'crates/lifecycle/tests/temporary_crash.rs',ROOT/'crates/ingestion/src/source_store.rs']
(out/'retention-source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
(ROOT/'evals/modules/LIF/retention-progress.md').write_text(f'''# LIF-003 部分实现与真实验证

2026-11-14，Codex实施/自审，Windows11/Rust1.99.1/debug/SQLCipher。独立绝对期限、业务缩短预览、技术运行登记与恢复已实现，[契约约束](../../../specs/lifecycle/retention-temporary.md)。全局Root接线和业务逐记录/远端真实清理未完成，本卡保持in_progress，不提交完成交付记录。

实际ING原件与文字读取：7天原件失效但180天文字仍可读；180天文字失效后显式365天固定原件仍可读，文字重新解析不能恢复；普通帧≤5分钟、关键帧须有限单独许可。真实加密源字节/表示，内容为编写的契约真值，不测ASR/OCR。帧实际文件清理沿用SCR-004证据，本次LIF目录测试不冒充额外实际图像质量测试。

实际MEM/ING仅本次运行：先关闭gate后逐提供方清理、旧写入/读取拒绝，R1正文未进业务SQL。新Boot拒绝全部旧运行，缺失端口保持pending。真实子进程exit(73)后从同一加密技术账本恢复，实际移除父测试目录内公开残留，保留独立输出。该子进程验证恢复协议，不是实际MDL沙箱异常场景。24小时上限用受控时钟验证，未进行24小时自然等待。

180→30天实际预览2个到期记录、1个专属/1个共享来源、派生索引与离线设备/备份pending；未应用无清理、取消/目录变化/第二仓储并发变更拒绝、应用后立即读失效、重建仓储维持新策略。此处仅验证范围与拒读，尚未宣称业务对象物理删除或远端ACK完成。删除协调器补齐已注册额外IDN/RPT等参与者，不再遗漏四个基础模块之外的回执；附显式替身端口契约测试。

性能：实际SQLCipher 10,100条期限元数据（不是10,100份真实工作文档），一万次纯读取与100次并发真实登记；p95 {metrics['read_p95_us']:.3f}µs、最大{metrics['read_max_us']:.3f}µs，初始一万条批量登记{metrics['adoption_10000_ms']:.1f}ms；预览{metrics['preview_ms']:.1f}ms，应用{metrics['apply_ms']:.1f}ms，重建目录{metrics['reopen_ms']:.1f}ms。物理内容读取/全文/向量/模型性能各自另测，不能将此元数据门延迟宣传为完整记忆查询延迟。

LIF/ING/MEM普通回归{passed}项通过，ignored未算运行；Clippy通过。原始日志、首次迁移注册漏ING3失败及修复后数据、源码SHA见[evidence-progress](evidence-progress)。Root还需安装全消费者门、后台一小时清理、业务逐对象清理端口，以及SYN-004远端回执；LIF-005恢复不能复活过期内容仍待验证。
''',encoding='utf8')
print(json.dumps({'LIF-003':'in_progress','actual_encrypted_metadata':metrics['actual_sqlcipher_records'],'actual_child_exit':73,'MVP':'incomplete'}))

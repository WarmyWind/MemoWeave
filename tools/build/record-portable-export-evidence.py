"""Archive transfer probes without any keys, sample bodies or biometric vectors."""
from pathlib import Path
import json,hashlib,re
ROOT=Path(__file__).resolve().parents[2]
def clean(name):return '\n'.join(l for l in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n'
def main():
    names=['lifecycle-portable-final-tests.log','lifecycle-portable-full-tests.log','lifecycle-portable-clippy-final.log','lifecycle-portable-workspace-final-tests.log','lifecycle-portable-check-boundaries.log']
    logs={n:clean(n) for n in names}
    assert '5 passed; 0 failed; 1 ignored' in logs[names[0]] and 'LIF_BACKUP portable_recovery_key=true' in logs[names[0]]
    assert 'Doc-tests memoweave_understanding' in logs[names[3]] and 'Finished' in logs[names[2]]
    assert all('test result: FAILED' not in v and '\nerror:' not in v and 'panicked at' not in v for v in logs.values())
    elapsed=re.search(r'LIF_PORTABLE objects=9 originals=1.*?elapsed_ms=(\d+)',logs[names[0]])[1]
    dest=ROOT/'docs/交付记录/LIF-004';ev=dest/'evidence';ev.mkdir(parents=True,exist_ok=True)
    for name,body in logs.items():(ev/name).write_text(body,encoding='utf8')
    for name in ['lifecycle-export-first-check.log','lifecycle-portable-first-tests.log','lifecycle-portable-clippy.log','lifecycle-portable-workspace-tests.log']:(ev/('failed-'+name)).write_text(clean(name),encoding='utf8')
    paths=[p for p in (ROOT/'crates/lifecycle').rglob('*') if p.is_file()]+[ROOT/p for p in ['crates/core-domain/src/ports.rs','crates/ingestion/src/source_lifecycle.rs','crates/memory/src/lifecycle.rs','specs/lifecycle/export-backup.md','specs/common/portable-object.schema.json']]
    (ev/'source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text(f'''# LIF-004 可迁移导出、加密备份与逐项结果

实施/自审复核：Codex，2026-11-14。Windows11 build26200、Rust1.99.1、SQLCipher4.10、RustCrypto aes-gcm0.10.3。公开契约、迁移2、容量界限和 Root 职责见[实现说明](../../../specs/lifecycle/export-backup.md)；SHA 和实测日志见 evidence。

| 指标 | 实际输入/动作 | 结果与层级 |
| --- | --- | --- |
| V1 | 真实 ING/MEM/SQLCipher 的2来源、人物与事实/术语，加明确编写的公开 Task/Report DTO 引用图；1原件 | 9对象+1原件，导出再事务导入隔离 SQLCipher；ID/修订/关系/时区/JSONL及原件hash逐项一致；重复导入不增行/commit。一次 debug导出及导入 {elapsed}ms，不是180天性能SLA或自然业务提炼验收 |
| V2 | 为一个精确目标文件创建实际目录阻挡，其他文件正常 | 第一次逐项1失败、其余写成且不发布完整manifest；移除测试阻挡后只补写1项，其余回读hash后记VerifiedExisting；具体位置可检查 |
| V3 | 独立随机恢复密钥包封；另一个实际子进程只读独立测试恢复密钥文件和备份 | 子进程9对象认证解密，无原profile/DPAPI；缺钥/错钥/改密文均拒绝。备份文件中无测试key原字节或业务明文；测试密钥文件不在备份目录且随后删除，不进git。未用第二台物理机 |

额外范围/迟到撤权、清单路径穿越、正文损坏测试通过；失败导入0commit；写备份中途撤权清除本次受管理残留且不给成功回执。5项专门测试通过，child-only用例在父测试内实际运行，默认主测试列表明确ignored。ING/MEM/FND/LIF模块完整回归、全工作区all-features、严格Clippy、归属检查通过。第一次 RevisionRef API假设、测试Result别名、无用import及schema重复import编译失败均修复并保留失败日志。

普通导出不序列化配置、凭据、授权或声纹向量；恢复密钥不自动保存/上传，回执 recovery_key_saved=false、production_restore_enabled=false。单项32MiB/总256MiB等限制明示，超限要分批。此次是迁移机制和隔离库对账；TSK/RPT来自编写的业务DTO，完整模块持久快照/Markdown-DOCX导出入口由后续装配接入，未冒充实际任务/报告全链路。只启用已经实现的 ING/MEM export能力；ING重评估、其他参与者完整能力尚待后续卡，不据此打开生产持久类型。

恢复须在LIF-005取得可信当前控制账本并重放删除后才开放；本卡不能自动启用旧内容，也不保证追回独立导出。自审结论：LIF-004本卡三项机制指标通过，可置done；完整MVP尚未完成。
''',encoding='utf8')
    print('LIF-004 archived; 9 objects, 1 original, independent child recovery verified; MVP incomplete')
if __name__=='__main__':main()

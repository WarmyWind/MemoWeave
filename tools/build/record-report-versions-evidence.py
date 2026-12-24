"""Archive actual version/EXE file/ING deletion regressions without user documents."""
from pathlib import Path
import json,hashlib
ROOT=Path(__file__).resolve().parents[2]
def clean(name):return '\n'.join(x for x in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in x and 'linker stdout:' not in x)+'\n'
def main():
    names=['report-versions-final-tests.log','report-versions-clippy-final.log','report-version-consumer-tests.log']
    logs={n:clean(n) for n in names}
    assert '8 passed; 0 failed' in logs[names[0]] and all(marker in logs[names[0]] for marker in ['RPT_EDIT actual_sqlcipher=true','RPT_OUTPUT actual_native_exe=true','RPT_LIFECYCLE actual_ing_sqlcipher=true'])
    assert 'Finished' in logs[names[1]] and 'Doc-tests memoweave_lifecycle' in logs[names[2]] and 'Doc-tests memoweave_reporting' in logs[names[2]]
    assert all('test result: FAILED' not in s and '\nerror:' not in s and 'panicked at' not in s for s in logs.values())
    dest=ROOT/'docs/交付记录/RPT-004';ev=dest/'evidence';ev.mkdir(parents=True,exist_ok=True)
    for name,body in logs.items():(ev/name).write_text(body,encoding='utf8')
    for name in ['report-store-first-check.log','report-edit-state-tests.log','report-lifecycle-first-check.log']:(ev/('failed-'+name)).write_text(clean(name),encoding='utf8')
    paths=[p for p in (ROOT/'crates/reporting').rglob('*') if p.is_file()]+[p for p in (ROOT/'specs/reporting').rglob('*') if p.is_file()]
    (ev/'source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text('''# RPT-004 正文、底稿与磁盘版本

实施/自审复核：Codex，2026-11-14。Windows11 build26200，Rust1.99.1，SQLCipher4.10；RPT确定性渲染器、实际 EXE ArtifactStore/原生文件接口。公开DTO与迁移1/2见[实现说明](../../../specs/reporting/editing-lifecycle.md)，RPT→STO增量见[依赖记录](../../../specs/reporting/editing-dependency-change.md)。代码SHA和日志在evidence。

| 指标 | 输入/实际操作 | 结果 |
| --- | --- | --- |
| V1 | 实际ING/UND/RET底稿，含明确编写的ToolVerified字节核验事实；用户将1200改2400；新事实1500进入新底稿；关闭重开SQLCipher | 正文2标NeedsRecheck，原核验状态不继承；新底稿2不改正文修订/文字；重启保持编辑和有新事实提示，重放不增加正文 |
| V2 | 实际EXE保存并回读DOCX v1；MD因不匹配目录能力被拒；修改正文v2；正确范围显式重试MD v1 | 仅补旧版缺失MD，已有DOCX字节不变，总2文件；两份回执均绑定v1/hash；当前v2两个格式仍标未导出。没有实际发送或覆盖用户原件 |
| V3 | 唯一来源报告与3来源报告，实际RPT/ING删除A，再删B，重复操作10次；另保留明确导出的用户文件 | 唯一结论SourceWithdrawn；受管理正文/底稿旧marker行0；剩余B/C原话重建，再删B仍保留C；均NeedsRecheck，不沿用旧结论或业务徽标。旧版本正文/迟到旧文件回执拒绝；独立文件原字节保留，未宣称追回 |

另验证R1无SQL/commit、结束不复活；候选底稿独有来源失权时整份快照拒读；伪造同修订不同AST的回读数据不获得导出标记；实际RPT portable端口仅输出选择范围内仍获准版本。新5项测试与原3项底稿回归共8项通过，原12文档渲染、3契约回归、RPT/EXE/Root/LIF消费者回归和严格Clippy通过。MD失败是实际目录能力匹配拒绝，不冒称文件系统权限注入；业务事实分类是明确编写的受控真值，不冒充自然工作或实际对外送达。

正文/底稿每类最多256版本、每报告16MiB、全部R1序列化预算64MiB等限制明示；旧来源修订不满足当前门时拒绝快照，Root应显示需重建。SourceWithdrawn的空来源占位不作为无关内容导出。BinaryOnly保留文字，实时回放/图片入口由ING当前可用性决定；历史导出文件不会被静默重写。

本卡完成模块状态/持久化/生命周期和真实文件接线；全局装配、桌面用户操作、在途包/打开页面传播属于后续Root/UI/LIF整体验证，不能仅凭此卡宣布MVP完成。自审结论：本卡V1/V2/V3通过，可置done。
''',encoding='utf8')
    print('RPT-004 archived; five new version/lifecycle tests plus existing regressions passed; MVP incomplete')
if __name__=='__main__':main()

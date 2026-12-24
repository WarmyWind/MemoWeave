"""Archive actual file I/O and independent document readback for EXE-003."""
from pathlib import Path
import hashlib
import json
ROOT=Path(__file__).resolve().parents[2]
def main():
    names=['artifact-native-tests.log','artifact-final-module-tests.log','artifact-fixtures.log','workspace-artifacts-tests.log','artifact-clippy.log']
    logs={name:'\n'.join(line for line in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in line and 'linker stdout:' not in line)+'\n' for name in names}
    for name,body in logs.items():assert 'test result: FAILED' not in body and 'error:' not in body,(name,'failed')
    assert '7 passed; 0 failed' in logs['artifact-native-tests.log']
    assert 'cancellation_does_not_acknowledge_while_a_registered_host_save' in logs['artifact-final-module-tests.log']
    assert 'SAVED_ARTIFACT_FIXTURES calls=280 artifacts=28' in logs['artifact-fixtures.log']
    assert 'Doc-tests memoweave_execution' in logs['workspace-artifacts-tests.log'] and 'Finished' in logs['artifact-clippy.log']
    report=json.loads((ROOT/'artifacts/execution/artifact-readback.json').read_text(encoding='utf8'))
    assert report['artifacts']==28 and len(report['results'])==28 and all(row['passed'] for row in report['results'])
    dest=ROOT/'docs/交付记录/EXE-003';evidence=dest/'evidence';evidence.mkdir(parents=True,exist_ok=True)
    for name,body in logs.items():(evidence/name).write_text(body,encoding='utf8')
    (evidence/'artifact-readback.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    files=list((ROOT/'crates/execution/src').rglob('*.rs'))+list((ROOT/'crates/execution/migrations').glob('*.sql'))+list((ROOT/'crates/execution/tests').rglob('*.rs'))
    (evidence/'source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in files},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text(f'''# EXE-003 新文件保存与独立核验

本卡模块实现、真实文件系统与最小Runtime组合验证完成。实施、自审：Codex；外部独立人工复核未进行。详见[保存契约](../../../specs/execution/artifacts.md)。正式Core/UI目录选择和全系统生命周期仍待后续卡，MVP Goal保持active。

V1：本机Windows11 build26200/NTFS，7项原生测试通过，包含中文emoji、实际Flush/新句柄回读/同一fileID原子更名、禁止覆盖、非法路径/ADS/保留名/UNC/设备、授权目录被替换为普通目录或junction拒绝、写入中根目录不可更名、实际子进程退出74后暂存文件由内核清理。最终采用目录句柄相对子文件操作；CreateFile3防重定向标志实际返回160的探路结果未当通过，未使用该不支持路径。8MiB有界产物只生成新副本。

V2：7个实质账本/宿主案例（另有进程故障helper）通过：伪造成功/损坏DOCX无证明、已存文件被改动或删除不重写、其他上下文包拒绝、16处live切换无可信输出、RunOnly本模块SQL零写入、两格式均核验才Completed、旧产物消失后Partial。宿主保存中取消先见Stopping无ACK，操作退出后Stopped有ACK。进程退出75验证更名前清理及更名后只读恢复，恢复不再次调用Agent。VerifiedArtifact无反序列化构造通道，证明仅覆盖保存/内容一致。

V3：相同run/action/format十次真实保存重投只产生一份产物；明确新动作才新版本。12份报告夹具与2份此前真实Codex输出共14份材料，实际生成28个Markdown/DOCX，280次保存/重读。独立python-docx逐段/列表/表格核对，hashlib核对所有字节hash，zipfile核对6部件/无外链宏，28/28通过。这是记录模型输出的实际文件链路，不冒称又调用了模型。小库debug热缓存混合首写/重读中位{report['latency_ms']['median']:.3f}ms、P95 {report['latency_ms']['p95']:.3f}ms、最大{report['latency_ms']['max']:.3f}ms；不是大库/持续感知/整机性能指标。

工作区all-features、EXE模块最终测试和严格Clippy通过；上游OpenSSL缺PDB的长LNK4099行从归档摘要过滤，完整日志留.local。显式ignored导出测试单独运行，其他真实模型ignored未算通过。所有内容为虚构/公开测试资料，产物与测试库留在ignored artifacts；交付归档无上下文正文、凭据或用户文件。
''',encoding='utf8')
    print(json.dumps({'card':'EXE-003','artifacts':28,'calls':280,'mvp_complete':False}))
if __name__=='__main__':main()

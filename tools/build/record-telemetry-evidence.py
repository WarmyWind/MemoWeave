"""Freeze the ordinary local logging contract without claiming the composition root exists."""
from pathlib import Path
import json,hashlib
ROOT=Path(__file__).resolve().parents[2]
def main():
    schema=(ROOT/'.local/ops-telemetry-schema.log').read_text(encoding='utf8',errors='replace');start=schema.index('{');schema=json.loads(schema[start:]);assert schema['title']=='TechnicalRecord' and schema['additionalProperties'] is False
    (ROOT/'specs/operations/telemetry.schema.json').write_text(json.dumps(schema,indent=2)+'\n',encoding='utf8')
    dest=ROOT/'docs/交付记录/OPS-001';ev=dest/'evidence';ev.mkdir(parents=True,exist_ok=True)
    for name in ['ops-telemetry-tests.log','ops-telemetry-clippy.log']:
        text='\n'.join(l for l in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n'
        assert 'error:' not in text and 'test result: FAILED' not in text
        if name.endswith('tests.log'):assert '3 passed; 0 failed' in text and 'OPS_LOG canary_extra_fields_rejected=16' in text
        else:assert 'Finished' in text
        (ev/name).write_text(text,encoding='utf8')
    paths=list((ROOT/'crates/observability').rglob('*.rs'))+[ROOT/'specs/operations/telemetry.schema.json']
    (ev/'source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(paths)},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text('''# OPS-001 技术日志与本地指标契约

实施、自审：Codex。Windows11/Rust1.99.1，新增OPS拥有的observability crate，仅正常依赖FND；19份拥有者manifest、68条生产边检查通过。冻结[Schema](../../../specs/operations/telemetry.schema.json)及[规范](../../../specs/operations/telemetry.md)。

V1：姓名、转录、token、敏感路径4类canary放入4种任意字段共16次，均在结构化入口拒绝；实际临时目录的日志扫描残留0。DomainError只取封闭错误码，不复制正文message/field。无自由字符串正文/URL/路径字段。默认诊断内容样本为空，未来采样需独立具体授权，不从普通日志开关继承。

V2：同一SourceRef和trace在ING/SPC/MEM三种阶段元数据中关联、parent span连续。这是明确的契约结构测试，未调用这三个业务模块，未声称真实Root trace已接好。returned只代表调用返回，不会生成业务完成字段；OPS-002负责真实链路注入。

V3：Mode::Off实际运行写入流程不创建目录/文件；本模块没有网络客户端、URL/凭据配置、上传端口或用户正文输入。分别定义本地模型、外部Agent、更新、模型下载及LAN路由标签，标签不授予权限。源码/依赖核对支持本模块无网络外发，未运行整机抓包，不把它写成其他模块或Codex没有联网。1024项有界队列在1100次输入后丢技术条目76，业务采集路径不等待磁盘/网络；本地每日1MiB上限和30天旧日志清理，其他用户文件保留。3项有实质负例的测试、严格工作区Clippy通过。

目前仅本机技术记录器及契约完成。没有异常内容自动采集，没有遥测服务器。整机资源采样、真实恢复顺序、原生worker trace与发行网络门禁待OPS-002/003/004。Goal保持active。
''',encoding='utf8')
    out=ROOT/'evals/modules/OPS/telemetry.md';out.parent.mkdir(parents=True,exist_ok=True);out.write_text('# 技术日志验收\n\n运行 `cargo test -p memoweave-observability -- --nocapture`。16项敏感额外字段拒绝、封闭trace关系、关闭模式零文件、队列容量/旧日志清理见[交付记录](../../../docs/交付记录/OPS-001/交付记录.md)。三模块trace是结构契约；真实业务注入与整机网络验证在OPS-002。\n',encoding='utf8')
    print(json.dumps({'card':'OPS-001','tests':3,'extra_field_canaries':16,'root_flow_claim':False}))
if __name__=='__main__':main()

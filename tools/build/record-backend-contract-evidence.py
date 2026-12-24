"""Freeze EXE-001 DTO schema and archive real installed-harness probe metadata."""
import json
from pathlib import Path
import subprocess
import sys
ROOT=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(ROOT/'tools/build'))
from run import environment

def filtered(name):
    return '\n'.join(x for x in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in x and 'linker stdout:' not in x)+'\n'

def main():
    probe=json.loads((ROOT/'artifacts/execution/backend-probe.json').read_text(encoding='utf8'));assert probe['passed']
    actual=filtered('execution-real-probe-contract.log');workspace=filtered('workspace-execution-contract-tests.log');lint=filtered('execution-contract-clippy.log')
    assert 'test result: ok. 1 passed;' in actual
    for body in (workspace,lint):assert 'error:' not in body and 'test result: FAILED' not in body
    assert 'Doc-tests memoweave_execution' in workspace and 'Finished' in lint
    result=subprocess.run(['cargo','run','-q','-p','memoweave-execution','--bin','execution-schema'],cwd=ROOT,env=environment(),stdout=subprocess.PIPE,stderr=subprocess.PIPE)
    (ROOT/'.local/execution-schema-stderr.log').write_bytes(result.stderr)
    if result.returncode:raise SystemExit(result.returncode)
    schema=json.loads(result.stdout);(ROOT/'specs/execution/backend.schema.json').write_text(json.dumps(schema,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    dest=ROOT/'docs/交付记录/EXE-001';evidence=dest/'evidence';evidence.mkdir(parents=True,exist_ok=True)
    for name,body in [('actual-probe-contract.log',actual),('workspace-tests.log',workspace),('workspace-clippy.log',lint)]:
        (evidence/name).write_text(body,encoding='utf8')
    (evidence/'backend-probe.json').write_text(json.dumps(probe,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text('''# EXE-001 正式Codex协议与后端契约

本卡协议探针/契约实现与验证完成，不是正式生产执行/隔离/文件写入链路已经完成。实施与自审为Codex；本轮使用OpenAI Docs技能，核对本机导出Schema与[官方App Server说明](https://learn.chatgpt.com/docs/app-server)。规范：[C-EXE-v1](../../../specs/execution/backend.md)。

V1：实际安装codex-cli 0.167.0、官方本机--experimental Schema SHA b1e5d17224b9d9732b5976012438ba78e2cf7e418b67f8f8a5f5cffe301b875d。initialize/initialized、account/read、临时只读thread/start、MCP状态、turn/start和真实终态/agentMessage回读执行成功。公开虚构交办生成中文JSON草稿，织记以排他新建临时Markdown写入并回读SHA；0个native工具item。输入3679/output51 tokens，探针总约28.17秒，包含启动/Schema导出/认证/推理/清理，不能当纯模型延迟。

同一实际binary以子进程内存认证存储且移除继承API-key变量运行，准确返回MissingAuthentication，未改现有profile；错误兼容版本pin准确返回IncompatibleProtocol，缺程序路径返回MissingExecutable。错误pin是实际binary对不兼容适配器期望的测试，没有安装历史旧版来冒称多版本兼容。探针不读取或输出认证文件、账号email/工作区名；仅保留方法名、token计数、版本、路线、hash和状态。

V2：实际provider openai/model gpt-6.1-sol，明确External；结构验证对local_only请求与伪装离线路线均拒绝。不把本机harness当离线模型。ContextPackage/ExecutionScope的时间、epochs、用途、run、输出根类型、预算和文件名结构边界均有默认回归；Core实际POL/来源/输出许可仍须装配。

V3：只登记installed-codex-app-server-v1；DSH/Pie/Claude Code/OpenCode均保留未适配，不猜测能力。本卡冻结probe/prepare/start/respond/cancel/inspect/collect、运行事件、决策版本绑定和结构化草稿端口。禁止模型自授native能力或原件/发送权限，未知授权字段拒绝；后端草稿与真实核验成果分开。

3项默认契约回归、4种真实探针状态的显式Rust契约反序列化测试、工作区all-features与严格Clippy通过。正式传输的唯一EgressGateway/预算、进程树隔离与取消、产物原子保存/独立核验分别由EXE-002/003继续实现。Codex当前采用协议未提供已验证供应商硬输出token上限，能力标志为false，不能把准入估算写成消费硬保证。MVP Goal保持active。
''',encoding='utf8')
    print(json.dumps({'card':'EXE-001','actual_probe_modes':4,'schema_exported':True,'mvp_complete':False}))

if __name__=='__main__':main()

"""Record MDL-003 evidence; never substitute a mock for the real EXE harness gate."""
import json
from pathlib import Path
import re
ROOT=Path(__file__).resolve().parents[2]
DEST=ROOT/'docs/交付记录/MDL-003'
def filtered(name):return '\n'.join(s for s in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in s and 'linker stdout:' not in s)+'\n'
def main():
 evidence=DEST/'evidence';evidence.mkdir(parents=True,exist_ok=True)
 tests=filtered('mdl-budget-tests.log');assert '7 passed; 0 failed' in tests
 lint=filtered('screen-mdl-clippy.log');assert 'Finished' in lint and 'error:' not in lint
 (evidence/'budget-egress-tests.log').write_text(tests,encoding='utf8');(evidence/'clippy.log').write_text(lint,encoding='utf8')
 passed=re.findall(r'^test (\w+) \.\.\. ok$',tests,re.MULTILINE)
 (evidence/'coverage.json').write_text(json.dumps({'schema_version':1,'passed_tests':passed,'transport_test':'Independent loopback TCP listener; denied cases establish zero connections, authorized cases receive exactly one verified public test excerpt. Known and unknown usage recorded separately.','storage':'Actual SQLCipher and durable POL intent ledger, concurrency and close/reopen tests.','local_inference_isolation':'Reuses actual AppContainer network/loopback/file/process isolation evidence from MDL-002; no external-provider fallback exists in LocalProvider.','limit':'No actual Codex production adapter or provider invoice verified here; EXE still pending.'},ensure_ascii=False,indent=2)+'\n',encoding='utf8')
 (DEST/'交付记录.md').write_text('''# MDL-003交付记录

状态：模块级实现与验收完成。实际Codex生产调用及其配置/工具禁用/输出安全仍由EXE验证，未宣称MVP已完成。

## 验证

V1：LocalProvider保持MDL-002已经实测的无网络AppContainer路径，无云回退引用；新增EgressGateway只接受组合根固定的provider、Agent资源及用途指令模板。实际127.0.0.1独立假端点确认：disabled或无授权时0个连接；合法请求只收到精确的1份公开测试摘录。不是用全局联网状态推断业务请求，也未给任何真实外部供应商发测试资料。

V2：实际SQLCipher单写预算账本。10线程争抢100 tokens，每份预留30，只3份成功；重复10次同operation不增加预留。关闭重开后sent仍不能重发。实际用量23 tokens与未知用量估算分别记录，未知结果按预留扣减；另覆盖实际使用高于估计如实记账并阻断后续请求、货币微单位向上取整、缺价格及溢出。货币单价均明确虚构，仅验证算法，不是Codex真实报价。Codex订阅用量/价格未知时不能显示已核实费用，配置可用token额度并显示估算。

V3：排队撤权后重授权、错误run、未核实摘录、未追踪正文冒充指令、传输真正建连前撤权与取消全部拒绝。boot/generation/epochs不在旧作业上刷新。预算预留、唯一发送权和固定transport的live检查分别覆盖边界；未知超时不自动重发。审计JSON和STO回执不包含测试摘录或指令正文，只保留ID/hash/数量。当前来源生命周期核对由必需的Core EgressVerifier装配，不能留为生产true桩。

## 交付与限制

7个模块级测试通过，Clippy -D warnings通过，见[evidence](evidence)。实现为crates/model-gateway/src/egress.rs及budget.rs，详细行为见[出口规格](../../../specs/models/egress.md)。输入token是UTF-8字节加协议余量的保守准入估计，不是对未知harness附加开销或供应商账单的硬保证。EXE仍需验证实际Codex usage、输出上限、取消、零原生工具及正式文档生成。没有自动调高预算、替换服务商或把OCR/摘要当非敏感资料。
''',encoding='utf8')
 print(json.dumps({'card':'MDL-003','tests':len(passed),'independent_loopback_endpoint':True}))
if __name__=='__main__':main()

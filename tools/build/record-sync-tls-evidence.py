"""Archive the real Rust/Rust and Rust/Kotlin TLS pairing checks."""
import hashlib
import json
from pathlib import Path

ROOT=Path(__file__).resolve().parents[2]
def main():
    names=['sync-tls-tests.log','sync-tls-clippy.log','sync-rust-kotlin-tls-server.log','sync-rust-kotlin-tls-client.log','sync-kotlin-tls-build.log']
    logs={name:'\n'.join(l for l in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n' for name in names}
    for name,value in logs.items():assert 'test result: FAILED' not in value and 'error:' not in value,name
    assert '5 passed; 0 failed' in logs[names[0]] and '1 passed; 0 failed' in logs[names[0]]
    assert 'SYN_TLS actual_tls13=true' in logs[names[0]] and 'SYN_REVOKE existing_upload_denied=true' in logs[names[0]]
    assert 'SYN_DISABLED no_listener_when_disabled=true' in logs[names[0]]
    assert 'Finished' in logs[names[1]] and 'BUILD SUCCESSFUL' in logs[names[4]]
    assert 'SYN_KOTLIN_TLS actual_tls13=true' in logs[names[2]] and '"revoked_reconnect_denied":true' in logs[names[3]]
    dest=ROOT/'docs/交付记录/SYN-002';ev=dest/'evidence';ev.mkdir(parents=True,exist_ok=True)
    for name,value in logs.items():(ev/name).write_text(value,encoding='utf8')
    paths=list((ROOT/'crates/sync').rglob('*.rs'))+list((ROOT/'specs/sync/kotlin').glob('*.kt'))
    (ev/'source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(paths)},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text('''# SYN-002 真实TLS配对和设备撤销

实施、自审：Codex。Windows11/NTFS，Rust1.99.1、SQLCipher4.10，JDK17/Kotlin2.1.0。协议及固定版本见[配对规范](../../../specs/sync/pairing.md)。SYN新增STO依赖，归属/无环检查67条生产边通过。

V1：5项真实TCP/TLS集成测试与1项单调时钟令牌测试通过。合法二维码配对/持久重连通过，错误固定指纹、实际不同服务器证书、同UUID错误私钥、公钥替换、旧二维码重放、未确认主机均拒绝。到300秒精确边界失效与8次失败用可控单调时钟单元测试，不虚称等待了五分钟真实墙钟。主机拒绝后信任表0行。TLS仅1.3且禁早数据/会话票据，固定HTTPS CONNECT路由无任意转发。正确身份和信任记录从真实SQLCipher重新读取一致。

V2：A设备活动连接的后续上传/下载在撤销后拒绝，重连拒绝，B保持工作；重配必须新二维码和确认，旧generation不会复活。撤销先拒绝再持久，持久失败不报成功。业务最终提交检查由SYN-003继续接入，TLS ACK不是主机存储/整理回执。

V3：禁用时bind拒绝且实际TCP连接失败；发现设备不写信任表；关闭后监听端口不可连，已有通道不可读写。修复Windows非阻塞监听socket接受出的连接继承非阻塞模式的问题，接受后明确设阻塞及5秒IO超时。

另运行实际Rust服务端与Kotlin/JVM JSSE客户端：TLS1.3证书/名称/DER固定核对、Ed25519挑战签名、配对、重放拒绝、重连、撤销后重连拒绝全通过。二维码用ignored临时目录传递，不写日志，退出清理。JVM双端不计Android模拟器成绩；Android Keystore/扫码/主机确认UI/后台限流由AND/UIW/OPS接线。必须提供Root确认回调；本卡测试用明确批准/拒绝的控制回调，不冒充实际人机确认体验。严格全工作区all-target/all-features Clippy通过。Goal保持active。
''',encoding='utf8')
    (ROOT/'evals/modules/SYN/pairing.md').write_text('# 安全配对验收\n\n运行 `cargo test -p memoweave-sync -- --nocapture`。跨语言实际TLS运行：先构建 `cargo build -p memoweave-sync --example pairing-probe` 与SYN Kotlin `installDist`，再运行 `tools/build/verify-sync-tls.py`。真实网络与令牌时间边界层级见[交付记录](../../../docs/交付记录/SYN-002/交付记录.md)。Android设备端另行验收。\n',encoding='utf8')
    print(json.dumps({'card':'SYN-002','actual_tls_tests':5,'monotonic_token_tests':1,'rust_kotlin_tls':True}))
if __name__=='__main__':main()

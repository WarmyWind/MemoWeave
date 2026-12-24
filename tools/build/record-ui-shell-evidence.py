"""Archive native WebView2 IPC checks separately from the explicit browser demo."""
from pathlib import Path
import hashlib,json,subprocess
ROOT=Path(__file__).resolve().parents[2]
def filtered(name):return '\n'.join(l for l in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n'
def main():
    build=subprocess.run(['npm.cmd','run','build'],cwd=ROOT/'apps/windows',capture_output=True,text=True,encoding='utf8',errors='replace')
    (ROOT/'.local/ui-shell-web-build.log').write_text(build.stdout+build.stderr,encoding='utf8');assert build.returncode==0
    names=['ui-shell-tests.log','ui-shell-workspace.log','ui-shell-clippy.log','ui-shell-web-build.log'];logs={n:filtered(n) for n in names}
    for n,s in logs.items():assert 'error:' not in s and 'test result: FAILED' not in s,n
    assert '3 passed; 0 failed' in logs[names[0]] and 'Doc-tests memoweave_understanding' in logs[names[1]] and 'Finished' in logs[names[2]]
    native=json.loads((ROOT/'artifacts/desktop/shell-native.json').read_text(encoding='utf8'));browser=json.loads((ROOT/'artifacts/desktop/shell-browser.json').read_text(encoding='utf8'))
    assert len(native['checks'])==6 and len(browser['checks'])==7 and all(x['passed'] for x in native['checks']+browser['checks'])
    assert native['url']=='http://tauri.localhost/' and native['core_adapter']=='disconnected-not-MVP'
    dest=ROOT/'docs/交付记录/UIW-001';ev=dest/'evidence';ev.mkdir(parents=True,exist_ok=True)
    for n,s in logs.items():(ev/n).write_text(s,encoding='utf8')
    for name in ['shell-native.json','shell-browser.json','shell-native-chat.png','shell-native-timeline.png','shell-demo.png']:(ev/name).write_bytes((ROOT/'artifacts/desktop'/name).read_bytes())
    paths=['apps/windows/src-tauri/src/lib.rs','apps/windows/src-tauri/tests/bridge.rs','apps/windows/src-tauri/Cargo.toml','apps/windows/src-tauri/tauri.conf.json','apps/windows/src-tauri/capabilities/main.json','apps/windows/src/main.tsx','apps/windows/src/bridge.ts','apps/windows/src/style.css','apps/windows/package-lock.json','evals/modules/UIW/shell-native.cjs','evals/modules/UIW/shell-browser.cjs']
    (ev/'source-sha256.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text('''# UIW-001 两入口桌面壳与封闭IPC

实施、自审：Codex。交付正式Tauri 2.12.5/React 19.3.1壳与版本化DesktopCore端口，复用V5墨蓝和两入口结构。构建和浏览器/实际原生WebView2分别验证。当前默认工作服务明确未就绪，未接真实Core、采集或Agent，不能把本卡完成称为可用MVP。

V1：浏览器显式演示端口验证默认当日、通知目标经定位端口到指定示例记录、导航仅时间线/对话。实际原生exe加载内嵌http://tauri.localhost资源，启动参数的严格事件深链保留准确ID并调用定位；当前Core不可读时显示目标待读取，不虚构事件。真实业务记录定位在OPS装配后由系统用例再次验证；安装器URL注册/运行中实例转交由OPS发行接线。

V2：3项Rust边界集成、6项真实原生IPC检查通过。实际调用未声明shell/fs命令拒绝，封闭枚举拒绝未知动作/额外路径字段；版本/大小限制生效。主窗口和固定本地原点门、Tauri自定义命令ACL、无远程capability、CSP及无shell/fs/SQL插件。测试发现Serde unit变体会忽略额外字段，已改空结构变体并在真实IPC重测拒绝。远程原点与非法日期/深链由Rust负例覆盖，没有将浏览器demo模拟成原生权限验证。

V3：原生真实桥返回Disconnected模式，三来源均NotReady且采集/Agent均未就绪；浏览器仅?demo=1进入有顶部标识的演示。普通浏览器入口明确未连接本机服务。浏览器7项与原生6项检查分文件归档。实际WebView2版本157.0.4341.46；调试CDP只作用于测试子进程的loopback环境，清理子树，无全局调试注册表修改。

V4：逐项交接见[V5交接矩阵](../../../evals/modules/UIW/v5-handoff.md)，P01–P14与后续卡责任明确。页面图册/样机77项和92状态不计正式功能通过。当前真实壳截图见evidence，后续日历、控制、对话、证据、汇报、导入与首次使用仍待对应卡接线。

TypeScript类型检查/Vite生产构建、工作区all-features测试、严格Clippy、模块边界和计划校验通过。UI不持主库密钥/SQL/任意shell能力。浏览器演示、契约端口和实际原生壳均不等于整机门禁完成。完整构建日志在.local，上游OpenSSL PDB长警告仅从归档摘要过滤。
''',encoding='utf8')
    print(json.dumps({'card':'UIW-001','native_checks':6,'browser_demo_checks':7,'rust_integration_tests':3,'mvp_complete':False}))
if __name__=='__main__':main()

"""Freeze the default binary's real-profile/native checks, never full readiness."""
from pathlib import Path
import hashlib,json,re,shutil,subprocess
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/OPS/evidence-progress/default-desktop'
def clean(name):
    return '\n'.join(s for s in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in s and 'linker stdout:' not in s)+'\n'
tests=clean('desktop-root-final-tests.log');catalog=clean('desktop-root-catalog-tests.log');lint=clean('desktop-root-final-clippy.log');native_log=clean('desktop-root-native-final-tests.log');build=clean('desktop-root-native-final-build.log');browser_log=clean('desktop-root-browser-tests.log')
for log in [tests,catalog,lint,native_log,build,browser_log]:assert 'test result: FAILED' not in log and '\nerror:' not in log and 'error[' not in log
assert 'Finished' in lint and 'DESKTOP_ROOT actual_dpapi=true actual_sqlcipher=true' in catalog
native=json.loads((ROOT/'artifacts/desktop/desktop-root-native.json').read_text(encoding='utf8'))
assert len(native['checks'])==7 and all(c['passed'] for c in native['checks'])
sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
assert sha(ROOT/native['binary_file'])==native['binary_sha256']==sha(ROOT/'target/debug/memoweave-desktop.exe')
browser=json.loads((ROOT/'artifacts/desktop/shell-browser.json').read_text(encoding='utf8'))
assert all(c['passed'] for c in browser['checks']) and not browser['page_errors']
boundary=subprocess.run([str(ROOT/'.venv/Scripts/python.exe'),str(ROOT/'tools/contracts/check_boundaries.py')],capture_output=True,encoding='utf8',check=True).stdout
assert not json.loads(boundary)['errors']
OUT.mkdir(parents=True,exist_ok=True)
for name,log in [('tests.log',tests),('catalog-tests.log',catalog),('clippy.log',lint),('native.log',native_log),('native-build.log',build),('browser.log',browser_log),('boundaries.json',boundary),('initial-webview-options-failure.log',clean('desktop-root-native-tests-first.log')),('initial-readview-api-check.log',clean('desktop-root-first-check.log'))]: (OUT/name).write_text(log,encoding='utf8')
for name,value in [('native.json',native),('browser.json',browser)]: (OUT/name).write_text(json.dumps(value,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
for name in ['desktop-root-native-timeline.png','desktop-root-native-settings.png','desktop-root-native-recovery.png']:shutil.copyfile(ROOT/'artifacts/desktop'/name,OUT/name)
paths=['Cargo.toml','Cargo.lock','crates/desktop-api/Cargo.toml','crates/desktop-api/src/lib.rs','crates/app-runtime/Cargo.toml','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_adapter.rs','crates/app-runtime/tests/desktop_bootstrap.rs','apps/windows/src-tauri/Cargo.toml','apps/windows/src-tauri/src/lib.rs','apps/windows/src-tauri/src/main.rs','apps/windows/src/main.tsx','apps/windows/src/bridge.ts','evals/modules/UIW/desktop-root-native.cjs','specs/common/module-registry.json','specs/operations/default-desktop.md']
(OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in paths},indent=2)+'\n',encoding='utf8')
passed=sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',tests)))+sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',catalog)))
(OUT.parent.parent/'default-desktop-progress.md').write_text(f'''# 默认桌面接入真实本地资料

2026-11-14，Codex 实施与自审。[启动与模块边界](../../../specs/operations/default-desktop.md)。默认二进制现使用实际 Root/DPAPI/SQLCipher 资料，非演示或断开适配器；缺少记忆授权时界面明确显示未授权，采集/手机/Agent 保持未配置。没有补入示例工作记录或默认授权。

实际 Windows 数据库用例覆盖同一身份冷重开、文件锁、认证损坏不覆盖、真实已存在目录的授权读取/撤回，以及撤权后拒绝旧时间线快照。普通检查共 {passed} 次执行，含 example 重复和子进程守卫；ignored 不算通过。严格 Clippy 及前端构建通过。23 个 Cargo 清单、95 条生产依赖、22 个模块的边界检查无误；UIW 负责前端/IPC，OPS 负责原生宿主/Root，任务卡路径源与生成文档同步。

原生默认程序/WebView2 的 7 项检查通过，另有 {len(browser['checks'])} 项浏览器演示回归。原生验证使用一次性真实资料目录，未使用用户默认目录：检查默认未授权、IPC 拒绝、真实设置状态、SQLCipher/DPAPI 文件与空来源目录、重复启动锁、重开身份不变、认证失败保留字节。已核对正常未授权及恢复提示截图。最新 debug 样本首次原生启动 {native['first_native_startup_ms']} ms；空资料、无模型，不是启动 SLA 或长期性能验收。

首轮并行原生窗口因相同 WebView 数据目录与不同调试参数返回 ERROR_INVALID_STATE；按 Microsoft 文档只在测试子进程设置独立 WEBVIEW2_USER_DATA_FOLDER 后重跑通过。原失败保留，未通过关闭权限或改系统注册表处理。二进制 SHA、源码 SHA、日志及截图见 [evidence-progress/default-desktop](evidence-progress/default-desktop)。

当前只组合读取与启动，仍缺首次设置、可用采集、Agent、手机结果链路、其他原生事实/纠正读取、全模块生命周期和非空业务恢复验证。没有因空资料启动通过而完成 OPS-002 或 MVP，Goal 保持 active。
''',encoding='utf8')
print(json.dumps({'ordinary_test_executions':passed,'native_checks':7,'browser_checks':len(browser['checks']),'native_startup_sample_ms':native['first_native_startup_ms'],'all_runtime_capabilities_ready':False,'MVP_complete':False}))

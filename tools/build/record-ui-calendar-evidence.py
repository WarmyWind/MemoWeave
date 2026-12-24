"""Archive UIW-002 browser fixtures separately from actual native Root checks."""
from pathlib import Path
import hashlib,json

ROOT=Path(__file__).resolve().parents[2]

def main():
    browser=json.loads((ROOT/'artifacts/desktop/calendar-browser.json').read_text(encoding='utf8'))
    native=json.loads((ROOT/'artifacts/desktop/calendar-native.json').read_text(encoding='utf8'))
    assert len(browser['checks'])==8 and len(native['checks'])==6
    assert all(x['passed'] for x in browser['checks']+native['checks'])
    assert native['binary_sha256']==hashlib.sha256((ROOT/native['binary_file']).read_bytes()).hexdigest()
    names=['uiw-calendar-web-final.log','uiw-calendar-root-tests.log','uiw-calendar-bridge-tests.log','uiw-calendar-workspace-tests.log','uiw-calendar-clippy.log','uiw-calendar-browser-final.log','uiw-calendar-native-final.log','uiw-calendar-shell-browser.log']
    logs={name:'\n'.join(line for line in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in line and 'linker stdout:' not in line)+'\n' for name in names}
    for name,log in logs.items():
        assert 'error:' not in log and 'test result: FAILED' not in log,name
    assert '5 passed; 0 failed; 1 ignored' in logs['uiw-calendar-root-tests.log']
    assert 'ROOT_CALENDAR input_observations=5' in logs['uiw-calendar-root-tests.log']
    assert 'Doc-tests memoweave_understanding' in logs['uiw-calendar-workspace-tests.log']
    assert 'Finished' in logs['uiw-calendar-clippy.log']
    dest=ROOT/'docs/交付记录/UIW-002';ev=dest/'evidence';ev.mkdir(parents=True,exist_ok=True)
    for name,log in logs.items():(ev/name).write_text(log,encoding='utf8')
    for name in ['calendar-browser.json','calendar-native.json','calendar-native-reader.png','calendar-native.png','calendar-reader-contract.png']:(ev/name).write_bytes((ROOT/'artifacts/desktop'/name).read_bytes())
    # Failed real probes are retained; they never count toward passed checks.
    for name in ['uiw-calendar-native-diagnostic.log','uiw-calendar-native-manifest.log','uiw-calendar-browser-fixed.log']:
        path=ROOT/'.local'/name
        if path.exists():(ev/('failed-'+name)).write_bytes(path.read_bytes())
    paths=['apps/windows/src/main.tsx','apps/windows/src/bridge.ts','apps/windows/src-tauri/src/lib.rs','crates/app-runtime/src/timeline.rs','crates/app-runtime/src/desktop_adapter.rs','crates/app-runtime/build.rs','crates/app-runtime/examples/timeline-desktop.rs','crates/app-runtime/tests/artifact_handoff.rs','evals/modules/UIW/calendar-browser.cjs','evals/modules/UIW/calendar-native.cjs','specs/desktop-ui/calendar-timeline.md']
    paths += [p.relative_to(ROOT).as_posix() for p in (ROOT/'apps/windows/src/features').rglob('*') if p.is_file()]
    (ev/'source-sha256.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in sorted(paths)},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text('''# UIW-002 日历、逻辑事件热度与稳定分页

负责人/自审复核：Codex，2026-11-14。Windows11 build26200、Ryzen5600X/32GB、Rust1.99.1、React19.3.1、Vite6.4.6、Tauri2.12.5、实际WebView2 157.0.4341.46。源版本见evidence/source-sha256.json，实际测试二进制SHA见calendar-native.json。沿用最新产品/技术方案与C-UIW-v1；白名单端口增量见[接口说明](../../../specs/desktop-ui/calendar-timeline.md)。

交付UIW的年月日选择器、稳定追加分页、迟到新增提示、阅读位置/焦点处理；Root新增TimelineService与DesktopCore适配器，仅读UND公开接口，按当前范围/epochs/来源可读性返回逻辑事件。没有跨模块私有表读写。Root owns配置与权限端口，日历不授予许可，不触发采集。Root宿主清单修复属于OPS提供方装配增量；独立测试example明确演示且不会进入生产启动器。

| 指标 | 实际输入/操作 | 结果与层级 |
| --- | --- | --- |
| V1 | 浏览器实际渲染及原生WebView2；2024二月、2026十一月、31日月份；鼠标/键盘选日 | 11月周一起始六行、闰日29、31日月份正确；年月预选不发选日查询，具体日才提交；未来禁用，服务端另拒绝未来日/年和13月；Escape回焦、方向键跨月通过 |
| V2 | 真实SQLCipher/ING/UND：3条窗口、2条语音表示和1个已采纳工作事件；日/月/年查询 | 三种视图均计1事件，历史零日可选且覆盖未知。媒体表示与同一工作真值明确编写，不代表真实OCR/ASR或自动语义归并质量。原生另以EXE真实生成/回读/注册的2份文件验证日历计2 |
| V3 | 真实Root：先35事件，冻结30+5分页后追加1条；浏览器阅读昨天、迟到提示/显式刷新/对话返回/范围复核失败 | 旧分页35条无重复、不混入新增，刷新前提示1条，当前日历36。浏览器刷新不改选日/正文，滚动锚偏移小于2px；对话返回保留选中项和滚动；复核失败清空正文及缓存行。真实原生深链定位返回不透明游标，日期/未知快照拒绝 |

8项浏览器契约交互、6项真实原生IPC/业务端口检查、3项IPC边界回归、5项Root业务集成及工作区all-features测试通过，严格Clippy通过。Root中另1项实际Codex测试本次默认跳过，不计本卡模型质量；此前真实执行见EXE-004进展证据。浏览器fixture不当作原生权限验证，原生编写的时钟/许可/草稿不当作生产启动或自然资料采集。边界检查22模块/84生产依赖边，无循环/越权。

开始实际原生测试时先因缺Common Controls v6依赖以0xc0000139退出；加入宿主清单后暴露测试目录的verbatim路径不被输出根接纳，改用明确工作区下独立普通绝对路径后通过。浏览器曾发现刷新按钮导致位置偏移、返回对话后位置丢失及重复快照ID导致复核被忽略，均已修复并以新增用例重测。失败日志保留，未改为成功成绩。OpenSSL缺PDB长警告仅从归档摘要过滤，完整日志留.local。

新增快照缓存仅RAM：10分钟TTL、64快照/20万ID/4096游标上限，每页30条，范围/epoch失效后不可继续；无持久业务迁移。媒体生命周期不属于此缓存。当前尚无实际采集覆盖账本，始终返回覆盖未知；全产品即时撤权推送由UIW-007/OPS继续接线，此卡10秒复核失败会清空缓存，不宣称瞬时推送或大规模查询性能。默认生产壳仍Disconnected，完整Root、采集、Agent、移动端和其他P0尚未完成。

复核结论：满足UIW-002的模块/真实消费者验证层级，可置done。MVP Goal与系统门禁保持未完成。
''',encoding='utf8')
    print(json.dumps({'card':'UIW-002','browser_checks':8,'native_checks':6,'root_tests':5,'mvp_complete':False}))

if __name__=='__main__':main()

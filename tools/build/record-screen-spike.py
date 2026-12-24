"""Record actual window/identity/hidden-content evidence without claiming UIA support."""
import json
from pathlib import Path
import shutil
import subprocess
ROOT=Path(__file__).resolve().parents[2]
DEST=ROOT/'docs/交付记录/SCR-001';EVIDENCE=DEST/'evidence'
def read(path):return json.loads((ROOT/path).read_text(encoding='utf8'))
def filtered(path):return '\n'.join(line for line in (ROOT/path).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in line and 'linker stdout:' not in line)+'\n'
def main():
    EVIDENCE.mkdir(parents=True,exist_ok=True)
    for folder,label in [('screen','default'),('screen-zoomed','zoomed')]:
        matrix=read(f'artifacts/{folder}/desktop-matrix.json');assert len(matrix['results'])==8
        for row in matrix['results']:
            if row['state']=='foreground':assert row['capture']['exit_code']==0
            else:assert row['capture']['exit_code']!=0 and row['capture']['result'] is None
        ocr=read(f'artifacts/{folder}/ocr-captures.json')
        assert all(x['visible_marker_recognized'] and not x['forbidden_marker_recognized'] for x in ocr['results'])
        # Avoid copying complete publisher work-document OCR into tracked evidence.
        compact={**ocr,'results':[{k:v for k,v in x.items() if k!='lines'} for x in ocr['results']]}
        (EVIDENCE/(label+'-matrix.json')).write_text(json.dumps(matrix,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
        (EVIDENCE/(label+'-ocr.json')).write_text(json.dumps(compact,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
        shutil.copyfile(ROOT/f'artifacts/{folder}/fixture-provenance.json',EVIDENCE/(label+'-provenance.json'))
        for app in ('vscode','writer'):shutil.copyfile(ROOT/f'artifacts/{folder}/{app}-foreground.png',EVIDENCE/(label+'-'+app+'.png'))
    controls=read('artifacts/screen/native-controls.json');assert controls['forbidden_markers_absent']
    (EVIDENCE/'native-controls.json').write_text(json.dumps(controls,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    shutil.copyfile(ROOT/'artifacts/screen/native-controls.png',EVIDENCE/'native-controls.png')
    for label,path in [('contracts','.local/screen-contracts.log'),('identity','.local/screen-identity.log'),('clippy','.local/screen-clippy-identity.log')]:
        text=filtered(path)
        assert 'test result: FAILED' not in text and 'error:' not in text
        (EVIDENCE/(label+'.log')).write_text(text,encoding='utf8')
    schema=subprocess.run([str(ROOT/'target/debug/screen-schema.exe')],cwd=ROOT,check=True,capture_output=True).stdout
    assert json.loads(schema)['title']=='ScreenObservation'
    path=ROOT/'specs/screen/observation.schema.json';path.parent.mkdir(parents=True,exist_ok=True);path.write_bytes(schema.replace(b'\r\n',b'\n'))
    body='''# SCR-001交付记录

状态：两类应用技术探路完成；生产采集/停止装配、变化合并、OCR表示及联合性能仍由SCR-002/003/004与OPS验收。实施与自审为Codex，实测为本机Windows11，非桌面替身。

## 验证结果

V1：实际Writer26.8.3标准DOCX与VS Code Markdown，分别在默认缩放、放大视图验证前台/遮挡/最小化/后台，共16状态。仅前台且可确认完整可见的获准窗口输出PNG，其他12次均明确拒绝，无图像返回。放大时VS Code window.zoomLevel=1，Writer从DOCX设置读入125%，截图状态栏实见125%。不是用resize冒充文档缩放。测试窗口用独立配置与明确生成的公开资料，暂时置顶排除桌面自动化覆盖；未更改用户编辑器配置或采集全桌面。

V2：实际Win32内核属性绑定session_id、HWND、PID、进程创建FILETIME。FILETIME以十进制字符串传输。真实同HWND重新绑定后旧会话拒绝，旧对象析构不移除新授权；真实DestroyWindow后旧会话不可用。新窗口用旧nonce验证也拒绝。OS未自然复用相同数字HWND，已记录naturally_reused_numeric_hwnd=false；最坏复用验证把旧身份的handle指向实际新窗口，其余PID/创建时间/nonce保持旧值，从实际内核属性核对拒绝，不宣称已强迫OS复用。

V3：UIA路径只调用GetVisibleRanges，在读取每个字符前检查offscreen/password/hidden及字符物理边框；不调用DocumentRange、ValuePattern或Name全文兜底。1个正例与6类空间/隐藏负例通过纯契约筛选。真实可滚动、隐藏及密码EDIT控件未返回禁止标记；本机两工作应用及控件探针的UIA未形成可用正向文字，明确记录gap/预算超限，**不宣称UIA已可用**。实际截图经本地PP-OCRv4处理：默认3张、放大2张，共5/5识别可见标记，0/5返回屏幕外/隐藏/密码标记。系统当前依赖OCR满足可见文字路径；这是探路支持矩阵，不能以空UIA结果冒充文字质量通过。

## 性能与支持限制

默认视图单次WGC取帧约1.03秒（VS Code）、0.98秒（Writer），包含启动临时GPU捕获会话。UIA约3.01秒/0.48秒并有gap，800ms逻辑预算不是COM单次调用的硬上限，父进程watchdog另行限制。当前默认截图OCR约6.72秒/1.88秒，控件截图约0.94秒；这暴露了密集代码视图的性能瓶颈。未把这组结果写成连续采集达标，SCR-002/004必须继续验证变化合并、只保留最新工作和模型预算。

WGC即使可以获取遮挡内容，本模块也只确认前台可见范围；任何相交上层窗口均保守拒绝。只支持完整落在单个显示器内的视口，跨屏/部分屏外/受保护/未知状态留下缺口。鼠标不进入图像，保留系统默认捕获边框。父进程必须在取消/超时时终止一次性helper，Core装配尚未完成。当前screen-probe是显式PID受限的测试入口，不是生产授权接口。

实际内容来自固定版本Microsoft PowerToys工作文档，前面有明确标注的虚构测试句，末尾/隐藏格式有独立标记；DOCX是测试转换，未冒称发布方原始DOCX。原始链接/SHA/许可及转换说明见evidence/*-provenance.json。Word未安装，未测Word界面；产品P0的标准DOCX格式另有RPT独立回读。没有默认录制真实麦克风或其他私有桌面。

## 交付

代码在crates/capture-screen-windows，Schema为specs/screen/observation.schema.json。实际图片、矩阵、控件、内核身份和Clippy证据见[evidence](evidence)。构建完整日志在.local，摘要过滤上游OpenSSL缺失PDB的LNK4099长行。源代码和测试可检查；本卡不代表MVP或完整持续感知完成。
'''
    (DEST/'交付记录.md').write_text(body,encoding='utf8')
    probe=ROOT/'evals/modules/SCR/app-probe.md';probe.parent.mkdir(parents=True,exist_ok=True);probe.write_text('''# Windows窗口支持探针

当前两类应用为Writer标准DOCX与VS Code Markdown。真实WGC、默认/放大、前台/遮挡/最小化/后台矩阵及限制见[SCR-001交付记录](../../../docs/交付记录/SCR-001/交付记录.md)。原生实现保留窗口实例和进程创建时间，窗口标题不能充当授权或文件读取能力。

UIA可见字符路径暂不可用，保留明确gap，以本地OCR处理获准截图；不读取不可见全文。密集代码OCR仍较慢，不宣称连续性能冻结。

主要资料：[Microsoft WGC概述](https://learn.microsoft.com/en-us/windows/apps/develop/media-authoring-processing/screen-capture)、[IUIAutomationTextPattern](https://learn.microsoft.com/en-us/windows/win32/api/uiautomationclient/nn-uiautomationclient-iuiautomationtextpattern)、[windows-capture2.0.1](https://docs.rs/windows-capture/2.0.1/windows_capture/)、[Win32窗口属性](https://learn.microsoft.com/en-us/windows/win32/winmsg/window-properties)。
''',encoding='utf8')
    print(json.dumps({'applications':2,'real_states':16,'visible_ocr_markers':5,'forbidden_markers':0,'uia_supported':False,'schema_exported':True}))

if __name__=='__main__':main()

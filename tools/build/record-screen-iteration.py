"""Accept SCR-002/003 only after wall-clock, race and actual OCR evidence exists."""
import json
from pathlib import Path
import shutil
import subprocess
ROOT=Path(__file__).resolve().parents[2]
def read(path):return json.loads((ROOT/path).read_text(encoding='utf8'))
def filtered(name):return '\n'.join(s for s in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in s and 'linker stdout:' not in s)+'\n'
def main():
 endurance=read('artifacts/screen/endurance.json');summary=endurance['measurements'][-1]
 assert summary['thirty_minute_stable_capture_passed'] and summary['duration_seconds']>=1800 and summary['captures']>=59 and summary['parse_candidates']==1 and summary['unavailable']==0
 client=read('artifacts/screen/capture-client.json');assert len(client)==4 and client[0]['result']=='frame'
 for r in client[1:3]:assert r['frame_ready_seen'] and not r['copy_permit_sent'] and r['stop_to_return_ms']<1000
 assert client[3]['content_event'] and client[3]['scope_lost_event'] and client[3]['old_permit_rejected']
 tests=filtered('workspace-tests-screen.log');assert 'test result: FAILED' not in tests and 'latest_only_pending_frame_and_undo' in tests
 lint=filtered('workspace-clippy-screen.log');assert 'Finished' in lint and 'error:' not in lint
 for card in ('SCR-002','SCR-003'):
  e=ROOT/f'docs/交付记录/{card}/evidence';e.mkdir(parents=True,exist_ok=True)
  (e/'workspace-tests.log').write_text(tests,encoding='utf8');(e/'clippy.log').write_text(lint,encoding='utf8')
 e=ROOT/'docs/交付记录/SCR-002/evidence'
 for file in ('endurance.json','capture-client.json'):shutil.copyfile(ROOT/'artifacts/screen'/file,e/file)
 (e.parent/'交付记录.md').write_text(f'''# SCR-002交付记录

状态：变化触发/停止边界模块实现与验收完成，未宣称整机持续感知或全部MVP完成。

V1：可配置800ms去抖、普通解析最短3秒、30秒健康兜底。虚拟时钟验证连续输入、切换、显式请求、暂停/恢复；caret/cursor不触发正文。LatestFrameSlot最多1帧，新工作覆盖旧工作；1000次变化仍有界，A→B→A撤销清空过时待处理帧。默认不忽略任意微小变化，只有明确核实的时钟区域可屏蔽，正文单像素变化保留。

V2：真实WGC在FrameArrived后、frame.buffer之前向父进程请求复制许可。此时撤权或切入未授权公开fixture，均未发送copy许可，没有PNG返回；延迟逐项见capture-client.json。FrameAdmission在复制/取帧/解析完成时复检，旧epoch/代际不可恢复。新增实际WinEvent消息线程，内容只监听选中进程，前台/桌面切换仅元数据；fixture进程显式NotifyWinEvent经过真实OS分发产生Content，实际切前台产生ScopeLost并立即废弃旧permit。STATIC测试窗改名未自动产生可用事件，未将手动通知冒称应用自动变化识别；缺事件由30秒兜底补覆盖。20ms可见性轮询补漏，stop不依赖有界通知队列。显式POL撤权还需NativeWindowSession.revoke；前台暂离只停捕获，恢复须重核身份/可见性/POL再激活新permit，不自动复活旧帧。没有实际锁用户屏幕，锁屏路径按desktop-switch/unknown fail-closed设计，系统C0/设备状态装配仍由OPS验收。

V3：**实际墙钟{summary['duration_seconds']:.2f}秒**，WGC健康取帧{summary['captures']}次、解析候选{summary['parse_candidates']}次、不可用{summary['unavailable']}次、结束pending bytes为0。父进程采样峰值RSS {endurance['parent_peak_sampled_rss_bytes']}字节，只统计采样进程，不包含短生命周期GPU helper/桌面合成器。用独立公开Win32小窗口，不采私有桌面。这是WGC+候选去重耐久，未运行完整OCR/MEM链路，不能冒充1小时联合性能。

代码与原生/虚拟时钟/竞态测试见crates/capture-screen-windows，具体计数、逐次采样和回归见[evidence](evidence)。当前支持限制及后续OPS装配要求见[规格](../../../specs/screen/README.md)。
''',encoding='utf8')
 quality=read('artifacts/screen/ocr-quality-report.json');assert quality['actual_public_capture_markers']=={'correct':4,'total':4}
 assert quality['authored_overlay_metrics']['samples']==30 and all(r['boxes_inside_authorized_region'] for r in quality['results'])
 e=ROOT/'docs/交付记录/SCR-003/evidence';shutil.copyfile(ROOT/'artifacts/screen/ocr-quality-report.json',e/'ocr-quality.json')
 real=filtered('screen-quality-test.log');assert '1 passed; 0 failed' in real;(e/'real-local-ocr.log').write_text(real,encoding='utf8')
 schema=subprocess.run([str(ROOT/'target/debug/screen-schema.exe'),'text'],cwd=ROOT,capture_output=True,check=True).stdout
 assert json.loads(schema)['title']=='ScreenTextDocument';(ROOT/'specs/screen/text.schema.json').write_bytes(schema.replace(b'\r\n',b'\n'))
 metrics=quality['authored_overlay_metrics'];latency=quality['latency_seconds']
 (e.parent/'交付记录.md').write_text(f'''# SCR-003交付记录

状态：可见文字/区域OCR/局部差异模块实现与验收完成。UIA真实正向能力仍未支持，采用实际本地OCR；不是用空UIA结果冒充全文能力。

V1：生产Rust VisibleTextParser→真实AppContainer PP-OCRv4字节IPC。4张真实应用WGC截图全部识别可见标记；30张明确合成数字/术语/否定句覆盖层分3种字号，数字串严格一致{metrics['digits_exact_correct']}/30、字母数字归一后的CER {metrics['strict_alnum_cer']:.4%}（{metrics['edit_errors']}/{metrics['reference_chars']}）。3次数字错误都来自I/1、O/0相近字符的工单号，未做自动替换掩盖。四角/矩形100%位于实际获准解析区域，裁剪坐标映射回原图和负坐标显示器。原文、图像SHA、块hash、视口/未知缩放、模型/解析版本和输入修订均保留。公开原资料原始时间未知，另标记仿真发生时间。

V2：真实UIA不可用时只处理已获准PNG，不读取DocumentRange/底层文件或屏幕外正文。契约测试覆盖可信UIA优先不调OCR、错误可见范围拒绝、本地OCR失败留gap、错误修订/取消迟到结果拒绝。复杂布局VLM未注册，明确unsupported，无云回退。表示和OcrLine精确证据经ING同一修订加密提交，必需guard复查作业/来源/捕获窗口；过期图像不可回看，仍获准文字证据可独立引用。物理帧清理由SCR-004/LIF继续实现，不把Unavailable当字节已删除。

V3：显式工具栏区的时钟变化只计chrome_changed，正文数字变化计body_changed；未知区域按正文保守处理。缩放/视口不同不可直接比较。所有差异的business_action_proven恒false，不把滚动/查看/图像差异推断成编辑、创作或保存成功。

34个小样本逐次解析延迟中位数{latency['median']:.3f}s、p95 {latency['p95']:.3f}s、最长{latency['max']:.3f}s；总运行包含debug模型hash核对，不能充当纯推理或整机连续性能。密集完整视口仍是瓶颈，局部区域降低工作量，最新帧合并限制积压。这里不是通用OCR准确率结论。实测与误例见[evidence](evidence)，选择锁在evals/modules/SCR/ocr-selection.manifest.json，完整原文/生成图像保留ignored artifacts。代码见text_parser.rs/text_diff.rs与workers/inference/ocr/README.md，Schema为specs/screen/text.schema.json。
''',encoding='utf8')
 print(json.dumps({'cards':['SCR-002','SCR-003'],'wall_clock_seconds':summary['duration_seconds'],'real_ocr_samples':34}))
if __name__=='__main__':main()

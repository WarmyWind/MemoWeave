# 获准可见窗口与文字

2026-11-17：新增[SCR-005回退与固定50帧质量边界](fallback-quality.md)。parser v2对明确仅边框的UIA继续OCR，对已知边框/空OCR保留缺口；本机UIA仍无正文正向能力。一次回归的错误、启动黑屏及已有核对路径均单列，不以重新选样或持续调参抹去。

当前仅支持明确选择、完整位于单显示器、可核实未遮挡的前台窗口。实际探针支持Writer26.8.3 DOCX与VS Code Markdown，默认/放大矩阵见SCR-001。UIA只读取GetVisibleRanges并检查每字符可见与密码/隐藏属性；本机未取得正向可用结果，实际文字依赖本地PP-OCRv4，不宣称UIA可用。

2026-11-17 新增供 Agent 会话复用的[窗口租约与 RunOnly 读取提供方](agent-window-reader.md)。独立租约不覆盖原观察授权；实际 WGC/固定本地 OCR 在本次运行生成临时观察，返回像素 SHA、文字框、模型和阶段耗时，不经 SourceStore/RET 持久化。组件原生验证已冻结，默认 Pi/UI 选择和执行工具仍由 AGT-004 继续。

`NativeWindowSession`绑定HWND、PID、创建FILETIME与本次内核属性nonce。同HWND重新授权及窗口销毁都不继承旧会话；标题不授予底层文件能力。`CaptureWorkerClient`用一次性WGC helper，干净环境、限定JSON/输出大小、5秒超时（可配置至15秒）与20毫秒取消轮询。帧就绪时先通知父进程；只有身份/前台/授权再次通过才下发像素复制许可。helper在frame.buffer前、复制后再次检查。父进程停止/失活时终止helper，迟到结果不能进入帧槽。

## 合并与停止

`CaptureCoalescer`默认800毫秒内容去抖、普通解析最短3秒、30秒健康兜底，忽略光标/插入符触发。`LatestFrameSlot`最多1个待处理帧；新变化替换旧帧，撤销到已解析内容清空待处理帧。健康采样与业务解析分开计数。`FrameAdmission`以窗口、epochs及单调代际守卫复制、取帧和解析完成；stop清空后重新授权生成新permit。

已核实的时钟/状态区域可用于像素比较屏蔽，默认不屏蔽任何内容；不能按变化小就忽略金额/否定词。`NativeWindowWatch`使用独立消息循环接收真实WinEvent，内容事件只注册选中进程，过滤其他窗口、caret/cursor，不读取窗口标题或文字。全局只接前台/桌面切换元数据，并用20毫秒可见性轮询补漏；失活直接废弃FrameAdmission，不依赖16项事件队列是否已满。前台失活不撤销用户持久窗口许可，恢复须重核身份/可见性/POL并创建新permit，不能复活旧帧。显式POL撤权另调用stop与NativeWindowSession.revoke。入ING事务还须绑定作业租约、捕获窗口、POL stamp，OPS完成系统装配。测试探针的静态true gate只用于公开fixture，不是生产授权入口。消息线程要求与异步回调语义参考[Microsoft SetWinEventHook](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwineventhook)。

## 可见文字表示

`VisibleTextParser`优先使用原生可信UIA可见文字，否则仅向本地ModelProvider发送获准PNG或其严格内含区域，无全文、文件路径、网络或VLM兜底。PNG像素数上限16MP、编码6MiB、输出2000块/4MiB。裁剪不缩放，保存原图SHA、image-relative四角/框、物理桌面框（允许负坐标）、可见视口、实际解析区域、未知的显示比例/文档缩放、原文、backend score、模型身份、输入修订与解析版本。backend score不等于校准后的事实准确率。

`publish_text`将OcrLine精确文本和`SCR.visible`表示扩展在ING同一修订中保存，提交前检查当前图像可用性及必需的作业/来源/窗口guard。图像失效后，仍获准的文字证据可独立引用。`keyframes`与ING二进制到期账本实现普通/关键帧独立保留：Core必须注册ING第二迁移、启用binary_retention并在启动/定时执行sweep。普通截图的五分钟截止与接收回执在同一事务提交，解析完成即删除像素；重试或重启不重置捕获时间。关键帧只按明确当前窗口保留策略延长，模型重要性不构成授权。RunOnly不能提升为长期关键帧。

到期读入口立即按时钟拒绝图像，清理先持久化Unavailable/purging，再删除唯一加密对象并清除blob引用/到期索引。占用导致删除失败时继续拒读且保留账本，重启后重试；没有假报完成。旧表示URL也叠加当前可用性。已经移除的图片不能靠新的保留许可恢复。字节删除不等于SSD取证安全擦除；完整跨模块删除、备份和缓存处理仍归LIF/OPS。

`compare_visible`区分显式配置的正文/界面区域，没有规则时为Unknown，保守纳入正文变化。工具栏时钟变化不产生正文变化；正文数字变化保留。缩放/视口不同时不宣称可直接比较。所有差异均为观察变化，不能证明用户编辑、创作、点击提交或保存成功；工作理解须有相应证据。

## 可重放验证

默认持续组合另生成 `SCR.text_projection.v1`：原 OcrLine 和坐标不变，同一来源表示中增加可逐行验证的完整视口 Text 单元及 Unicode 区间。ING 共用校验器验证哈希、每行内容与位置，UND 将一帧作为一次可见观察，RET 词法/语义目录采用完整投影。这样不会把一次截图的多行视作多个工作片段；OCR 错字仍保留，不从原文件全文补齐。见[默认观察接入](../operations/default-observations.md)。

- `capture_client.py`：实际WGC就绪后、复制许可前撤权和切前台，输出停止延迟与未复制证明。
- `endurance.py`：真实墙钟30分钟稳定公开fixture，健康采样、解析候选及父进程采样RSS；不代替OCR/MEM完整链路耐久测试。
- `prepare_ocr.py` / `quality.py`：4张实际工作应用捕获 + 30个清楚标注的数字/术语/否定句合成覆盖层，三个字级缩放；经过生产Rust parser与真实AppContainer OCR，分别记录数字错误和严格CER。原资料时间未知，导入时显式标记仿真发生时间。
- Rust库/触发/原生身份测试覆盖区域框、UIA优先、OCR失败缺口、迟到结果、工具栏噪声、图像失效独立文字证据、CAS/停止和重授权。
- `action_captures.py` / `action_quality.py`：25条VS Code、20条Writer、5条独立本地Chrome表单，共50条真实应用观察。包括20查看、10未保存编辑、10保存、5实际保存失败、5服务器真实返回HTTP500的提交失败；文件hash及服务端请求作为独立真值，不作为屏幕解析器的可信回执。真实OCR后50张普通图均物理移除、文字仍可引用。每次截图重新显式选窗，因此该组不验证连续同会话差异准确率；固定会话/视口的差异规则另有模块测试。Chrome仅冻结该受控表单范围，不代表任意网站/登录态支持。

当前密集代码全视口OCR仍慢，区域解析/最新帧合并避免队列洪泛，但联合连续性能尚待验收。支持范围与缺口应当在Windows界面中明确呈现。

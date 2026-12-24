# 默认桌面的原生文件接收与本地解析

Native Import 属 OPS 组合，选择/用途/进度视图属 UIW，来源和解析修订仍由 ING 持有。页面没有路径、读取文件、原始字节或任意资源授权 IPC；`choose_import_file` 调用实际 Windows COM IFileOpenDialog，`adopt_import_file` 只能使用该进程刚发出的临时标识。原生调用初始化独立 STA，取消和错误分开处理，限制文件系统项、不改当前目录、不加入最近资料。[Microsoft Common Item Dialog](https://learn.microsoft.com/en-us/windows/win32/shell/common-file-dialog)

选择只读取一次实际普通文件句柄，拒绝 UNC/相对路径、叶节点 reparse、备用数据流、空文件、不支持扩展及格式上限。句柄禁止后续写入/重命名共享；按该句柄取得最终本地磁盘路径并检查磁盘类型，从冻结字节计算 SHA。路径只在原生调用期间使用，不写主库、不返给页面。后续解析不重新打开用户文件。[Microsoft 最终句柄路径说明](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getfinalpathnamebyhandlew)

待选文件使用可清零 RAM，最多八项、合计 128 MiB、单项不超过 ING 的格式上限，十分钟单调期限。专属等待线程至少每秒移除过期项，退出时通知、等待并清空；不是只在下一次读取时隐藏。容量检查发生在冻结文件之后，短时内存还包括当前选择；该上限不是整机 RSS 保证。取消/移除不会删除原用户文件，也不创建来源或授权。

长期背景与模板需要用户明确选择及当前全局记忆授权。确认绑定实际 POL 版本 CAS，只新增所选文件的独立 Memory/work_memory 资源；不新增采集、执行或外发权。用实际采纳时刻登记文字和原件的独立保留期限，再由 ING 接收加密字节。选择时刻作为 captured_at，导入时刻作为 received/recorded；不从文档内日期猜原始发生时间。普通文字按当前 work_days；原音按 audio_days；明确保存的文档原件/图片以有限 work_days 作为本次期限。重复使用已消费标识拒绝，不重复增加授权/来源。

长期入库/解析门仅对正在处理的、原生发行的精确来源身份/资源/字节哈希/用途/时间/作用域/采集代际及当前处理代际生效。其他 Persist/Parse 仍拒绝；长期读取继续核对实际 POL、LIF source/canonical-group 和保留元数据。长期新解析使用实际 STO 当前租约，分别绑定不可变采集信息、处理 epochs、来源修订及固定解析器身份。

所有本地解析包在原生安装配置时逐文件校验；开发入口可明确传 `--import-runtime-root <本地绝对目录> --base-python <本地绝对可执行文件>`，必须成对提供。未配置时如实返回 parser_not_ready，不消耗所选资料；配置不会启动推理、采集或授权。Root 所有者实例持有实际 JobRuntime，恢复旧租约后才接新任务，不自动重放旧业务。

实际调用在 RootWorkRegistry 中执行，客户端必须等待宿主、受限工作进程及管道线程后才离开闭包。停止按钮置独立取消标记；撤权先失去 POL 读取/写入资格，再请求取消与等待。无论绑定/解析/发布在哪个阶段失败，已取得租约均退休；成功以实际 ING 修订完成 STO 作业。正常解析错误与取消分开记作 Failed/Cancelled。尚未理解的表示状态为 MemoryPending，不能发出 Processed 回执、创建已确认事实或任务。音频解码/图片解析的 ASR/OCR 缺口保持显式，尚未在本入口装配完整本地语音/OCR 理解链。

R1 本地接收/解析现已接入[实际临时域](temporary-import.md)。ThisQuestion 使用独立原生范围、RAM 字节/表示和当前 RAM 作业，不向 POL 添加长期授权，不创建 STO 来源作业、保留登记或长期 ING 行。长期记忆关闭时仍可用，不自动退回长期路径。当前设置页的临时结果尚未关联问题，移除或离开该页会关闭；对话附件、批量逐项重试、拖放、导入历史列表和完整理解/索引仍待接线。

原生界面测试使用真实默认程序、WebView2、一次性 DPAPI 资料库及实际 COM 对话框。当前环境 UIA 把文件名 Edit 暴露为普通 Pane、不支持 ValuePattern，因此测试只用 UIA 定位所属进程/可见对话框，随后对其确切可见编辑框发送 WM_SETTEXT/WM_GETTEXT、核对实际文本并触发该窗口的 Open/Cancel。跨进程 SetWindowText/GetWindowText 处理窗口标题，不能替代控件文本；最初测试误用了它们，导致“写入成功”的假象，失败保留。最终测试不发送全局键盘输入、不使用剪贴板、不操作其他应用。[Microsoft SetWindowText](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowtextw)、[GetWindowText](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getwindowtextw)

## 本机解析名额饱和

原件已经登记时，选中文档的解析可在当前授权内等待同一作业的名额，最长两秒。到期仍无名额时返回 `import_processing_capacity`，原批次保留失败项与来源供核对、重试。重试继续使用已保存原件的同一来源。等候及取得实际租约都复核权限和停止信号。调度器用只读快照判断名额，实际授予租约继续在写入事务内核对。[占满两个名额的回归](../../evals/modules/ING/evidence-progress/import-capacity/native.txt)

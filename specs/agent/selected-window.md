# AGT-004：默认 Pi 的会话窗口读取

2026-11-17；提供方变更与消费者验证计划。

OPS 在 `pi_windows` 中组合 SCR 的独立窗口租约、WGC/本地 OCR 和 AGT 的 Core 工具目录。AGT 保持通用信封，不依赖 SCR。UIW 新增仅原生 IPC 的列窗/选窗/撤回操作，模型只能调用无参数的 `read_selected_window`，不能传 HWND、程序、文件路径或扩展范围。原生捕获 helper 由启动参数配置并固定哈希，OCR 来自已验证本地组件。缺组件明确不可用，不切换远端视觉或其他模型。

选择绑定当前会话、单独窗口修订、政策代际、LLM 配置修订与认证绑定。目录响应仅给本机 UI 元数据；候选短期有效，必须来自该会话。外部模型的本次窗口文字发送由选窗界面单独明示，三档执行权限与长期记忆开关都不能替代。选中资源只在本会话加入 Core 范围，重选或撤回清除模型历史、引用和待批准操作。关闭/模型或政策变化/原生窗口身份失效同样撤回。

SCR 提供方新增 `activate_from_host`：只允许从本进程前台窗口切至所选窗口，或保持已在前台的同一所选窗口；其他应用已成为前台时拒绝抢焦点。不自动恢复最小化窗口，不使用 AttachThreadInput。选窗界面明示读取时切到该窗口；激活不等于读取门禁通过，捕获和 OCR 仍检查未遮挡、身份、视口、取消和授权。

窗口可见性在临时的每显示器 DPI 线程上下文中计算物理像素，调用结束恢复原上下文，避免 Tauri 工作线程的虚拟化坐标与 DWM 物理边界混用；屏外/跨屏/遮挡判据保持。依据：[GetWindowRect 的 DPI 说明](https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-getwindowrect)、[SetThreadDpiAwarenessContext](https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-setthreaddpiawarenesscontext)。

实际 Tauri/WebView2 上层辅助窗口会给出空的 DWM 边界；需回读物理像素上下文的 Win32 WindowRect。仅两套边界均无正面积、且 Win32 确认宽或高为零时，该窗口不能遮住目标像素；其余不明边界仍拒绝，不按类名、标题或某个应用做豁免。真实非零遮挡对照仍必须拒读。

`read_selected_window` 返回本地 OCR 原话、实际观察 ID/修订/像素 SHA/模型/坐标/时间与缺口，不宣称完整文件或业务完成。只保留有限的会话内文字引用，无长期来源/RET 发布；模型请求前和显示前核对窗口授权仍有效。保存文件也检查该窗口依赖。窗口变化不使历史观察变成新内容，后续操作必须重新观察。

消费者验证必须使用默认 Root/WebView2、真实 WGC/本地 OCR 与配置 `gpt-6.1-sol`，覆盖正向金额/来源、未选窗口、外发未允许/伪造与过期候选、撤回/重选/关闭/新会话、后台/遮挡和延迟回执。组件证据不代替原生 UI 或完整 AGT-004 验收；电脑/浏览器操作及高影响矩阵继续实施。

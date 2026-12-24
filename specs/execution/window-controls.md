# EXE 提供方：已选窗口的控件观察与操作

2026-11-17，AGT-004 增量设计和消费者验证计划。该提供方负责实际 UI Automation 操作，不放进 SCR 感知模块。EXE 新增对 SCR 公开窗口身份/可见性端口的依赖；既有任务注册表和工程依赖表同步增加 EXE → SCR，无反向依赖或私有表访问。

客户端使用 Core 固定路径/哈希的独立原生 helper；请求只在私有 stdin 上传递真实窗口租约、代际和有界动作。helper 在 MTA 中访问所选窗口的子树，前后检查窗口实例、前台/遮挡和视口，最多访问 512 元素、返回 128 个可见且启用的可操作控件。密码、屏外/隐藏或边界不明的控件排除，不读取编辑框 Value 或整份文档 Text。返回的名字是辅助功能控件标签，不充当 OCR 原话/业务事实，不能由此采纳记忆。模型只应获得 Core 签发的临时观察/控件句柄，不获得 HWND、RuntimeId 或可执行路径。

动作初始支持 invoke、set_value、toggle、select 和有界滚动。执行须再次遍历同一窗口并匹配 RuntimeId、角色、标签、几何和可用模式；检查真实支持能力和可写性。动作无法匹配、过期、撤权、遮挡或切换拒绝。不使用全局键盘、鼠标、剪贴板或脚本执行作为回退，也不申请 UIAccess 或提权。后续不支持的自绘控件/快捷键/pixel 操作单独记录，不能宣称全应用兼容。

读取窗口与操作窗口是独立授权。后续 OPS 消费者应增加明确的本会话操作选择，在当前模型/政策/窗口修订下签发能力；所有动作均登记为 ComputerControl，按现有 POL 三档走实际 Core 票据，不让模型自行标记为 Read。请求批准/帮我批准都需明确批准，完全访问也受实际窗口范围与撤权门限制。操作后整个观察句柄消费，必须重新观察。

UIA 方法可能被目标应用阻塞，因此 Core 每 20ms 检查撤权/取消，超时终止并等待 helper、再回收管道读取线程。动作前后不能把 HRESULT 或调用返回当作业务状态核验；一旦可能已分发但响应丢失，返回未知状态并禁止静默重试，后续须重新观察实际状态。已发生的目标应用副作用不能通过取消回滚。

验证计划使用实际 Windows 标准控件及独立 Chrome/Edge 页面：原生填写/按钮/切换/选择/滚动及独立结果核对；未选窗口、密码/隐藏/屏外、变更句柄/属性/视口、遮挡/后台、撤权/取消、超时和子进程退出；随后由默认 Root/Pi/配置 gpt-6.1-sol 完成真实操作与三档矩阵。提供方通过不等于默认入口已接通或整卡验收。

依据：[UIA 线程要求](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-threading)、[Invoke 的返回与阻塞限制](https://learn.microsoft.com/en-us/windows/win32/api/uiautomationclient/nf-uiautomationclient-iuiautomationinvokepattern-invoke)、[UIAccess 的权限边界](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-securityoverview)。这里的逐窗口能力、短时句柄和结果核验是本项目的设计选择，不是这些文档提供的业务授权保证。

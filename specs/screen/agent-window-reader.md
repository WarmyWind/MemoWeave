# SCR → OPS → AGT：会话窗口读取提供方变更

2026-11-17；AGT-004 增量，整卡仍需验证电脑/浏览器操作和三档权限。

## 提供方与消费者

SCR 新增 `WindowChoice::lease` 和有超时、可撤回的 `WindowTextClient`。OPS 持有原生选择结果、窗口租约和固定 helper 的路径/哈希；AGT 仅消费 Core 注入的工具回调，不依赖 SCR 私有实现、不接收 HWND 或进程路径作为模型参数。UIW 随后提供明确的本次会话选择/撤回入口。

同一窗口的被动采集和多个 Agent 会话必须独立撤回。保留原观察会话的单一属性及其“重新授权使旧会话失效”的行为；新的会话租约使用含随机会话 ID 的独立窗口属性。现有 `WindowSession` 报文不增加字段；原生身份检查接受仍实际存在、且值与当前 nonce 一致的对应属性。窗口消失、PID/创建时间变化、属性删除或 nonce 不匹配均拒绝。租约只由原生选择后创建，属性不等于 POL/会话授权。

读取在固定本地 helper 中执行，禁止 shell/任意参数。父进程在启动、等待和返回前重检 Core 授权、取消及原生前台/遮挡/窗口身份；有界管道和超时负责处理卡住的 UIA 提供方。任何退出路径必须终止并等待自有 helper。仅调用现有可见范围读取，不通过完整文档、ValuePattern 或控件 Name 补正文。保留 password/hidden/屏外排除和明确 gaps。返回只是一份即时观察，不证明文件事实或业务完成。

本机 UIA 探测实际耗尽预算且无正文，保留失败，不能据此宣称读取可用。工作读取新增 `RunOnlyWindowReader`，使用已验证的 WGC + 固定本地 OCR；每次捕获和 OCR 前/中/后检查同一窗口/视口和当前门禁。输入仅在 RAM 中构造 ThisRun / RunOnly 来源，绑定确切作业、来源、修订和授权；不调用 SourceStore、RET 或任何持久化发布。返回文字、框、模型身份、像素 SHA 和实际阶段耗时；像素随运行所有者释放。UIA helper 是有明确缺口的可选提供方，不作为当前可用正文能力。

验证必须包含原观察会话与两个租约并存、独立撤回、关闭/重新选择、真实两个测试窗口的前台/遮挡变化，以及真实 WGC/OCR 的正向可见正文、受限内容缺席和取消/超时。替身不能证明这些原生能力。AGT 消费者还需核对工具信封、会话范围、外发授权和实际配置模型；未接通部分不得记为整卡完成。

依据：[GetVisibleRanges](https://learn.microsoft.com/en-us/windows/win32/api/uiautomationclient/nf-uiautomationclient-iuiautomationtextpattern-getvisibleranges)、[GetBoundingRectangles](https://learn.microsoft.com/en-us/windows/win32/api/uiautomationclient/nf-uiautomationclient-iuiautomationtextrange-getboundingrectangles)、[SetPropW](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setpropw)、[RemovePropW](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-removepropw)。

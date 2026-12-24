# 外部 Agent 元数据探测

2026-11-15；MDL-006、UIW-014、POL-006增量，整卡未接受。

MDL 拥有候选程序和探针。OPS 从 Windows 安装目录接入检测组件和随包解释器，开发启动仍可显式指定组件根和实际解释器。显式扫描搜索 PATH 中的 codex、claude、dsh、opencode，也查找 Codex 在当前用户的安装位置。只运行原生 .exe 的固定版本参数，返回实际路径、SHA 和可解析版本。程序同名时仍需要核对协议，脚本启动器和未知版本显示未验证。扫描只读取程序及协议元数据，切换和启动问答由用户分别选择。

Codex 0.167.0、0.169.0 和 0.171.0 进入只读协议核对，程序生成公开协议，同时返回无刷新的登录状态和临时只读会话的模型、提供方及工具限制。已安装的 Codex 在自己的进程内处理凭据。检测结果只向界面提供允许公开的元数据。

对版本命令，原生Job从挂起创建起约束进程树、3秒上限、stdout最多8192字节；未知版本不继续进入协议。整体元数据worker以固定源码SHA校验、前端无工作正文输入、64KiB回执/45秒父进程上限运行，取消后实际等待拥有的解释器退出，其Job句柄关闭会收集CLI子进程。base Python拒绝venv重定向启动器。并发扫描被拒绝，取消标志与入场同锁建立，避免刚入场的停止被重置。探测快照只留RAM，冷重开重新扫描。

本机实测使用 Codex。Claude Code、DSH、OpenCode 在列表中显示探测结果。选择 Codex 后保存程序、公开协议和配置指纹，启动时复核所选代理。独立 Codex 代理只支持问答，内置助理可复用 Codex 登录。Windows 安装包包含独立问答所需的本地词表运行时，GGUF 中的权重张量数量为零。问答和长期记忆分别授权。

Windows 模型设置和会话 Agent 设置均显示上述候选。Claude Code、DSH 和 OpenCode 可做安装检测，其认证模型与会话代理的启用待适配验证。Codex 模型目录读取已登录账号的可见模型、有效配置和默认项。独立 Codex 代理使用单独的只读协议绑定。 [模型目录接口](https://learn.chatgpt.com/docs/app-server#list-models-modellist)

参考实现仅用一手资料：[Claude Code程序化接口](https://code.claude.com/docs/en/headless)区分CLI和带工具批准回调的SDK；[OpenCode CLI](https://opencode.ai/docs/cli/)明确共享后台服务与独立服务行为，因此后续适配不能误用或停止用户已有服务；DSH候选采用[DeepSeek官方Harness固定CLI帮助](https://github.com/deepseek-ai/deepseek-harness/blob/39163dd30f703a79079e2d2446545cff3c453738/docs/cli-help.md)，不将同名社区CLI当作该协议。参考版本/页面摘要见external-agent-research.json，尚未据此安装或宣称接入三者。

证据在`evals/modules/MDL/evidence-progress/agent-discovery/`。含6项真实原生CLI夹具（不是实际Claude等程序）、4项Rust、5项真实WebView2检查，区分受控故障程序与实际已安装Codex。记录扫描/取消各一次耗时，不作p95或高负载结论。

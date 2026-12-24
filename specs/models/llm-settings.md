# Pi LLM配置与凭据边界

MDL-005/007；2026-11-15。MDL拥有配置与诊断契约、加密记录和连接检测客户端；OPS持有实际profile、系统保护密钥及本机运行时；UIW只编辑配置与显示掩码。UIW→MDL新增消费仅用于这些公共DTO，不取得数据库、凭据或模型执行句柄。主模型基准遵循[用户最新约束](../../docs/开发与验收模型约束_1115.md)。

配置包括 OpenAI 兼容、Anthropic Messages 或 Codex 登录提供方、服务地址、模型 ID 和连接位置。本机仅接受明确的 127.0.0.1 或 [::1] HTTP 地址，外部服务要求 HTTPS。地址拒绝 userinfo、查询凭据、fragment、反斜杠和非规范变体。OpenAI 兼容地址使用 /v1，Anthropic 根地址或 /v1 在 worker 内归一为 SDK 根地址。Codex 登录固定为 `https://chatgpt.com/backend-api`，使用 pi-ai 的 `openai-codex-responses`。设置页提供从本机配置读到的模型 ID，并允许编辑。内置目录有该 ID 时采用已声明能力。目录里缺少该 ID 时，用同一固定路由按文本请求发送该 ID，由服务判断账号可用性。模型 ID 有长度和控制字符限制。

配置保存在独立`llm-settings.aead`。其密钥由实际profile的DPAPI保护主密钥按用途派生；存储使用既有ProtectedDocument原子加密替换。前端回读只有has_credential，不返回密钥或可兑换密钥的句柄。保存修订使用CAS；更换提供方或站点时Keep不会把旧密钥带到新站点。明文序列化缓冲在Rust侧Zeroizing，密钥输入保存后清空；不声称JS字符串或系统内存取证擦除。损坏配置保持原文件，诊断不可用但不会阻止其余Core读服务启动。

连接检测是显式、一次性的诊断动作。Core将当前修订配置写入拥有的Node进程匿名stdin，密钥不在命令行、环境、临时文件或普通日志中。worker固定发送“Reply OK.”，不接受自由提示、记忆、文件或工具字段。模型输出和任意服务端错误正文均不回传，只返回封闭状态码、版本和请求计数。中止时无法确认请求计数则为null，不能假报零次。

实际采用固定的 pi-ai 1.10.0 适配器。用户选择使用本机 Codex 登录时，原生层核对 Codex 文件式登录、账号声明和剩余有效期。令牌只在初始化与检测的匿名管道中借用。织记保存提供方、模型、固定端点和自动跟随偏好。模型目录缓存按登录与本机配置绑定，登录变化使旧上下文失效。Codex 登录过期时可在 Codex 续登并刷新。

Node 22.23.5、worker 和锁定依赖匹配[运行时清单](pi-runtime.json)。连接检测在八秒 Node 超时和十二秒 Core 上限内最多发送一个 HTTP 请求。请求限制在所选站点的 chat/completions、messages 或固定 Codex Responses 入口，Anthropic SDK 的 beta=true 为受限例外。取消或配置实际更改后，Core 终止并等待探针进程。Codex 使用受约束的 SSE 和明确继承的系统代理。对话遇到响应头前的临时连接错误时，JSON 文本或 zstd 编码的同一正文最多重试一次，每次都经 Core 重新准入；连接检测单独遵守单请求限制。

Windows规范路径的verbatim磁盘前缀会触发Node22入口解析错误；只移除该命名空间前缀，保留已核验的实际规范磁盘路径及Unicode。转换前后拒绝网络路径，不通过shell启动。

保存和诊断不新增记忆、采集或后台出网授权，不启动后台工作。用户手动发送的对话使用当前配置模型；长期记忆的外发在设置中单独允许，实际返回前按来源核对Cloud/Memory授权及当前修订。诊断不代替完整Agent/工具验收。已完成真实pi-ai/Codex认证的`gpt-6.1-sol`连接与原生工作切片，证据见[首轮记录](../../evals/modules/MDL/evidence-progress/pi-codex-oauth/metrics.json)。AGT-007现已接每次实际HTTP请求前的Core准入，绑定模型/运行与实际正文摘要，重新核对全部保留来源的当前修订、可用性与外发许可，参见[协议](../agent/stdio-v1.md)及[最新验收证据](../../evals/modules/AGT/evidence-progress/model-admission/metrics.json)。不据此声称所有API提供方账号或整套MVP已验收。

白名单 IPC 包括 get_llm_settings、save_llm_settings、probe_llm_connection、cancel_llm_probe、get_codex_login_status、refresh_codex_models、use_codex_login、get_builtin_memory_consent 和 set_builtin_memory_consent。保存的 Codex 配置含提供方、固定地址和模型 ID。本机登录复用动作兼容只接收预期修订的请求。记忆许可会核对模型配置与授权修订。原生入口从 Windows 安装目录接入锁定的 Pi，开发启动可指定 `--pi-runtime-root` 和 `--pi-node`。

首启第一步保存模型和显式检测连接。第二步开启工作记忆后，可分别允许使用相关长期记忆和自动整理导入资料。模型保存和连接检测无需开启工作记忆。授权回读以 Core 当前配置与策略为准。

Windows 模型设置支持自动跟随本机 Codex 模型。模型目录从已登录的 Codex App Server 的 `model/list` 读取，有效本机配置优先，其余情况采用账号返回的默认项。固定模型保存独立选择。跟随模型变化时更新配置修订，会话和资料授权按新修订核对。模型目录只返回必要的模型标识和状态。[Codex App Server 模型目录](https://learn.chatgpt.com/docs/app-server#list-models-modellist)

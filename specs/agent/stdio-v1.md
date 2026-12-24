# 内置 Pi 宿主协议 v1

AGT 拥有 `workers/agent`，固定 `@earendil-works/pi-agent-core` / `pi-ai` 1.10.0；完整依赖 integrity 在 package-lock。Node 项目私有运行时 22.23.5，不修改系统默认版本。只加载声明的工具，不使用 coding-agent 的自动发现、全局配置/凭据和任意 shell 工具。

2026-11-15配置模型增量：initialize可包含明确provider和route，支持OpenAI兼容、Anthropic Messages、Codex登录三种pi-ai接口；旧省略字段的报文仍只表示环回OpenAI兼容。Codex凭据只由原生层借入，worker不读认证文件。initialized返回实际选用的provider/model/route，Core逐项核对。服务地址按配置闭合，Codex固定chatgpt.com的Responses入口并使用SSE，拒绝重定向；不隐式回退到本地或其他模型。以下“仅环回”的描述为最初独立宿主切片；当前限制以[LLM配置契约](../models/llm-settings.md)为准。

每个命令含 schema_version=1、type、request_id、session；实际闭合字段校验见 `protocol.mjs`。initialize 指定当前本地 endpoint、model、最多32个工具描述；prompt 为不超过32KiB的文本；tool_result 绑定当前 run 和 call_id，最大64KiB；cancel/shutdown 作用当前会话。未知命令/字段/ID拒绝；每JSONL帧最多256KiB，超长无换行输入终止宿主。UTF8分块在完整行后解码。

事件包括 ready、initialized、started、progress、text_delta、model_request、tool_request、finished、cancelled、stopped、error。序号单调，事件带 session/run；不把 Pi 的思考或原始异常直接推给界面。最终结果含完成/失败/取消，不能把“模型回复已完成”当作文件保存或业务完成证明。

2026-11-15逐次发送准入：pi-ai在每次实际HTTP fetch之前发出model_request，包含当前provider/model/route、一次性call_id、实际序列化请求正文的context_sha256和input_bytes。正文及认证头不进入该事件；input_bytes只是字节数，不表示token或费用。Core核对初始化时绑定的模型、当前run/session、合法摘要、1字节至1MiB正文、一次性call_id和每轮最多8次请求，再核对当前运行许可、模型/登录绑定、全部保留引用的当前修订、可用性及逐来源外发授权。工具结果后续请求和沿用历史上下文的请求都经过同一入口。

Core回复闭合model_permit命令，字段为schema_version、type、request_id、session、call_id、context_sha256、allowed。worker仅接受当前运行、call_id和摘要均匹配的回执，等待受当前run的既有预算和取消共同约束；拒绝、取消、截止、重复/错摘要回执均不取得发送许可。旧版另设5秒计时，会在原生检查仍有效时提前失败，真实Sol多轮测试已捕获model_admission_timeout且没有HTTP响应；现移除此独立计时，不延长run预算、不缓存许可或跳过引用检查。受控SDK/HTTP测试实际等待5.5秒仍0发送，精确许可后才发送，同worker下一轮继续。错误路由在请求准入前即被拒绝，准入后再检查取消，实际fetch拒绝重定向且关闭SDK重试。来源失效会清空旧会话上下文。此检查不增加用户审批弹窗；写文件等副作用仍单独经过Core工具审批。受控HTTP协议负例与真实配置模型的质量/原生交互证据分列。

工具仅代理：Pi 生成参数，Core 收到 tool_request 后验证来源、范围与批准，返回结果。worker 不读主库、不自己授权、不发现本机其他 Agent 密钥。当前宿主只接受明确环回 HTTP /v1；fetch 锁定同 origin 的 chat/completions 并拒绝重定向。外部模型配置/出网网关在 MDL-005 和后续 Root 适配中实现，不能据此声称已支持。

2026-11-17有界运行预算：prompt可带由原生Core选择的闭合budget枚举，不能带任意时长、权限或批准字段。standard保留120秒/8次模型请求/8轮/32次工具；question为180秒/12次模型请求/12轮/32次工具；work为600秒/16次模型请求/16轮/64次工具。默认Root依据原生判定的只读问题或明确工作请求选择，不从资料或模型工具参数取得。上文“每轮最多8次请求”仅对应standard，当前上限随该预设同步由Rust和worker执行，模型/路由/正文上限与逐次外发门不变。

资料读取后的完整工作曾实际触及120秒固定截止而没有保存，因此扩展明确工作请求的预算，不以删掉图片或减少资料规避。时限、模型/工具次数耗尽均明确失败，不能把达到循环上限当成功完成；run_deadline_exceeded映射超时，run_budget_exhausted映射预算耗尽。Core工具live检查同时核对本轮截止，过期不能提交文件；原生批准等待也受同一截止和原有60秒上限约束。

单个工具仍最多等待60秒，回答64KiB，历史256条/512KiB后需新会话。取消先abort Pi并拒绝所有待工具回调，再waitForIdle；shutdown结清后刷出stopped并退出。生产Core必须等待真实子进程退出，不能只用worker字符串回执。协议中的受控HTTP循环仅证明真实SDK/worker预算边界，不是本地模型或真实工作质量基准。

failed终态可含failure_detail：闭合code枚举（原生准入等待/拒绝、工具等待、工具输出缺失、重复项、参数格式、上下文上限、响应中断、连接异常、HTTP失败或未知）及可空http_status（100–599）。Rust拒绝未知code、额外嵌套字段、无效状态码或成功终态携带失败详情；不转发服务端原始消息、地址、头或正文。HTTP状态由实际fetch统一采集，覆盖三种pi-ai接口，不依赖各SDK是否实现onResponse。界面只给相应可操作的简短提示；通用agent_failed没有诊断时仍表示原因未知。新增诊断模块进入固定运行时文件SHA校验。

流式相邻文字按512字节或100ms合并，模型/工具请求和终态前显式flush；取消、截止和旧run关闭时丢弃未发送片段，整轮64KiB上限不变。该模块也纳入运行时SHA。真实SDK受控200小片段验证合并后正文逐字相同、少于25个原生文字帧；它不代表真实模型质量或延迟。

原生客户端的高级open_with_polling/run_with_polling把空管道等待与实际帧的权限检查分开：空等待每25ms检查原生取消信号；每个收到的帧仍先完成完整权限/来源检查，之后才进入模型许可、工具处理或文字回调。原有open/run/run_with_budget继续以同一完整检查作为两个回调，保持旧消费者语义。默认Root的请求理解、后台相关性判断和主回答均使用快取消信号等待；实际模型发送与工具执行/提交保持原有完整live门，界面读取亦复核当前来源。没有权限结果的时间缓存。WorkPermit.is_live本已执行同一完整门，调用方不再紧接着重复执行。测试构建单独统计完整门的调用次数/耗时，不构成生产诊断开关或模型可调用工具。

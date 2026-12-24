# 任务隔离、固定Codex桥接与停止状态

`ExecutionRuntime` 实现 C-EXE-v1 的运行端口，注入真实Core `RunGate`、用户响应来源 `ResponseGate`、时钟、唯一出网分发器和界面事件口。模块没有直接访问MDL实现的依赖；Core组合根在分发器内使用MDL EgressGateway，后者取得预算/唯一发送权后才调用固定 `CodexBridge`。测试中提供了真实组合的最小实现，正式应用仍由OPS装配。业务代码不得把低层bridge当另一个不经网关的模型出口。

每个run绑定固定后端、ContextPackage、scope修订和输入hash。准备重投只返回原运行，不重复发送；已有草稿重复start不再调用Agent。进程重启不恢复原上下文正文、不自动重发未知操作，也不把旧运行转到新后端。SQLCipher `exe_runs` 只保存ID、hash、用途、状态、决策绑定和回答来源ID，不保存上下文、问题正文或草稿；STO回执/outbox也只有ID/状态。RunOnly的本模块业务状态仅在内存，结束清除，草稿内容和持有的目标/正文副本做Drop零化。MDL计量审计有自己的保留规则，这不是“整个程序零SQL”或全部内存副本物理擦除的声明。

运行中的取消旗标在独立控制表中，先原子限制新步骤，再等待业务状态和磁盘记录。Core可预先持有此不可复活的控制句柄，取消不依赖工作库writer空闲。后端只给出结构化草稿时运行仍处在宿主交付阶段，`draft_ready_files_pending`不能显示为任务完成；collect只给草稿。界面/产物交接使用 `serialized_collect`，在复制和序列化后复核当前权限/来源/上下文。EXE-003的文件提交还须单独复核输出许可。

审批和澄清绑定run、action hash、scope修订、包ID、query版本、期限和可信用户响应来源；只收SourceRef，不把任意模型文字当用户批准。旧绑定、撤权、错回答或篡改重投拒绝。回答不会自动扩大scope，Core须重新核实回答来源和用途。问题正文只走当前获准界面事件，不写运行表；同一回答重投不再改变状态。当前原生工具审批一律拒绝，审批状态是Core受控动作的预留端口。

固定桥接只接受受限JSONL字段，不能由资料指定可执行程序、URL、Schema或原生工具。工作文本通过pipe传递，Codex使用新的空临时cwd及ephemeral只读线程；不复制整库/认证到工作目录。不读取认证文件；认证仍由已有harness负责。覆盖MCP、插件、shell、图像/浏览器/电脑操作、其他Agent、hooks、外部记忆与历史等当前版本配置，MCP配置键通过官方 `config/read` 在创建线程前发现，再以子进程局部覆盖逐个禁用，不修改用户全局配置。特殊MCP名字不能安全表示为CLI键时拒绝该适配路径。MCP目录完整分页复核，未知工具item或服务器工具/审批请求拒绝，不能靠观察到某个工具事件后才声称先前副作用未发生。

Codex及后代在恢复首条指令前加入Windows Job Object（最多4进程、每进程1GiB上限、关闭job即终止树），仅继承所需系统/配置/认证/代理环境，其他服务凭据不继承。这是进程树和资源约束，不是给需要现有认证与模型联网的harness施加AppContainer。无原生工具能力与真实文件/本地端点canary测试共同限定当前支持范围；其他本地推理进程仍沿用MDL的无网络AppContainer。

桥接核对实际CLI版本、公开协议SHA、provider/model和有效配置/代理环境指纹。配置正文只在本机用于hash，不作为模型输入或审计正文；指纹变化使旧运行拒绝发送，不能静默更新旧审批或更换出网路线。provider标签并不等于网络抓包，本版本实际网络由已配置harness负责。描述继承的远端模型路线，不能称离线。Structured Outputs只支持JSON Schema子集，因此RPT带不同literal kind的互斥AST变体被受控适配为anyOf，并由独立原Schema/Rust解析再次校验；不放宽任意联合：[官方结构化输出说明](https://developers.openai.com/api/docs/guides/structured-outputs)。

中断发送正式 `turn/interrupt`，匹配到相同thread/turn的终态才产生可信ACK；仅请求成功、断连、超时或杀进程均不足以证明远端已停止。结束前刚好完成的草稿会被丢弃，不再保存。Core保留不含正文的控制回执，使MDL因撤权拒绝交回模型内容时仍能记录实际停止ACK；无ACK保持Unknown。退出本地树不等于远端回滚，也不等于已保存文件被删除。中断无usage时预算按MDL预留估算结算，不把未知费用记零；采用协议没有已验证的供应商硬输出token上限。

验证边界：默认测试覆盖真实SQLCipher运行/CAS/幂等、受阻writer下独立停止、审批版本/身份、R1、实际进程死亡重启；受控JSONL故障测试不冒充模型实测。另有实际Codex公开虚构输入的注入、正式中断、桥接死亡树清理、MCP启动抑制，以及真正的Runtime→MDL→bridge→Codex组合。正常输出还由RPT独立反序列化/结构校验；这不是工作事实正确、正式文件已保存或UI/MVP已完成的证明。

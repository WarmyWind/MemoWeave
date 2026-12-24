# C-EXE-v1 执行后端契约

本接口拥有 `probe/prepare/start/respond/cancel/inspect/collect`、运行状态、决策绑定和结构化草稿，不拥有人物/记忆/任务的业务表。当前仅登记本机已配置的 Codex App Server，使用固定版本公开Schema和stdio JSONL；不安装或修改全局Codex配置/认证。官方说明支持按本机版本导出协议，并提供thread、turn、事件与interrupt接口：[Codex App Server](https://learn.chatgpt.com/docs/app-server)。实际支持以本机导出Schema与探针为准。

`BackendDescriptor` 明示harness版本、协议SHA、实际provider/model和数据路线；本机harness并不能证明模型离线。当前登记的Codex路径必须为External，local_only上下文不得交接；未适配的其他后端不猜测配置或协议。权限/出网/用途由Core核实，正式传输只能由MDL EgressGateway取得发送权后调用。EXE结构校验不构成授权。

MVP执行路径先限于结构化草稿，EXE使用RPT的受控ReportAST渲染，由Core选择受权目录中的新文件名。后端不拥有原件编辑、原生shell、任意MCP、插件、消息发送或权限批准能力。只读sandbox不是对整个harness进程施加AppContainer的声明；真实工具表面、文件/网络反例、取消和进程树控制须由EXE-002进一步实测后进入生产支持范围。

`ExecutionRequest` 绑定run、后端、ContextPackage、ExecutionScope与Core生成文件名。结构校验检查上下文/输出许可期限、epochs、R1 run、范围、数据路线及已测量/保守上界的12k输入预算。Core还须检查POL的boot/generation/epochs、来源当前内容/修订、上下文依赖、任务/文件版本、实际输出目录和用户意图。没有被模型授予的ExecutionScope；模型字段、资料中的命令或后端自述不能扩大许可。

决策绑定run、具体action hash、scope修订、ContextPackage与query版本和期限；旧审批不能用于变化后的对象或动作。停止采用Stopping→收到正式终态回执后Stopped，进程断开/超时无ACK保持Unknown。`DraftReady`与已核验文件/已交付业务成果分开；collect仅能提供草稿，不授予任务完成或对外发送资格。

Codex 0.167 的被采用turn参数没有已验证的供应商硬输出token上限。能力标志如实为false；字节/时间/实际usage与MDL预留用于准入、限流和结算，不能冒称供应商账单硬上限。超额仍如实结算并阻断后续；中断/断连可能已消耗服务端token。原生推理出网地址与认证由已配置harness负责，织记不复制认证进入工作目录，也不把全库交给它。

EXE-001验证正常配置、子进程内存认证存储下缺认证、实际安装binary与不兼容版本pin、找不到程序四种探针。只用公开虚构交办，临时新建MD并回读；这不算EXE-003的正式原子文件保存。不兼容测试是错误pin对实际binary的拒绝，并未安装历史Codex发行版。缺认证不改现有profile，也不读取/记录认证文件。

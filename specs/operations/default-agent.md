# 默认应用的 Codex 只读问答

原生安装参数 `--agent-runtime-root <本地绝对组件目录> --base-python <本地绝对基础解释器>` 配置本机 Codex 与固定本地词表。可与 Imports 参数组合，共用基础解释器；这些路径不接受 WebView 输入。默认不开 Agent 授权，也不因既有探测报告存在而判定就绪。

组件校验在后台进行，桌面与真实资料读取先启动。设置中的 `configuration_state` 区分未配置、校验中、当前校验通过和失败；失败保留可用资料界面，不退回远程词表或其他模型。Native `configure_agent` 同步入口仅供原生组合与测试。固定 GGUF 全量哈希在调试构建首轮耗时明显，因此不能阻塞 UI 启动；该耗时单独记录，不掩盖为回答延迟。

`workers/execution/handshake.py` 使用已安装 CLI 的实际版本、公开协议 schema、`account/read`、当前配置与临时只读线程。它不启动模型 turn，不输出账号或配置正文，只给出后端、配置哈希和有限错误。校验通过表示当前组件与授权配置兼容，不代表已经完成模型生成。每次真实调用的固定 bridge 再检配置哈希与协议；改变后拒绝发送。没有读取历史 `artifacts/execution/backend-probe.json` 来装配生产服务。

用户明确开启问答后，POL CAS 仅管理专用 Agent/问题资源的 `work_question` Execution/Memory/Cloud 权限，固定当前提供方；不授予感知或长期记忆权限。关闭或设置失败先撤销可用结果、限制临时范围、取消并等待 Root 登记工作；等待未完成保持 Pending。保留无关资源和权限。MVP 当前本机累计额度为一百万 tokens，重启不清零，同一 request_id 不再次发起或计费；额度是现有 MDL 保守计量与实际用量账本，不声称是提供方硬输出上限或货币报价。

每个问题通过真实 LIF 建立 ING/RET/OPS 临时域。Root 先核验并登记 SourceRecord 的确切原生来源证明，再由 ING 接收问题与原文；没有靠序列化 run_id 放开写门。实际 ContextBuilder、HybridSearch、来源重检、本地 Qwen 词表、单一 EgressGateway 与 CodexTransport 在同一 RootWorkRegistry 生命周期中运行。计量作业同时检查临时域、取消状态、当前 POL/LIF 代际和所有来源修订。没有使用可控字节计数器替代实际词表。

清除问题、撤权、删除或到期先拒绝使用，再等待实际工作，最后由真实 ING/RET/OPS 端口擦除 RAM。RET 清理包含上下文缓存、同一词法/语义索引所有者；每 500ms 执行实际临时域与问题过期维护。问题、回答与引用不创建 ING 长期行或 STO 解析作业。LIF 和 MDL 仍保留不含正文的控制与调用账本。正常 Root 退出撤销问答并等待已登记工作；未返回的所有者继续持有拒绝状态，不能将取消请求描述为完成。

默认问答使用问题中明确提供的内容、用户[明确关联的临时附件](question-attachments.md)及另行授权的[长期词法背景](default-background.md)。前台情境仍为代次0、无当前情境，准备执行尚待接入。当前组合不代表所有P0闭环完成。真实回归使用公开问题、工作文档、截图及会议原话、实际本地模型组件、编译的默认WebView2应用与一次性资料目录；不将单样本回答延迟当成p95或质量全量验收。

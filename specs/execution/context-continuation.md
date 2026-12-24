# 完整工作上下文与澄清续跑

`context_preparation_dispatcher` 使用实际 RET `ContextHandle`，发出与只读问答相同的来源绑定帧：Q1 是用户目标，S* 是当前获准来源，C1 是已验证的背景、任务、术语、事件阶段和缺口。序列化的 `ContextPackage` 不能代替句柄，任何字段被改动都拒绝。固定准备模板、每项来源权限、实际 Codex 路由、账本预算和最终来源修订检查继续由原有 MDL 网关执行。C1 不能作为产物的原始来源引用。

Root 的 `RootPreparationContexts` 为每个运行保管句柄，并提供两种不同检查：`allows_request` 是实际 EXE RunGate 的附加条件；`binding` 仅在所有已接受的答案都已进入当前包时允许派发。Root 仍必须额外核对真实 ExecutionScope、输出目录、POL/生命周期代际，不能把本服务当成文件授权。正式桌面启动器尚未组合此服务，本切片不宣称默认应用可以准备文件。

澄清问题由 EXE 产生 `DecisionBinding`，包含运行、问题摘要、查询修订、上下文包、输出权限修订和有效期。Root 的获准用户输入适配器把回答保存为 UserCorrection，正文为 `preparation_answer_text` 的规范化 JSON。`permits_response` 和 EXE 自身共同检查来源及精确绑定；资料正文或另一会话的回答不能成为用户决策。

`accept_answer` 先让 EXE 接受该具体回答，再由 RET `supplement_clarification` 完整保留背景和约束、增加回答证据，并重新计量预算。RET 增加同一 query 的修订、生成新 package ID，使旧句柄失效；保留原到期时间，不因回答延长旧背景寿命。不截断关键证据，不重新执行模型总结，不改变历史项目归属。

EXE 的 `refresh_clarified_context` 仅接受已记录的澄清回执，保持运行、目标、用途、代际和输出权限，查询修订严格加一，并要求新包包含所有回答来源。它不启动 Agent；新包再次通过 Root gate 后才可继续。同载荷重投幂等，改变目标、缺失答案、跳版本、撤权、运行已开始或已产生草稿时均拒绝。过期背景需要重新检索，不沿用旧许可或静默延长 TTL。

最终保存继续使用受控 ReportAST → 实际 DOCX/Markdown → 文件身份/哈希与独立回读 → Root 注册 ING 来源、UND SavedCopy/AgentAssisted 和实际任务阶段。所有上下文输入和澄清答案都登记为删除依赖，未被正文引用的输入也不能遗漏。保存不代表外部交付或整项任务完成。

ING 新增 `resolve_dependency`，只供派生依据检查：长期来源可以在自身当前权限下成为临时产物的依据，不能把临时依据提升到长期用途，也不能跨 R1 会话。嵌套依赖逐层检查父用途，仍受原有遍历上限约束；直接 `current/view/resolve` 保持严格范围。Root 托管文件的原件读取同样检查这些依赖。独立用户文件继续由用户拥有，不因托管入口失效而自动删除。

当前限制：正式 Root 的设置、执行 UI、全模块取消/等待和到期调度还需接线；本服务不替代 LIF 的先行拒绝屏障。两条公开虚构目标的实际 Codex 用例及其真实文件只证明该输入下的链路，不能作为全部问答/准备质量或完整 P0 MVP 的验收。时钟、实体语义、源采纳和用户授权在这些集成夹具中明确控制；实际 Codex、SQLCipher、本地计量、文件写入和回读没有替身。

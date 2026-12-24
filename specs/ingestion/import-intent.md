# 历史导入用途与统一提案入口

`ImportIntentRouter` 只拥有 ING 的导入快照和来源关系。Root 在解析完成后提供当前主证据、可选的明确选定前版、用途范围和 epochs；gate 绑定当前项目、用户的前版选择及权限。入口拒绝尚未解析、非导入种类、不同 scope、陈旧修订和失效 epoch。`PreparedImport` 没有反序列化入口，也不是授权凭证；每次向 UND/MEM/TSK 交接前再次 `revalidate`，消费者仍执行自己的证据校验、权限门和提交 CAS。

来源捕获 epochs 与当前 request epochs 分开核对：前者保持历史来源身份，后者由实际 gate 验证当前权限；不要求两个代际数值相等，也不自动刷新旧请求。解析作业绑定见[当前导入作业](current-job.md)。

三种用途共用现有关联、提案和证据接口。背景材料补齐过去的观察，不凭导入动作确认完成或创建一次新的业务事件。正式模板保留原文和来源，但 `resolve_deadline` 返回需要本次参数，不将旧月份/日期填成本次固定值；UND 原有 Template 规则不自动创建任务。仅本次资料沿用 R1：SourceStore、MemoryRepository、TaskRepository 的本次 RAM 空间，不能进入长期库、长期索引或可复用流程；Root 结束 run 时必须调用全部参与者的 `end_run`，后续使用仍检查来源可用性。

时间沿用 `SourceRecord.time` 与 provenance：`occurred` 是形成/发生时间，`received_at` 是导入时间，`known_from` 是记忆实际获知时间。相对日期只锚定 occurred；未知形成时间不按 received_at 补造。历史到期提醒由 TSK 现有有效窗口规则拒绝，不通过改写期限制造“今天逾期”的新通知。

同内容文件按 SHA 提出 `IdenticalCopy`，调用现有 `byte_references` 获得可访问的引用，保留各来源的独立 AEAD 所有权。相同字节不证明同一次交办，不能自动合并业务事件。Root 明确选择的不同内容前版返回 `VersionNeedsReview`，不能覆盖人工确认；仍通过 MEM 普通提案门提交冲突或请求复核。文件名不参与相同内容判定，也不能替用户选择项目/前版。

ING 没有新增到 MEM/UND/TSK 的生产依赖或私表访问。消费者集成测试在 TSK 测试目标中装配真实 SQLCipher、ING、MEM、UND 验证器、TSK 提交和提醒服务。任务抽取内容与角色是明确编写的契约输入，不能当成本地模型准确率；实际 Qwen 质量已有 UND 独立评测。全局启动器、导入 UI 和所有生命周期参与者的 Root 装配仍是 MVP 后续门禁，本模块测试不代表已完成桌面端到端工作流。

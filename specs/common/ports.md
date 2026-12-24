# C-FND-v1 公共契约

来源代码为 `crates/core-domain`，`export-schema` 导出 `events.schema.json`。所有模块引用公共 ID、时间和端口；不得以同名私有 DTO 隐式改变含义。

- ID：非零 UUID。来源自然键为 `(device_id, stream_id, sequence)`，同一流计数持久递增；新建计数器必须新建流。重放相同自然键，不能因接收时间不同产生新来源。
- JSON 整数上限为 9007199254740991，避免 JavaScript 精度损失；超限明确拒绝。epoch、修订从 1 开始。
- 发生、采集、接收、记录及事实有效时间彼此独立。原时间未知使用 `unknown` 及原因；不得填入导入时间。UTC 和原 IANA 时区、时钟误差同时保留。接收可能早于设备采集时钟，此偏差保留用于诊断。
- 单调时间只能在相同设备、相同 boot 内比较。跨 boot 排序回到带误差的 UTC，不能伪造先后关系。
- 新增可选信息允许旧客户端忽略；控制语义、必需字段、类型、枚举删除及 schema 主版本变更必须显式升级。未知 schema_version 拒绝。
- JSON Schema 校验结构和格式；时段起止等跨字段语义由各语言共同的验证规则补充，测试集同时验证两层。业务 payload 的 schema 由生产模块拥有。

`ContextContributor` 提供受 grant/epoch/source 范围约束的候选上下文，返回修订与来源，不自行扩大范围。`LifecycleParticipant` 接收全局操作 ID、目标来源、动作和新 epoch，以幂等方式执行并返回残留数量/完成状态。OPS 装配参与者；业务模块无需相互导入回调实现。

公共错误使用稳定 code、可翻译 message_key、retryable 和 trace_id，日志不默认包含业务正文。NotAuthorized / StaleEpoch 均不得自动换用更宽授权。

2026-11-14 增量：`PortableObject/PortablePage` 为数据迁移端口；`LifecycleParticipant::export` 默认 Unsupported，不改变已有事件消息。闭合 PortableKind 只含业务数据，不含配置/凭据/授权/声纹向量。模块按选择来源和当前访问门序列化其公开 DTO，LIF 统一处理文件、hash、逐项结果和隔离导入。ING/MEM 已有真实端口回归；未实现的参与者不得自报 export=true。格式与职责见[导出与备份](../lifecycle/export-backup.md)。

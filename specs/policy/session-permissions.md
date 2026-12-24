# 会话执行权限

POL-005：实现位于 `session_permissions.rs`。三档为 `request_approval`（请求批准）、`auto_approve`（帮我批准）、`full_access`（完全访问）。请求批准仅自动放行已获准范围读取；帮我批准再放行用户选定工作空间的新建文件；完全访问自动批准范围内已声明能力。实际来源/记忆/网络许可、后端控制能力和文件身份由 Core 独立验证。

每次请求需 Core 绑定精确资源、调用 ID、工具名、参数 SHA 和影响类型。预览/批准票据最多 128，60 秒过期，单次消费，绑定会话、策略/删除代际、权限修订和完整意图。参数改变、票据重放、撤权、模式变更、过期与时钟倒退均拒绝。最终执行前重新检查实际基础权限；模型不能在请求中放入批准字段。

POL-006新增[原生后端能力绑定](backend-control-binding.md)：创建会话时固定CoreMediated或Unavailable，后续布尔标志不能升级后端能力；没有Core工具回调的适配器不能发放票据或切换执行档位。原生端口消费者同步迁移，JSON Schema不变。

POL-006的Core执行门已通过实际Pi/配置模型、原生文件/进程及默认Codex只读入口验证，见[冻结证据](../../evals/modules/POL/evidence-progress/shared-execution/metrics.json)。当前Codex适配器无工具回调，执行三档保持不可用；不依靠提示词宣称执行受控。完整工具目录和全部批准/会话交互仍分别由AGT-003与UIW-011继续，当前范围不代表整套Agent或MVP验收。

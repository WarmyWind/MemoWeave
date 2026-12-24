# TSK 阶段核验、完成标准与本地提醒（v1）

TSK-004增量；迁移3只拥有`tsk_outcome_operations`与`tsk_reminder_plans`，既有迁移不修改。TaskRecord增量字段均有旧记录缺省值：stage_evidence、reminder_generation、snoozed_until。TaskRepository通过`with_outcomes`注入UND当前读取端口和Core当前epochs，不接受外部/模型WorkEventRecord作为完成证明。

## 阶段与整项完成

`apply_outcome`输入原任务修订、UND事件ID、绑定证据、StageOnly/EntireTask范围和epochs；Core的TaskOutcomeGate核对确实属于该任务/对象与对应全部要求。范围不能由模型自定。每次操作及提交最后门禁都会读取当前UND事件，项目必须一致，源修订与绑定证据必须有效。

Reported/Observed不能直接使任务完成；强来源的阶段可以记录。已保存初稿而整项标准未满足时，Pending/InProgress进入AwaitingAcceptance，outcome_known仍false；人工暂停/等待/终态不因新初稿自动改变。只有EntireTask、指定完成标准被对应证据覆盖、依赖均已确认满足，才进入Completed。未指定完成标准不自动补成“文件存在即完成”。终态须显式重开。

| 完成标准 | 最低支持 |
| --- | --- |
| DraftReady | DocumentReadBack，明确覆盖该初稿任务 |
| NewFileSaved | FileBytesMatch/DocumentReadBack，覆盖该新文件任务 |
| UserConfirmedDelivery | 用户明确交付确认或更强的DeliveryReceipt |
| VerifiedDelivery | DeliveryReceipt |
| VerifiedAcceptance | AcceptanceReceipt |
| Unspecified | 无自动完成推断；等待明确标准或用户显式标记 |

UND公共DTO新增verification_scope，并纳入版本2指纹；版本1历史仍按原指纹读取，具体scope保持空，不静默升级正文核验。提供方/消费者变更见[outcome-consumer](outcome-consumer.md)。任务读取时重新核对已用事件的阶段/级别/具体scope，不能长期沿用已失效角色或回执。现有严格来源策略会在依赖源失效时拒读该投影；跨模块失效/清理仍待LIF/Core整合。

新增用户命令SetCompletionStandard、MarkCompleted、Snooze仍使用原有TaskUserGate和UserCorrection精确确认，不能由模型调用授予自己用户身份。显式MarkCompleted只覆盖当前绑定任务；改为不同完成标准会把旧Completed送回待验收。重复设同一标准不重开。用户标准受保护，新增要求不默认满足。

同operation重投返回原回执；同事件以新operation重投不再增加任务修订。只有真实新阶段进入历史，STO回执/outbox只存ID/状态，未复制正文。RunOnly操作/阶段只存本模块有界内存，结束清除。

## 提醒与稍后处理

ReminderService使用Core虚拟/实际时钟、当前epochs及通知许可门禁。业务键为(task_id, reminder_generation, kind, time_slot)，作用域独立。真正期限变化或显式稍后处理增加generation；重复设置相同解析期限不新增generation。改期使旧未领取计划取消，旧PendingReminder在发送前也因当前任务/范围/epochs不一致被拒绝。

只知日期时在配置的本地提醒时刻排程，MVP测试偏好为09:00；这不是推测的截止时间。UI必须标明“今日到期，未指定具体时刻”。日期提醒只在该本地日补送；精确时刻与显式Snooze允许5分钟补送窗，过窗不回放。月份/范围/未知日不编造提醒。历史迟到资料的过期提醒保持静默，任务仍可在待办视图显示；提醒不把“缺少完成记录”改成“确认未完成”。Snooze结束后恢复原期限计划，不永久压住后续到期提醒。

领取先以SQLCipher事务/内存CAS写Claimed，再返回不可Deserialize的PendingReminder。多个服务实例的持久化幂等重放不会重复发出领取令牌；十次重启/重投最多一次。已有Claimed/Shown/Unknown不因重启或重新授权自动重送。尚未领取的Scheduled可在当前新权限下重新登记，但旧令牌epochs不能复活。

Core用serialized_notice进行最后源/版本/权限检查，再交给原生通知适配器。acknowledge的Shown仅表示可信适配器接受了展示，不证明用户已读；无回执/展示失败保留不确定、不自动重复。测试使用受控展示回执，真实Windows/Android通知展示尚待UI/Core卡，不计本卡已经实现原生通知。

RunOnly计划在64运行、每运行4096项内存上限内，不写SQL；只能在对应仍存活运行中提醒。end_run须同时清理Reminder/TSK/UND及来源私有状态，正式生命周期编排仍待Root/LIF。

## 验证

9项新增测试含11组完成标准组合、同阶段十次重投、任务绑定/最后撤权、暂停不覆盖、人工完成/改标准；真实EXE DOCX保存和回读证明经受保护登记、ING片段、UND事件推进至Task AwaitingAcceptance，未对外交付、未调用新模型。另有改期取消、十次服务重建/重传、两个并发实例只领取一次、精确时刻/失败回执、显式Snooze与过期恢复、重新授权不复活旧令牌、一个月前发生而当日才导入的资料、R1零SQL。均为受控逻辑/真实存储测试，不是自然语言质量或原生通知端到端成绩。

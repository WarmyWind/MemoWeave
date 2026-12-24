# UND 工作事件与贡献增量契约

实现UND-005；新增迁移2 `und_work_events`，不修改已有片段/工作线迁移。工作事件是原观察/回执的投影，`adds_independent_support=false`，不会因模型摘要、重复提取或检索再增加一份独立支持。

UND 迁移 6 从已有事件回填反向关系和引用来源的查找键。索引在原加密库内维护，事件插入、替换或删除时由同一事务刷新。索引返回候选 ID，使用前仍从 UND 读取事件并核对当前权限、关联方向及证据。临时范围沿用内存事件集合。

## 端口与信任

`OutcomeStore::adopt(OutcomeCommand)`接受待核对提案，Core必须提供`OutcomeGate`和`OutcomeAuthority`。后者从原生观察、当前人物/对象绑定、用户动作或EXE真实回执登记返回不可Deserialize的`OutcomeFacts`；不能从模型JSON的origin/verified/actor字段自行建立。Core绑定logical_action到原始逻辑动作，负责ING跨设备关联水位、native事件来源、准确对象版本及个人参与范围。正式Core装配尚待完成。

每次写入、重投、读取和最终序列化都复核当前门禁、原证据修订、片段归属、项目/人物/产物目录及可信事实。对象标题不能代替准确版本；有前后差异仍须Core确认属于同一对象和真实用户输入。身份不明保持actor空，不默认设备所有人。ToolReceipt来源必须是AgentArtifact，UserConfirmation必须是UserCorrection，屏幕事件必须是Screen；资料中自称“工具回执”不能转换通道。

WorkEventRecord与ArtifactReceipt等DTO可以反序列化，不能因此获得可信性。后续TSK/RET通过OutcomeStore的当前读取端口取事件，不能直接接受网络或模型传来的记录作为完成证明。RegisteredReceipt来自Core受保护登记，必须绑定当前输入证据及具体核验范围；当前EXE只证明新文件保存/内容回读，不提供对外交付或验收功能。

## 阶段和贡献

| 可信观察/回执 | 输出阶段及级别 | 范围限制 |
| --- | --- | --- |
| 模型对话/资料提案 | 所述阶段，Reported | 不成为实际完成/工具验证 |
| 可见资料/输入手势 | Viewed/Editing，Observed | 不证明创作、保存或提交 |
| 已绑定对象的不同前后文本 | ContentsChanged，Observed | 只覆盖所见局部变化 |
| 点击提交/观察到失败 | SubmissionAttempted/SubmissionFailed，Observed | 不推断交付成功 |
| FileExists | ArtifactAvailable，ToolVerified | 不证明正文或作者 |
| FileBytesMatch/DocumentReadBack | SavedCopy，ToolVerified | 不推断对外发送、对方收到或整项完成 |
| 明确用户交付/验收动作 | 对应阶段，UserConfirmed | 不变成工具回执；只覆盖此动作 |
| 外部已登记Delivery/AcceptanceReceipt | Delivered/Accepted，ToolVerified | 仅为后续适配器契约，现有Codex路径未提供 |

结构化用户确认通过`stage_confirmation`绑定logical_action、actor、对象版本及this_action_only，不能把旧确认用于新对象。UI/自由对话须由Core核对用户原始意思后产生该动作，模型不能代签。

贡献另外保存participation、extent、actor及证据。查看他人成果只记ReviewedOthers；只核对两项数据为Collaborative且保留该范围；团队结果为TeamOutcome且清空个人actor；Agent/Mixed创作为AgentAssisted。仅文件回读不能授予Human SelfAuthored，只有相关的人类创作/局部修改证据才允许对应归因。模型自报贡献不覆盖这些派生结果。

## 事件链、时间和生命周期

Requirement/Action/Product/Feedback/Change关联既有同项目事件，允许缺步骤，不补造中间交付。新事件只能链接既有事件，不能建立自指或循环。发生时间取原始来源occurrence，known_at取实际收录时钟，迟到资料不变成当日行动。

相同logical_action绑定不可变业务指纹；操作/proposal重投ID不进入指纹，十次重投只一行。业务内容、对象、贡献或授权事实变动不能在原动作上静默覆盖。POL/deletion全局epoch变化本身不永久抹掉合法历史；用当前epoch和当前门禁重读来源，旧来源修订或撤权仍拒读。

LongTerm记录在UND自己的SQLCipher表；STO幂等/outbox只存事件ID/阶段。RunOnly采用64运行、每运行4096条有界内存，不写SQL，end_run清除且擦除持有的摘录/贡献说明。全模块清除、索引/导出副本生命周期仍须LIF装配。对外采用serialized_event最后再核对；投影本身不增加原始证据数量。

## 验证层级

7项模块测试包括24条显式开发真值（6类规则×4个条件标记）、5种receipt范围、用户交付/验收/失败确认、前后局部差异、有限个人协作、团队成果不个人化、同动作十次重投、迟到双时间、来源/最终门禁、R1和多种伪造反例。这些是开发者标注的逻辑测试，非独立人工评审、非自然语言抽取质量、非原生屏幕/ASR质量成绩。

另以真实EXE原子保存/独立回读的DOCX证明构造受保护登记并贯通ING→片段→UND，所得仅SavedCopy/ToolVerified/AgentAssisted；未运行或宣称实际对外发送。文件内容为虚构测试资料。完整应用接线及任务阶段消费者仍待后续卡。

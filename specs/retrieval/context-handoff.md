# 预算内上下文与执行前重检

实现为 `ContextBuilder`、内存 `ContextCache` 及MDL `LocalTokenCounter`。输入是同一问题的版本化HybridQuery、可信问题来源、当前情境读取、规则条件、原检索作用域与本次操作作用域。返回不可反序列化的ContextHandle、关键澄清或StagedRetrieval；UI/模型不能拿自制ContextPackage冒充该句柄。提供方增量见 [context-ports.md](context-ports.md)。

## 自动关联与本次范围

无事件引用的“帮我处理刚才的活”可从当前有效情境取得项目/任务/绑定对象后执行真实结构检索，保留原始确切证据。缺少/过期/不明确情境时只澄清所指工作，不要求先上传整理附件。当前窗口只有可见标题时仍不获得文件读取权限；既有UND近期/历史指代端口及Core原生来源注册由最终应用装配，不以模块夹具冒称真实桌面端到端完成。

`override_project(question_id,expected_revision,project)`只推进同一问题的检索版本。问题原文和ID不变，历史事件/任务/记忆归属不改；旧包和绑定其上的审批不能复用。不同项目的当前情境内容不混入显式覆盖后的包。

## 内容与预算

原生输入适配器可在 `BuildRequest.selected_inputs` 指定最多 32 个 `ContextInput`（确切 EvidenceRef 与原存储范围）。这是受检查的引用数据，不授予读取或外发权限，也不能构造 ContextHandle。检索前检查当前来源修订、范围收窄和重复项；同一问题版本不能更换选择。每个显式输入连同 ING 解析出的实际依赖作为强制完整单元加入，不依赖关键词命中。超预算时返回 StagedRetrieval；本次项目覆盖保留选择，来源关闭、撤权或修订后拒绝物化和交接。原生附件选择、转交临时域及 Agent 消费仍由 Root 另行组合。

按完整单元装配问题、当前情境、有效事实、任务、不可变工作事件、相关术语/偏好和排名证据。任务保留期限原文、未知接受状态、依赖和完成标准；事件保留actor未知、reported/observed/verified、贡献边界及具体verification_scope。时间基准明确列出业务有效点和知识截点，不将历史事实标为当前事实。

冲突组、明确要求、数字、日期、否定和规则正文不做生成式压缩。完整强制单元放不下时返回分阶段读取结果，不截掉一侧冲突或半句否定。可选资料整单元省略并标additional_material_requires_staged_retrieval；期间汇报强制转PeriodScanner，不把Top-K当全量事实。

预算为8k–12k上限。首先以有余量的UTF8序列化字节预算选完整单元，再对最终实际JSON执行固定本地Qwen GGUF词表的真实计数；输入hash、字节数、词表身份和全部父来源绑定ModelJobPermit。不存在按字数估计却标Exact的路径。当前Codex后端未提供已验证的预检tokenizer，交接显式使用ConservativeByteBound，实际本地词表计量由句柄另取；两者分别记录，不冒称同一编码。协议包装/输出额度由MDL/EXE另预留。

分词使用固定llama.cpp b12320 `llama-tokenize`，只载词表，stdin原字节、禁转义、禁特殊token解析、无BOS，不生成模型内容。源码依据为[固定版本tokenize.cpp](https://github.com/ggml-org/llama.cpp/blob/b12320/tools/tokenize/tokenize.cpp)。独立manifest共享已校验GGUF的本地硬链接，保留许可；没有新下载/远程推理。Native进程在既有Models AppContainer/Job内执行，无网络能力，无用户数据路径参数。6组真实Unicode/数字/否定/特殊token/换行计量、撤权和取消拒绝已单独执行；不是Codex tokenizer精确值或模型质量分数。

## 作用域与偏好

原来源保持stored_scope，包与model job声明operation_scope，只允许相等或LongTerm→同一次RunOnly收窄。不会把R1输入用于LTM操作或另一个R1。语义索引范围、问题原存储范围和模型本次用途分别传递，查询历史向量时问题embedding job仍保持R1。出口必须通过Core内部来源映射及POL逐项复核，不凭包的RunOnly标签改写历史存储范围。

R1临时规则和获准历史规则可共同参与，最具体且有效的术语优先，明确本次解释优先于历史解释；相同优先级含义矛盾时澄清。长期偏好必须同时匹配项目/人物/受众/任务类型，查询email不混入工作报告偏好。R1新规则不推进LTM水位，故暂不复用R1查询缓存；所有R1交接状态仍只在有界内存中，end_run移除并清理正文缓冲。

## 失效与消费者

LTM缓存查找绑定问题版本、记忆水位、策略/删除epoch及前台代次；最多64个包、128个活跃问题。已交接句柄逐步验证问题版本、当前期限/前台、原来源许可与修订、MEM目标head/知识关闭、TSK当前修订和阶段、规则head及情境版本。只缓存被选单元，省略的大段原文不随缓存残留。无关原始采集推进水位会使下一查询重建，不自动停止所有在途运行；所选依赖变化立即使旧句柄失效。

真实EXE ExecutionRuntime已通过强制RunGate消费该句柄和实际序列化内容：正常包可prepare，篡改同ID内容被拒；准备后删除唯一事实依据，start被拒且后端分发0。测试dispatcher为受控不发送替身，证明的是实际运行时的接线/拒绝行为；没有把它计作新Codex调用。完整原生采集→应用→出口/Codex→文件仍由后续Core/UI/OPS系统组合验证。

显式as-known历史模式只使用有知识时间的MEM/TSK/UND记录；当前FTS/语义投影缺少解析获知时间时产生historical_unversioned_text_omitted缺口，避免混入后来校订的原文。普通未限定知识截点的回顾仍可使用今天允许读取的资料。物理清理和最终系统级C0由LIF/OPS装配。

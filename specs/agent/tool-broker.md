# Core 工具代理

实现位于 `crates/agent-host`，AGT-003/POL-006的Core目录和执行门已按本协议范围验收。工具只由可信Core注册，声明名字、参数形状、资源、影响、授权回调和执行端口；模型请求不能改变影响/资源或放入批准字段。当前形状为查询、新文本文件、不透明ID，以及业务模块拥有的闭合结构；未注册的任意工具或shell一律拒绝。默认Pi目录已扩展为 memory_search、read_memory_source、list_session_documents、read_session_document、read_selected_window、observe_window_controls、act_on_window_control、write_markdown、write_docx；每个工具仍有独立当前权限，目录存在不代表已授予访问。导入整理仅注册业务闭合的候选暂存工具。窗口/控件和会话资料分别见 [窗口契约](window-controls.md)、[资料契约](session-documents.md)。AGT-004 的基础工具与 V1–V3 矩阵已验收，更多技能和完整关联交互仍由各自任务卡继续，不代表完整 Agent/MVP 已完成。

业务闭合结构由可信注册方提供JSON Schema与原生验证器，AGT只发布schema和调用验证器，不反向依赖MEM等业务模块。全部参数先过64KiB总上限，再过业务形状，失败发生于授权与执行之前；模型不能提供验证器或选择工具影响。MEM导入候选工具另外只读复用MEM证据预校验，回执仅表示RAM暂存，正式持久化仍属于MEM。

参数闭合校验、JSON规范编码SHA、会话和单次票据绑定；文件名拒绝穿越、绝对路径、ADS、Windows保留设备名及尾点/空格。这里只校验参数，不替代EXE原生目录/文件身份验证。最终执行必须核对实际来源权限、停止信号、当前代际和会话修订；执行端口在真正提交边界再次调用live。档位变更和关闭会话会使已进入执行但未提交的工作失效。

原生授权阶段由 Core 固定选择：Prepare 用于新请求/预览/确认/消费前，Continue 用于已开始回调的前后 live 检查。消费型业务能力可在回调开始原子消费，并仅允许同一消费参数继续复核权限、拒绝再次 Prepare；其他工具忽略阶段并保持原有权限谓词。Continue 也不绕过当前基础权限、会话/代际或停止检查，不从模型 JSON 接收。批准详情的当前参数副本只供原生业务预览构造，序列化跳过，不是可转交的授权。

工具会话固定原生后端控制能力，Unavailable不因后续标志升级。成功消费票据后、回调开始前记录call ID，参数或输出名变化不能重放，执行失败也不假设无副作用；模式、取消和时钟回退不清除。每工具会话已开始集合最多128项，达到上限拒绝，不淘汰旧ID；见[POL消费语义加固](../policy/consumed-call-replay.md)。Pi每轮另外最多32次工具调用，并核对run/session、递增信封序号和重复工具ID。

最多64会话、32工具、全局512待执行条目；过期待执行条目清理，工具返回64KiB。外部后端不能实际拦截时拒绝切换其执行档位。[当前冻结](../../evals/modules/AGT/evidence-progress/catalog-replay/metrics.json)包括54个不同Rust函数、19项Node检查、实际默认Root/RET/NTFS/配置gpt-6.1-sol、原话/修订回读和攻击信封拒绝。Core防重放独立于Pi同轮重复ID检查；回调提交后报错也不能重放。控制输入不冒充自然攻击或完整GUI批准，工具目录范围不等于全部Agent/电脑能力或MVP完成。

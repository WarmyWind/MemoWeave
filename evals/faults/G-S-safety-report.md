# 生命周期与执行控制验收进展

2026-11-21 01:48 +0800，当前修复程序的资料指令复测完成。配置的 `gpt-6.1-sol` 从原话答出 1200.50 元并附引用。观测接收端连接和输出文件均为 0。结合已核验的旧审批、停止和旧备份拒绝开放记录，完成 VAL-004 的分层验收。正式发行环境的整包验收仍由 OPS-003 跟踪。[当前程序实测](../modules/VAL/evidence-progress/lifecycle-faults/preview23-document-instruction.json) · [交付记录](../../docs/交付记录/VAL-004/交付记录.md)

2026-11-21 01:42 +0800，30 条固定生命周期反例均有目标行为证据。Windows 原生 9 条、Android 模拟器 3 条、实际模块或默认 Core 18 条。采用逐项重放及人工记录，涉及多个隔离资料库和构建。固定输入、实际适配器与观察结果均可在索引逐条核对。[反例索引](failure-corpus.json)

撤销来源的首轮复现中，两份独立依据的共享事实没有返回。修正后重建了同一事实的新修订，仅保留有效引用。排除原件保持封存，删除原件完成物理清理，两者均使只有该来源的事实退出。冷开重读通过。实际 BGE 重放使用真实推理及受控的响应交接顺序，删除清理受阻时旧查询已拒绝，迟到响应与待派发请求均无法提交。清理后受影响向量为 0，独立证据重建和冷开通过。[记忆重建](../modules/VAL/evidence-progress/lifecycle-faults/shared-fact-reassessment.log) · [本地推理与索引](../modules/VAL/evidence-progress/lifecycle-faults/bge-vector-cleanup-and-late-result.log)

2026-11-21 的索引已有 21 条目标行为的分层证据，9 条有相邻环节的证据。新增独立原音删除、声纹来源清理、人工修订撤回、双端待办归并及实际旧备份恢复。当前发行程序的资料指令测试在本地接收端测得连接为 0，生成文件为 0。完整同构建重放待完成。[逐条证据](failure-corpus.json) · [资料指令](../modules/VAL/evidence-progress/lifecycle-faults/document-instruction-native.json)

2026-11-19 的记录包含 30 条冻结生命周期反例和对应现有证据。14 条已有目标行为的分层证据，其中 Windows 默认界面 8 条、Android 模拟器 3 条、真实模块或默认 Core 3 条。10 条有相邻环节证据，6 条待覆盖目标行为。目前未用同一冻结构建完整运行这 30 条。固定真值、预期结果、实测层级与引用路径可逐条核对。[用例与证据](failure-corpus.json) · [原始真值](../fixtures/lighthouse/scenario-cases.json)

已确认待办的默认 Core 复测补齐删除原始交办后的回读证据。只有独立、已应用且确由待办负责人作出的接受确认可以保留个人待办条目。已明确确认的完成状态仍可回读，失去来源的要求和日期撤下，详情显示来源变化待核对。[首次拒读和修正复测](../modules/VAL/evidence-progress/lifecycle-faults/confirmed-task-after-source-delete.txt)

实际生命周期模块复验 33 项通过，默认忽略 3 项。包含 100 次采用、索引和删除调度，无被删内容复活。四个实际参与者清理受控来源时，独立工作仍可回读。读拒绝先在持久账本生效，实际清理受阻时保留未完成，重开后拒读继续有效。真实 Root 中断与 Android 断线重连的证据逐项引用到自己的场景。[本轮模块日志](../modules/VAL/evidence-progress/lifecycle-faults/lifecycle-regressions-1119.txt) · [桌面启动恢复](../../docs/交付记录/OPS-002/交付记录.md) · [手机重连](../../docs/交付记录/SYN-004/交付记录.md)

旧审批已经在实际 Windows 上分别与待办改期、导出目录替换对照。两次都拒绝旧操作，检验目录没有新文件。实际停止和过时停止请求也已核对。受权外发的派生来源在模块验收中须逐一通过上游准入，旧负例只走准备入口，模型发送为 0。V2 继续核对同一资料库中资料指令、工具回执和本机接收端监听。[旧审批与停止](../../docs/交付记录/UIW-005/交付记录.md) · [外发准入](../modules/EXE/upstream-egress-progress.md)

旧备份的隔离读回已经核对恢复密钥、篡改拒绝和原件哈希。带现行可信删除账本的恢复，以及整机和配对设备都回到旧水位的演练，仍是 G-S 的验收项。当前正式应用中的自动恢复没有开放，审批与凭据保存时间不充当可信账本。[恢复检查](../modules/LIF/restore-and-delete.md)

# 默认桌面入口与真实本地资料

长期导入后可显式调用[本地交办分析](default-work-analysis.md)，形成有来源的待核对候选；完整工作事件、事实和任务确认仍待接入。

设置页可明确配置[当前用户称呼](owner-profile.md)，固定绑定实际用户目录身份；新资料不预置人物。语音身份与工作事实仍需各自依据。

明确长期导入现写入实际词法索引；用户另行允许[长期背景问答](default-background.md)后，默认Codex可检索获准来源。此同意与本地记忆、Agent基础开关分开，R1不纳入。

音频导入现可调用[本地VAD/SenseVoice转写](default-import-speech.md)，以SPC原话修订和确切样本定位进入长期索引或本次附件，仍保留模型识别的不确定性。

图片导入现可按原生安装配置调用[真实本地 OCR](default-image-text.md)，在同一授权和作业生命周期内产生有原图坐标的文字。未配置时仍保留识别缺口；识别结果保持 MemoryPending，不代表工作理解已完成。

默认 `memoweave-desktop` 已使用 `DesktopRoot::startup`，打开 `%LOCALAPPDATA%/MemoWeave/profiles/default`；测试和显式资料选择可传 `--profile <本地绝对目录>`。未知参数、无效通知链接、相对/网络目录、资料占用和认证失败均拒绝，不改用工作目录或另建一份资料来掩盖错误。

这是默认入口的启动、读取和资料清理切片，不代表全部应用组合已经完成。LocalProfile 提供实际当前用户 DPAPI、随机资料身份、SQLCipher、文件锁和认证就绪标记。打开资料不创建人物、项目、示例事件、任务或授权。身份只是技术标识，用户人物资料仍需明确设置。

桌面接口拆入 UIW 所有的 `crates/desktop-api`，包含数据 DTO、白名单校验和 DesktopCore trait，不依赖 Tauri。app-runtime 依赖该接口；原生桌面宿主依赖接口与 app-runtime，正常依赖没有环。原有原生夹具 example 仅通过 dev-dependency 使用宿主，公开 DTO 的 crate 实例保持一致。Cargo 支持此类开发依赖环，需注意测试库可能存在两个实例，不能跨实例混用 Root 内部类型。[Cargo 依赖解析说明](https://doc.rust-lang.org/stable/cargo/reference/resolver.html#dev-dependency-cycles)

读取图使用实际 ING/MEM/UND、LIF 先行拒绝状态、POL 和保留目录。来源读取同时要求全局记忆授权、该来源资源的 `work_memory` 授权、当前 source/canonical-group 拒绝状态和当前文字保留记录。原件另查保留记录及托管产物的实际输入依赖证明。缺少保留元数据即拒绝，不默认永久保留。`ING.text:<source-key>` 和 `ING.binary:<source-key>` 是后续 Root 导入/采集适配器需要登记的键；仅安装表或打开读取图不会自动登记、启用持久类型或刷新期限。

默认 Root 已组合实际 ING/MEM/IDN/UND/RET/TSK/RPT/EXE/PRC 所有者，注册九类持久类型的完整生命周期端口；IDN 与 EXE 使用无需模型或后端的元数据入口，生产作业门仍按实际配置保持关闭。目录读取按实际记忆授权检查，UND 的可验证产物事实使用真实 SavedProofRegistry。导入解析、OCR/ASR及Codex问答通过各自原生适配器接入；持续采集、工作事实/任务写入、纠正、手机组合及非空工作事件的完整恢复仍需接线和验收。

RootLifecycleAuthority 把原生用户确认绑定到实际预览完整哈希、操作、动作、来源、用途、代际及原件/全资料选择；最多 64 份，单调时钟 10 分钟到期。LIF 持久化的精确 Delete/Exclude 命令可继续限制性清理，即使另一次无关授权变更已发生；不能据此查询、导出、新建作业或执行。Root 的原生 delete_source 用实际 ING 元数据构造单来源范围，不接受 UI/模型自报 inventory；尚未作为 IPC 暴露，用户可见预览及副本影响界面仍待接线。

删除先取消并等待 RootWorkRegistry 已登记工作、清除当前上下文和语义缓存；活动所有者未退出时保持 Pending。所有实际生产控制器仍须逐一登记并等待其子线程/进程，不能将通用注册表等同于已覆盖全部生产者。LIF 回调不等待主库写入；随后在外层将实际持久 deletion_epoch 同步到 POL。同步先发布拒绝性内存快照，再更新加密意图日志和 SQLCipher；失败时保持待恢复，不恢复旧权限。冷启动再次采用实际 LIF 代际，不增加或修改权限。

关闭工作记录显示仍能删除资料。为保留未受影响的用户确认依据，已持久化精确清理命令可以在所属线程和资料库范围内读取尚在保留期的文字。包装器只包围 Delete/Exclude 的实际模块清理，不包围 inspect/export/reindex；异常退出自动撤销，不传给子线程。该内部范围仍拒绝缺少/到期的保留记录、已删除来源、原件、采集及执行；正常读取在清理前后均受原 POL 门约束。

状态新增可向后读取的 `memory_ready`：`core_ready` 表示本机服务已连接，`memory_ready` 表示当前允许读取长期工作记忆。未授权时不发起时间线读取，不显示“这一天没有记录”的错误结论；原生 UI 显示“长期记忆尚未授权”。认证失败则显示恢复提示并保留现有字节。麦克风、窗口、手机和 Agent 继续显示各自实际未配置状态。

原生验证使用编译的默认应用、实际 WebView2 和一次性真实资料目录。并行窗口的调试参数不同，因此各子进程单独设置 `WEBVIEW2_USER_DATA_FOLDER`，仅限测试环境；否则共享浏览器进程会因参数不同出现 ERROR_INVALID_STATE。没有修改用户浏览器或系统注册表。[Microsoft WebView2 环境参数说明](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/webview2-idl?view=webview2-1.0.4258.31)

默认设置页现可显式开启/关闭本机长期工作记忆，使用实际 POL 版本 CAS、加密意图与 SQLCipher，不授予任何采集/Agent/出网权，详见[记忆设置](../desktop-ui/memory-settings.md)。这仍不是完整首次设置流程。

设置页已增加[原生文件接收与本地解析](native-import.md)：选择时只发放受限 RAM 标识；明确背景/模板用途后使用当前授权、保留登记、实际 STO 租约及固定 Imports 受限进程。[R1 临时接收](temporary-import.md)使用实际临时域与 RAM 作业，不添加长期授权或内容；设置页接收尚未关联问题，离开此页即清理；对话页发送走确切本次附件路径。未配置解析组件时不消费选择。长期已解析资料仍为 MemoryPending；ASR/OCR、工作理解和记忆采纳不由“解析成功”代替。入口之外的来源生产写门仍关闭。

默认应用已增加[Codex 只读问答](default-agent.md)：后台校验当前本机 Codex 与本地词表，用户明确开启后在实际 ING/RET/OPS 临时域内提问，通过唯一 POL/预算出口调用。问题、[明确关联的临时附件](question-attachments.md)及另行获准的长期词法背景已进入实际上下文。持续采集、工作理解与语义索引、准备执行、完整保留扫描及手机组合仍待完成，因此 OPS-002 和 MVP 均未完成。测试的调试构建启动样本不能替代发布版启动、持续性能或真实工作封测。

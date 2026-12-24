# UIW-002 日历与稳定工作记录分页

UIW拥有年月浏览、选日、阅读位置和焦点。Root的`TimelineService`组合UND公开端口与当前范围/epochs；UI不读取来源表。白名单IPC新增`calendar_overview`、`timeline_changes`，并为定位结果提供不透明游标。旧时间线返回新增可选快照字段，消费者保留兼容处理。

2026-11-16默认装配增量：`NativeTimelineSource`另消费ING公开批次端口，投影真实主动导入操作，与UND逻辑业务事件合并排序/稳定分页/日历计数；不新增模型可写回执。一个批次只计一次，时间表示导入动作，资料业务时间不变。快照同时保存操作ID，第二种表示不误报新增。当前来源撤权过滤操作/来源/详情/图谱，细节和上限见[导入操作契约](../ingestion/import-activities.md)及[实测证据](../../evals/modules/ING/evidence-progress/import-activity/metrics.json)。以下早期“默认Disconnected”是原阶段说明，不能作为当前默认入口状态。

日历使用公历日期运算，不将UTC午夜直接转成本地日期。周一为每周起点；2026年11月需要六行，2024年2月包含29日。年月浏览只是预选，具体日提交才更改工作日；未来日/月/年不可提交，1900年前不提供浏览。空历史日可选，`records=0`与`coverage_known=false`分别表示没有可读工作事件和采集覆盖未知。当前Root未接实际覆盖账本，始终诚实返回覆盖未知。

热度按UND已采纳的逻辑工作动作去重，不按来源、截图、音段或重复投递计数。UIW测试中的三窗口观察、两语音观察和一个采纳工作事件均为明确编写的计数真值；验证实际ING/UND存储和查询，不代表自动跨模态理解或OCR/ASR质量。不同来源混合支持的语义判断仍属UND，而非日历计数器。

分页冻结当时可读事件ID，按发生时间和ID稳定排序，每页最多30条。游标是随机ID，绑定日期、范围、epochs和快照，10分钟失效；最多64份快照、累计20万ID、4096游标。逐页按当前来源权限重新取出，时间未知或已离开该日的记录不混入。未知发生时间单列数量。每次返回前复查范围/epochs。缓存只在进程内，未创建业务数据库迁移。

新增事件只显示提示，不自动改日、替换阅读正文或移动滚动位置。显式刷新重新建立快照，用现有可见行补偿滚动偏移；切换对话后返回保留当天滚动与选中项。每10秒复核当前快照；来源不可读的事件清除，复核出错则清除缓存列表和选中正文。全产品事件推送失效及媒体正文撤权仍由UIW-007/OPS接线；这里不声称完成即时推送。

实际原生验证入口为`cargo build -p memoweave-app-runtime --example timeline-desktop`和`evals/modules/UIW/calendar-native.cjs`。它建立独立SQLCipher/ING/UND/EXE契约资料并调用真实Root/Tauri/WebView2，顶部明确演示标记；不是生产启动器，不报告采集或Agent就绪。编写的时钟/草稿/许可仅用于该测试。默认桌面入口仍为Disconnected，生产装配由OPS完成。

Root新增宿主链接清单。依赖库的Tauri构建脚本没有给Root可执行文件附上Common Controls v6，最初实际进程以`0xc0000139`退出；为Root宿主嵌入v6依赖后重测通过。[Microsoft Common Controls清单说明](https://learn.microsoft.com/en-us/windows/win32/controls/cookbook-overview)、[MSVC MANIFESTDEPENDENCY](https://learn.microsoft.com/en-us/cpp/build/reference/manifestdependency-specify-manifest-dependencies?view=msvc-170)（2026-11-14读取）。不修改系统DLL或全局设置。

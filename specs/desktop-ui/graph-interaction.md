# 图谱交互与验收边界

`MemoryGraphPane`只消费当前Root公开图谱/邻域/详情端口；显示、筛选、缩放、焦点和相机状态由UIW拥有，不读数据库。`GraphSurface`同时提供画布和语义节点列表，分享当前可见节点、选中状态和正式来源阅读器。每种视图只保留一个节点tab停靠点；画布方向键按位置移动，列表上下移动，Home/End到边界，Enter核对依据，Alt方向键平移。列表用具名ul/li/button暴露类型、名称、可用性、关系数及时间；不会只把SVG交给读屏。

有界布局按节点ID/类型/标题与边端点缓存，未变的定时复核不重排相机。背景拖动使用pointer capture并阻止默认文本选择。`hidden`面板必须保持display:none；图谱可用高度扣除标题、测试标识和固定状态栏，帮助与计数不能被底栏遮挡。撤权、错误、空图和过期异步响应不回填旧节点或来源详情。事件返回继续沿用既有日期、选择和时间线滚动保存。

默认桌面始终装配真实Local Root。`UiContract`是明确的界面契约模式，仅供独立`graph-contract` example：页面持续展示“明确编写的节点，未连接真实工作资料、采集或模型”，不打开profile、启动采集/模型或提供工作工具。它不是默认Root的回退分支。宿主只在example链接中加入Windows Common Controls v6清单，不扩大生产IPC能力。

300节点/600边规模输入明确编写，使用相同生产React组件和实际Tauri/WebView2/Windows UIA；其通过不能证明300条真实资料或业务关系质量。实际资料往返另用正式Root、SQLCipher/POL/ING/MEM及公开原件：AISHELL-4音频复用已冻结的真实ASR结果，不重新声明推理质量；人物关联使用明确的原生用户核对，不推断说话人；34个导入动作时间为模拟，33份文字仅控制非零滚动。生产者准入是编译的fixture控制，显示权限和保留检查是真实Root端口。

复现入口为`evals/modules/UIW/graph-navigation.cjs`、`graph-accessibility-native.cjs`、`graph-accessibility.ps1`和`graph-root-traversal-native.cjs`。原生进程/profile/CDP端口隔离，结束仅停止本次拥有的进程。100次切换逐次保存布局CPU、完整交互延迟、RAF间隔和GC后堆/DOM曲线；强制GC/访问性开销仍计入RAF，不把布局CPU或中位值称作稳定60fps。截图先人工复核，再由一次性记录器冻结输入/源码/二进制SHA和完整样本。证据位置见[UIW-009交付记录](../../docs/交付记录/UIW-009/交付记录.md)。

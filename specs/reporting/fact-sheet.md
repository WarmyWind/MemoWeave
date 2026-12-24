# RPT 完整期间底稿与受约束生成

指定日期入口使用 `ReportSpec::for_dates`。开始和结束为本地日历日期，结束当天计入。引擎接收次日零点作为右边界并复用项目引用过滤，知识截止点单独保留。

RPT-003 的提供方变更：RPT新增消费 ING 的公开 EvidenceResolver/SourceStore 及 POL.UseScope；不读其私有表。对应工程和计划 registry 同步。RET.PeriodScanner、UND.OutcomeStore 接口保持不变。EXE只消费既有 ReportAST，不新增 RPT→EXE 生产依赖。

新增 `EvidenceSheet` 使用 UND 的不可变事件ID，不给事件伪造 RevisionRef。旧 FactSheet 保留兼容。ReportEngine接受必须由Core提供的即时权限门，扫描全部候选、逐页收集缺口，结束及每次生成再次读取事件/来源。业务发生时间为半开区间，知识截点独立；未知发生时间、跨边界区间、迟录、未覆盖设备各自披露。枚举完整只代表捕获ID集合读尽，不代表整个工作期间完整记录。

本接口生成截至完整期间末的事件报告，`business_as_of`不得早于period.end；要报告期间中的某个业务时点，须先明确缩短period.end，不能传入矛盾的时点然后静默忽略。knowledge_as_of允许更早，表示当时已知资料。

当 `business_as_of` 晚于期间结束，补充同一工作线或同一工作对象的明确期外记录。两段扫描必须观察到相同内存水位，并使用相同知识截点。期外进展单列且不进入期间计数及个人交付统计。跨界时间区间进入缺口，不用于确认期外进展。

每条事实保留工作线/对象、贡献范围、阶段、证据级别、原始引文和独立可用性。正文使用受控事实句；Reported只表述“记录提及”，UserConfirmed标明当事人确认。仅对应DeliveryReceipt/AcceptanceReceipt支持工具核验交付/验收；保存文件不升级为交付。音频/图像入口只在相应原件仍Available时展示，保留文字可以继续支持文字报告。

`ReportPlan`只选择和排列完整事实ID。外部/本地Agent可返回此结构，Core核验无未知、重复、缺失ID后确定性生成；自由陈述不得沿用核验标识。`ReportClaim`核验要求精确匹配底稿生成的事实句及完整来源集合，不以“提供了一个sourceID”冒充语义核验。全量事实超过AST容量显式返回Incomplete，调用方须分卷；无静默Top-K。

数字统计只提供带原始操作数的“条记录”计数；不把记录条数叫完成事项，不汇总任意引文中的预算/收益。生成结果包含底稿hash、每条Claim与计算轨迹。模型自由润色、编辑版本管理、完整期间采集覆盖核验分别由Core/RPT-004/系统门禁接线，本卡不宣称已完成。

# G-B 记忆质量验证

2026-11-21 完成首版工作站的独立质量对账。三项目期间报告、原音到期回查、跨语言检索、方法复用和语音字段分别保留各自分母。跨日声纹清晰样本覆盖 78／110，未达到 80% 目标，同日异录次按首版口径已通过。后续优化沿用冻结数据和阈值。[总指标](metrics.json) · [首版交付](../../docs/交付记录/VAL-003/交付记录.md)

## 期间事实

固定三项目与 30 天的业务样本覆盖期内、迟录、阶段、贡献、撤回、仅本次和独立项目选择。12 份闭合定义的报告分别对照事先编写的应纳入事件集合。报告由实际 RPT 规则生成，SQLCipher 以及 ING、UND、RET 的来源授权和截点均生效。12 个事件集合完全一致。逐条核对 255 条陈述，覆盖率 100%，证据绑定 100%，虚构个人完成 0。分母以各份报告的事件集合与实际陈述为准。[事实输入](../fixtures/lighthouse/work-events.json)、[报告请求](../fixtures/lighthouse/report-specs.json)、[逐报告结果](../modules/VAL/evidence-progress/report-memory-quality/fact-replay.json)

## 保留与检索

RPT 实际原件到期专项从旧报告失效开始，重新列出剩余转写，金额 1200.50 元仍带文字依据，原音和图像句柄为 0。进一步删除来源后，带此转写的最新底稿也失效。[报告回归](../modules/VAL/evidence-progress/report-memory-quality/report-tests.log)

默认 Windows 另使用固定 FLEURS 录音进行七天到期仿真，实际删除音频加密原件并保留同一 ASR 修订。新会话的 `gpt-6.1-sol` 用 17.034 秒完成搜索和读取，返回 2007 年及唯一真实转写引用。原话的识别偏差继续原样保留，用户可区分模型回答与原始转写。原音回放句柄 0。[新会话到期对照](../modules/VAL/evidence-progress/report-memory-quality/retained-audio-agent.json)

默认桌面配置的 `gpt-6.1-sol` 复查预算时，实际先搜索、再读取原件，选中的版本金额为 200.00 元。原生设置批次 11 项通过。30 次在途快照读取的 P95 为 213.75 毫秒。[配置模型实测](../modules/MDL/evidence-progress/codex-settings-recheck/current-desktop.json)

## 其他分母与当前状态

实际交办分析的明确交办与否定对照各 1 例，候选分别为 1 和 0，真实日期和来源可核对。身份跨日总体覆盖为 151/294，清晰子集为 78/110，低于 80% 目标。两类结果各用独立分母。声学识别使用固定本地组件，生成与问答质量使用已配置模型。30 自然日实地观察另按 VAL-005 计算。现有结果是质量门禁的分项证据。[交办实测](../modules/OPS/evidence-progress/configured-work-analysis/root.json)、[身份留出集](../modules/IDN/evidence/frozen-review/metrics.json)、[对应任务卡](../../docs/任务卡/VAL/VAL-003.md)、[指标汇总](metrics.json)

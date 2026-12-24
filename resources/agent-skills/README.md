# 织记内置处理方法

此目录保存织记私有的七个原创技能说明，许可见 LICENSE.txt。外部项目的固定出处与许可见[调研记录](../../specs/agent/skill-research.json)。

| 技能 | 当前能力 | 主要限制 |
| --- | --- | --- |
| memory-review | 原生范围检索和可核对原文 | 记忆未获准、未知版本或未读内容不能补写 |
| document-check | 会话文档/转写/OCR 分页核对 | 不假定本人说话，不把截图当全文或工作完成 |
| file-draft | 新建 Markdown，可选简单 DOCX | 不支持覆盖、任意路径、复杂 Office 编辑或发送 |
| work-brief | 获准资料形成工作说明或初稿 | 未确认事实标缺口，只有要求保存才写文件 |
| browser-check | 已选可见窗口核对及原生受限控件 | 缺窗口/控件权限时停止，不安装任意浏览器 CLI |
| work-report | 明确的成稿请求、期间项目范围与事实底稿 | 草稿、核验和导出按原生状态显示 |
| workspace-control | 对话中的待办、采集、设置及来源纠正 | 操作范围与回执由原生 Core 确认 |

修改原创说明后用 `tools/build/pack-agent-skills.py` 生成 bundle.json/整体 SHA；经审阅和原生重新构建才发布。运行时仅安装已固定哈希包，模型没有安装工具，说明也不能授予权限。完整契约见 [skills.md](../../specs/agent/skills.md)。

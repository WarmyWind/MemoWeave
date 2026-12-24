# RPT-004 持久版本依赖增量

2026-11-14：RPT 增加 STO 公开 ModuleWriter/ReadView/迁移依赖，拥有 rpt_documents/rpt_operations；正文、底稿与导出元数据由同一所属模块保存。EXE 已依赖 RPT 渲染，不新增 RPT→EXE 反向生产依赖；Root 将 EXE 独立回读结果通过不可反序列化的 ReportOutputReadback 传入。现有模型及事件消息不改变。LIF 继续通过 FND 端口处理 RPT，不读取 RPT 私有表。消费者验证随 RPT-004 交付记录归档；实现中不表示全局持久类型已放行。

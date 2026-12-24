# 当前导入作业与原始采集信息

SourceRecord 的 epochs 是采集时的来源快照，不是下一次解析作业的当前权限。重新授权或其他生命周期操作提高代际后，不改写旧来源的采集时间、用途、自然键或采集 epochs，也不通过复制 SourceRecord 再接受来伪造新来源。

`BoundImportJob` 由可信 Root 构造，包含真实输入来源修订/内容摘要、当前 job ID、独立 processing_epochs、解析器身份及实时授权门，没有 Deserialize 入口。原生解析协议、结果核对和本地 OCR 使用作业 epochs，来源快照保留原采集 epochs。旧解析 API 保持原行为；不能将新代际结果经旧 API 绕过绑定提交。

发布时再次核对作业、解析器、输入修订、字节摘要、用途及实际当前授权，在 SourceStore 原子表示写入的最终门内复核。ING 写入命令登记实际作业 epochs，返回的来源和历史采集字段保持原值。导入用途路由以当前 request gate 验证当前权限，不要求其 epochs 等于来源采集 epochs；旧的 PreparedImport 仍因 gate 或来源修订变化失效。

Root `bind_import_job` 只组合长期导入：核对专用 kind、解析器身份、原始字节摘要、输入修订以及包含当前 epochs 的 scope_fingerprint，调用 STO `JobRuntime::permits` 检查真实持久租约。该只读接口比较数据库中的完整 JobSpec、令牌、所属 boot、尝试次数及实际续期后的截止时间，并在读取前后检查当前资格；不信任外部带来的 Lease 字段，不写入新水位。仅修改旧租约 epochs/指纹不能将其刷新为新授权。

Root 必须把 gate 接到当前 POL/LIF/作业取消与来源权限。绑定不代替实际授权、不标记任务或记忆已理解。解析/解码/OCR 完成后的来源仍是 MemoryPending；只有后续 UND/MEM/TSK 必需消费者真正提交后才可签发 ProcessingReceipt。SQLCipher 中的作业成功回执也不能替代该语义处理证明。

Root 统一 schema 已登记 STO 作业迁移 2；这不启动后台解析或采集。R1 继续使用本次 RAM 作业控制器和先撤权/取消/等待后 end_run 的组合，本长期租约绑定入口拒绝 R1，不把临时来源写入持久作业队列。正式桌面的导入入口、完整重新解析/生命周期调度与统一任务收尾仍待接线。

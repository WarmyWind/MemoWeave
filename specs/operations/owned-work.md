# Root 后台作业的取消与等待

RootWorkRegistry 是实际组合图的作业所有者，容量1–1024，由 Root 配置。每份工作持有不可反序列化的 WorkPermit；注册前、原生执行前及返回结果前检查实际 gate，取消信号传给原生客户端及其最终提交 gate。长久作业的 gate 仍须绑定真实 STO lease、来源修订/hash、POL 与用途，登记器不代替这些证明，也不向 UI 或模型开放 permit 构造。

全局失效保守地停止全部已登记工作，先置取消标记并阻止新登记，再等待真实 execute 闭包返回。超过 Root 配置的等待期限（单次最多5秒）只返回 Pending，保持新工作被阻止；真正退出后可重试。取消一个 R1 run 先记录本进程关闭标记，只取消该 run 的工作并等待；旧 run 不能重新登记，独立长久工作继续运行。持久 R1 截止、崩溃补偿和跨启动关闭状态仍由 LIF TemporaryScopeRegistry 管理。

闭包必须等待它启动的所有原生子进程和本地线程结束后才能返回；不能将任务转交给未登记的线程后先返回。普通退出和 Rust unwind 都释放所属活动条目，结果在实际 gate 失效后不返回。STO 的 cancel_requested/cancelled 是单独的持久状态：Root 控制器先请求对应真实 job 取消，原生客户端结束后再 acknowledge_cancel，不能用登记器为空代替数据库回执。当前消费者验证了这条序列，尚未将全部采集/模型/Agent 控制器装进默认 Root。

## Imports 真实退出竞态及修复

旧 ImportWorkerClient 的 Drop 只 kill/wait broker。实际进程句柄测试发现：broker 已退出时，Job Object 关闭触发的沙箱 worker 终止还可能未完成。因此旧 C0 测试中“再等最多2秒确认 worker 退出”，不能证明解析调用返回时已经等待所有子进程。

现由固定、hash校验的 Imports broker 在转发任何沙箱输出之前，发出唯一首条 import_host_ready 控制记录。它通过 DuplicateHandle 将自身实际持有的 worker 进程句柄以 SYNCHRONIZE 权限、不可继承的方式复制进 Core。Core 只在首条可信 host 记录接纳该句柄，并核对 broker 身份和后续 worker ready 的 PID；PID 仍只作观测，不用于取得终止能力。沙箱 worker 无法先行转发伪造 host 记录，也拿不到 Core 中的句柄。句柄只用于等待并最终关闭，不进入业务 DTO、数据库或可迁移导出。[DuplicateHandle](https://learn.microsoft.com/en-us/windows/win32/api/handleapi/nf-handleapi-duplicatehandle)、[Windows 进程访问权](https://learn.microsoft.com/en-us/windows/win32/procthread/process-security-and-access-rights)

Core 清理顺序为：断开结果接收器使有界 send 解阻，终止并等待自有 broker，通过自有等待句柄等待真实 worker，再 join 输入/输出线程。失败启动路径也由 Imports 专用 Process.close 等待其实际子进程；不修改共享模型沙箱实现。若等待实际退出耗时较长，Root 的并行等待调用保持 Pending，不能把 kill 请求当成清理完成。

解析数据协议仍为版本1，运行包额外要求 host_control_version=1，更新固定 manifest 和解析器身份；旧作业不能刷新为新身份。原生 DLL、包版本、PDFium V8/XFA 禁用设置及文档限额保持原要求。此改动只证明 Imports 的这一等待链；其他模型/采集/Agent 的进程、Root 自身异常退出后的监督和全模块取消装配仍须独立验证。

测试使用20轮同一实际资料库的公开工作文档，在 worker ready 后暂停观察、取消真实 lease、恢复执行并等待；每轮在等待返回的当时用已取得的进程句柄做零毫秒状态检查，确认 broker/worker 都已退出，数据库 job 为 Cancelled，来源没有新修订。额外记录句柄数量，并用无解析器的20份独立 SQLCipher 测试资料做控制。后者出现资源增长，原因尚未定位；不能将同一资料库上的稳定性外推成任意资料反复开关无资源问题。

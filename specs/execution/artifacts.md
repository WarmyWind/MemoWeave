# EXE 原子新文件与内容核验（v1）

本接口是EXE-001契约的增量实现，不修改既有迁移1；新增迁移2拥有`exe_artifacts`。支持边界为本机已验证的Windows 11 build26200、固定本地NTFS卷。UNC、设备路径、网络卷、重解析目录、覆盖原件不在支持范围。正式应用目录选择、POL/来源门禁和生命周期由Core装配；本模块测试完成不代表应用已装配。

## 能力与信任

Core用`BoundOutputRoot::register(Resource, picker_path)`登记不可反序列化的目录能力，资源通道必须是OutputDirectory。模型只给受限ReportAst，不给文件路径、文件名、原生命令或“成功回执”。Core生成动作UUID与文件名（显示stem、动作UUID、扩展名）。`ArtifactStore::save`检查运行、上下文包、格式与资源绑定，调用方必须提供当前scope/来源/epochs/取消的live门禁。正式路径使用`ExecutionRuntime::save_artifact`，宿主保存算作active，停止确认须等文件操作退出。

`VerifiedArtifact`私有构造、无Deserialize，只能来自真实保存或重试后的真实重新读取。可序列化`ArtifactReceipt`仅是展示/账本数据，不能反序列化为可信能力。证明仅覆盖“新副本确实保存且内容回读一致”，不证明业务事实正确、用户本人完成、已经发送、对方接收或任务完成。Core向UND传递时仍应登记可信来源及核验范围。

## 文件系统步骤

1. 将显式驱动器根映射为卷GUID，按分量从卷根打开目录；每层拒绝reparse属性，持有真实句柄，不允许目录删除/更名。中间祖先还拒绝写共享；最后输出目录允许子文件写入。
2. 最后目录的子文件用`NtCreateFile`相对目录句柄打开，名称只允许单一叶子、`OBJ_DONT_REPARSE`、`FILE_OPEN_REPARSE_POINT`及非目录；不重新解析父路径。新建必须FILE_CREATE；不截断、不覆盖。每次核对句柄实际卷/文件ID和规范路径。最后目录即使发生属性变化，子文件也不通过其路径重定向。
3. 临时文件独占写/删除，允许独立读；DELETE_ON_CLOSE从创建即启用。最多8MiB，64KiB分块并逐块检查live，FlushFileBuffers后用另一句柄回读，核对字节/SHA/UTF-8和DOCX结构。
4. 持久化staged意图、真实fileID及预期hash后，在既有目录句柄内用NtSetInformationFile相对更名，ReplaceIfExists为false。更名成功后才清除DELETE_ON_CLOSE；清除前进程死亡由内核清理，无明文暂存残留。清除后可能已有完整用户副本，依账本重新读取确认，不推测回滚。
5. 更名后再次打开读取并验证；保存verified状态和对外返回前再检查live。磁盘已保存但权限/元数据提交失败时不返回可信成功，保留Unknown供核对。

早期曾探测CreateFile3 + FILE_FLAG_DISALLOW_PATH_REDIRECTS，本机返回ERROR_BAD_ARGUMENTS(160)，因此没有把符号存在当成该能力可用。最终生产路径采用上述句柄相对操作。Rust windows-sys WDK绑定与本机SDK结构一致；支持其他Windows/文件系统需另跑真实适配器验证。

## 幂等、恢复与临时模式

不可变键为run/action/format，指纹绑定完整请求/AST/根文件身份。同键不同内容或范围拒绝；同键相同内容必须重新读取同一个fileID/hash，不产生第二份文件。已有文件被修改、删除、占用、替换时拒绝证明且不重写；明确再生成使用新动作UUID。

LongTerm账本仅存身份/动作/格式/文件名/hash/状态等元数据，不存AST/正文/原始上下文。Pending无可信fileID不能恢复成功；Staged/Unknown只有最终文件真实存在、身份一致、内容验证通过且当前门禁有效，才可恢复Verified，不再次运行Agent或再次创建文件。实际子进程退出75分别验证更名前临时文件消失，以及更名后只读恢复。

RunOnly账本只在有界内存中，不增SQL memory_seq；end_run清除重投状态。用户明确保存的新副本属于用户输出，结束临时运行不会删该副本。LIF尚需接全模块运行结束、派生状态清理；不得声称已实现整机遗忘/外部副本删除。

运行中的格式由首次核验成功的动作绑定。该动作重复提交只独立回读原文件。运行仍在进行或部分成功时，新动作也必须使用尚未核验成功的格式。最后一个格式完成前重读此前格式，先前 Markdown 被移除时，后续 DOCX 成功后仍为 Partial。取消旗标先限制新步骤，宿主仍在运行时维持 Stopping 和未确认。宿主退出后可确认停止，已保存文件可能保留。

某格式可能已经写入且尚未取得可信结果时，活动运行保留原动作 ID。存在已核验格式时界面可报告部分结果，否则报告 Unknown。用另一动作保存同格式会被拒绝。使用原动作进入既有文件账本和回读流程。原子更名明确发生重名冲突时，可按新确认提交该缺失格式。旧运行冷启动后保持只读观察，继续以实际回执核对。

## 证据

模块测试覆盖真实中文/emoji、目录锁、junction、设备/ADS/保留名、禁止覆盖、损坏/缺失回读、16处门禁切换、R1、两格式状态、宿主取消和真实进程死亡。14份材料包含12份报告开发夹具与2份已记录真实Codex AST，28文件/280次保存与重读，另经python-docx/hashlib/zipfile独立验证。它们不代表新一轮模型调用、自然工作事实正确率或大库/长期性能门禁。

主要依据：[CreateFileW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew)、[OBJECT_ATTRIBUTES](https://learn.microsoft.com/en-us/windows/win32/api/ntdef/ns-ntdef-_object_attributes)、[NtCreateFile](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/nf-ntifs-ntcreatefile)、[NtSetInformationFile](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/nf-ntifs-ntsetinformationfile)、[FILE_RENAME_INFO](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_rename_info)、[FileDispositionInformationEx](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntddk/ns-ntddk-_file_disposition_information_ex)。实际行为以上述本机测试为准。
桌面工作汇报可在原生文件夹选择后调用 `ArtifactStore::save_report_revision`。账本按报告、正文修订、格式重用同一保存动作，用正文、可用依据和实际目录身份重建该动作的校验输入。已证实没有替换既有目标的名称冲突可以明确选择另一个目录。结果未知时只能按原目录读回对应文件。RPT 从独立文件读回接收版号和字节托管回执。该保存动作属于本机渲染交付，模型调用与外部发送无需参与。

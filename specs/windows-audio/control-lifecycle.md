# C0原生停止与会话门（WAC-003实施中）

## 输入释放与重新选择

原生线程在 WASAPI Start 前配置分片缓冲。Start 后的处理失败统一经过关闭步骤，释放 `IAudioCaptureClient` 和 `IAudioClient` 后记录 UTC。正常停止或 Windows 明确报告设备、资源、音频服务失效时，线程退出后发布停采回执。其他 Stop 错误保持待确认。无法打开的流报告不可用，且没有停采回执。[Windows 失效恢复](https://learn.microsoft.com/en-us/windows/win32/coreaudio/recovering-from-an-invalid-device-error) · [IAudioClient::Stop](https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudioclient-stop)

回执包含 `stream_id`、`stopped_at`、最后采集与最后提交分片序号及释放结果。暂停、撤权或输入故障前尚未提交的尾段记为 `stop_boundary`，仅记录已测帧区间。设备或进程丢失时，从最后已知帧之后记录无终点的 `input_lost`。没有帧位置时保留不可用状态，避免补写时长或样本。控制回执与已入队片段的本机处理各自确认。

确认释放及收尾后，用户可明确选择新的设备或进程。Root 核对当前授权，创建新的 `StreamId` 和权限资源，撤销原输入的感知授权，保留满足现有权限和期限的历史记忆。普通暂停仍可在同一资源上申请恢复，已失效的输入要求重新选择。

WAC 提供方的原生观察新增可选 `stop_receipt`。OPS 组合根消费该观察，通过 `C-UIW-v1` 向设置页的 `AudioCaptureState.stop_receipt` 和统一暂停的 `CaptureControlEndpoint.audio_stop_receipt` 投影同一回执。旧状态可以省略该字段，界面只在取得回执时显示实际时间和序号。IPC 请求、冻结 `C-WAC-v1` 音频信封和已存资料兼容，无需迁移。[验收范围与复验方法](../../evals/modules/WAC/control-receipts.md)

## 2026-11-18 默认Root暂停/恢复增量（运行验收待完成）

`pause_audio_input(input)`向当前CaptureLifecycle提交Paused，不撤销授权，也不取消已缓存片段的本机处理。停采ACK和ASR收尾分别观察；恢复须等待实际输入关闭及本轮收尾退出。`resume_audio_input(input, expected_policy)`仅使用Root保留的原设备/进程描述及原资源，复核当前政策版本和仍有效的感知/记忆权限，建立新StreamId与递增控制版本；不新建授权，不回退到其他设备。过期UI选择不能变成任意设备重选。

已缓存音频处理门独立检查当前记忆权限、资源Persist权限、Root世代和持续停止标记；不再把采集暂停/会话门当作已缓存处理的权限。紧急停止、撤权及Root失效仍关闭处理，已入场记录也检查同一停止标记。普通暂停不是停止全部。

本轮全目标严格Clippy与TypeScript通过，默认Root真实运行尚未通过系统提交内存限制；新增路径没有因此计为WAC-003整卡通过。

CaptureLifecycle不把点击当观察。Active回执只在NativeAudioStream已经open/start后产生；Pause/Stop先同步关闭本地permit和stop原子位，poll观察采集线程完成真实WASAPI Stop后，才有Paused/Stopped回执。回执版本绑定controller boot/source/version，旧版本和重放拒绝。最后captured sequence、submitted sequence、end frame及真实停止UTC独立记录，原生停止不join SQL/模型worker；缓存片段不冒充新的停后采集。重开/路由切换使用新的StreamId，且重新核对当前Root gate。

PumpMonitor把真正音频包当heartbeat；静音标志或当前包最大幅度≤0.0001仍为健康Silent，不因没有语音误判失联。≥15秒无包为Stalled；设备HRESULT/目标进程实际退出为Unavailable，源不能自动回退到默认麦克风/全系统混音。较早真实测试发现无声PCM没有WASAPI SILENT标志，已经修正健康判断；实际子进程退出20ms暴露，不是静音误报。

SessionGuard 使用隐藏的顶层窗口注册当前会话的 WTS 通知，并接收系统电源广播。锁定、断开、退出和休眠关闭采集门。注册初始化、解锁、重连和唤醒回读本机 WTS 会话信息，要求会话处于活动且解锁状态。采集前另行核对当前输入桌面是否为 Default。解锁通知先到达时，采集仍等到桌面实际就绪。会话状态和代际一起更新，旧流失效，重开需要显式操作和当前授权。退出关闭采集门并注销窗口。[会话查询](https://learn.microsoft.com/en-us/windows/win32/api/wtsapi32/nf-wtsapi32-wtsquerysessioninformationw) · [会话状态字段](https://learn.microsoft.com/en-us/windows/win32/api/wtsapi32/ns-wtsapi32-wtsinfoex_level1_w) · [窗口消息广播](https://learn.microsoft.com/en-us/windows/win32/winmsg/window-features#message-only-windows)

实测：20轮实际原生自有静音进程捕获，暂停10/撤权10，无停采ACK后新序号，20个新流；含20ms稳定性等待最大32.6ms。真实自有子进程终止→Unavailable20ms；注册的WTS窗口通过10轮自有消息注入关闭真实采集、错误session不影响、注入unlock不重开，最大约25.5ms（含20ms稳定性）。注入事件是控制契约验证，**不是实际Windows锁屏**。尚未触发用户主机会话真实lock/unlock、物理耳机拔插/新设备矩阵，因此WAC-003整卡未验收；不得把这些数据代入“真实锁屏/耳机测试全部通过”。

新增逐次输入桌面门：`signals.allowed()`除WTS/power状态外，每次都调用真实`OpenInputDesktop`核对Default，不假定所有安全/私有桌面切换都会发WTS锁屏事件。实际自建private desktop切换3轮、WTS generation不变，仍关闭真实WASAPI；恢复Default不自动重开，含20ms稳定性最大约20.5ms。测试结束已恢复原桌面；不是WinLogon锁屏或解锁测试。API依据：[SwitchDesktop](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-switchdesktop)、[CreateDesktopW](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-createdesktopw)（2026-11-14）。

依据：[WM_WTSSESSION_CHANGE](https://learn.microsoft.com/en-us/windows/win32/termserv/wm-wtssession-change)、[WTSRegisterSessionNotification](https://learn.microsoft.com/en-us/windows/win32/api/wtsapi32/nf-wtsapi32-wtsregistersessionnotification)、[IAudioCaptureClient::GetBuffer](https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudiocaptureclient-getbuffer)。实际参数和行为以本机Windows11 build26200及固定SDK/探针为准。

# AND-001 前台收音与手机状态

Android应用采用Compose/Kotlin，minSdk31、target/compileSdk35，AGP8.7.3/Gradle8.9/JDK17/Kotlin2.1.0。模块公开消费FND/SPC/SYN的生成/共享Kotlin端口，不包含SQLCipher主库、主机密钥或权威业务记忆。手机私有分片由AND独立拥有。

缺少麦克风或可见通知权限时，工作台和收音设置显示「设置收音权限」。系统授权结果、返回 Activity、点击通知和进程重建只刷新权限与状态。用户在可见 Activity 点击「开始收音」或「继续收音」时，应用复核系统权限、缓存与当前电脑控制，随后生成进程内单次启动 grant。授权页返回后需要这次独立点击。CaptureService 不导出，采用 START_NOT_STICKY，启动与持续收音都核对麦克风许可和可见通知。状态通知渠道关闭时，权限入口转到该渠道的系统设置。[Android 运行时权限](https://developer.android.com/training/permissions/requesting) · [Android 通知权限](https://developer.android.com/develop/ui/compose/notifications/notification-permission)

AudioRecord以16kHz单声道PCM16读取，通知仅含通用状态与暂停/停止，不含转录、人物或项目。锁屏publicVersion不显示业务正文。AudioRecord系统静音标志与能量分别报告：输入被系统silence为不可用；低能量仅称环境安静/质量未知，不能称完整录音或权限正常。每次read检查当前授权/通知，更新心跳、采样数和路由；实际读错误停止收音并解释。

暂停或停止先终止读循环和 AudioRecord，再撤前台通知。恢复继续使用可见按钮。持久 `was-running` 标记异常中断，重建时先解释上一次中断。同进程 Activity 旋转时保持活跃服务的状态。

三级计数独立，当前未接缓存/同步时全部0；音频read、发送成功都不推进主机存储/整理。加密分片、Opus/VAD及客户端回执在AND-002/003接入。首版不在手机执行业务推理。

用户明确指定MVP先用模拟器，真机后接：因此本轮冻结API35 Google APIs x86_64模拟器；物理麦克风、两类厂商机型、蓝牙/来电、电池/OEM边界保留为真机待验证，不冒充通过。模拟器宿主麦克风与摄像头关闭，AudioRecord真实API读到的安静输入不作自然语音质量成绩；公开音频后续走独立、明确标记的测试导入路径。

官方依据：[Android14+前台服务类型及麦克风限制](https://developer.android.com/develop/background-work/services/fgs/service-types#microphone)、[Compose编译器插件](https://developer.android.com/develop/ui/compose/setup-compose-dependencies-and-compiler)、[AGP8.7兼容范围](https://developer.android.com/build/releases/agp-8-7-0-release-notes)。

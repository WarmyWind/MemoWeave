# WAC 原生采集边界（实施中）

用户明确选择的麦克风端点、完整混音端点、固定进程创建时间的进程树是三个不同路由。CaptureGate由组合根提供，在打开前、开始前、每次原生缓冲复制前后核对当前许可；采集线程不持有模型、主库密钥或私有业务查询。启动默认没有任何获准路由。

整机端点回环包含该端点所有声音，工作窗口/应用授权不能自动转成完整混音。只支持进程树范围时，使用Win32 ActivateAudioInterfaceAsync + INCLUDE_TARGET_PROCESS_TREE；固定进程句柄/创建时间、每包核对进程仍存活，不能凭PID数字跨进程复用许可。进程树仍不等于单个窗口/浏览器标签，UI必须按实际范围说明。

共享WASAPI保留原采样率/声道/位深、device-frame position与100ns QPC时间；SILENT不解引用空buffer，TIMESTAMP_ERROR降低时间可靠性，DATA_DISCONTINUITY保留缺口。读取后必ReleaseBuffer，PCM使用有界包/清零RAII，解析不在输入回调等待。后续WAC-002负责16k映射、有界跨包缓冲、异步ING；WAC-003负责锁屏/路由/实际停采确认；目前这些尚未验收。

异步激活的PROPVARIANT借用参数blob，不把Arc分配交给其自动CoTaskMemFree析构；完成处理器保持参数存活，包括超时路径。接口与COM线程归属由原生采集线程管理。端点错误分别返回缺设备、占用/独占、隐私权限、设备失效、格式不支持和激活超时；安静本身不当成故障。

本机探针只播放已锁定公开WAV，进程回环只选该播放器；麦克风测试明确使用已静音的Steam虚拟输入并恢复其原静音状态，不保存自然环境录音。未验证真实耳机/物理插拔、受保护内容、自然远场或Windows全局隐私开关，不把虚拟输入的全零结果说成自然语音识别质量。完整10分钟三配置矩阵已完成；进程轨0间断，虚拟麦克风分别341/225次间断，均保留原生标志。WAC-002继续处理精确缺口与有界缓冲。

官方依据（2026-11-14查阅）：[进程回环示例与范围](https://learn.microsoft.com/en-us/samples/microsoft/windows-classic-samples/applicationloopbackaudio-sample/)、[端点回环的共享模式及范围](https://learn.microsoft.com/en-us/windows/win32/coreaudio/loopback-recording)、[GetBuffer位置、静音和间断标志](https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudiocaptureclient-getbuffer)。实际能力以本机探针结果为准。

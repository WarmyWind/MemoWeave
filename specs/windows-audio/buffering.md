# 连续分轨、采样与背压

每个原生打开动作分配新 `StreamId`。麦克风和进程／端点回环分别绑定会话、授权和来源。原生无声块以 10 秒为目标。有音量的块可在满 5 秒并累计 1 秒安静数据后结束，最长 15 秒。WASAPI 的静音标志或全通道峰值不高于 0.001 只提供切块提示。每份原音仍进入本机 SPC 的 VAD，音量提示不判定谁在发言及是否存在交办。

单块最多 16 MiB。共享 reservation 同时覆盖当前块、队列和处理中的原轨浮点数，总量同时受 30 秒与 64 MiB 限制，队列两个槽。采集只尝试非阻塞入队，存储、重采样和模型各自在独立线程运行。发现设备或 QPC 位置跳跃仍按实际缺口结束旧块。缓冲上限涵盖原轨 PCM，重采样、WAV 编码及 ING 临时副本另有单块上限。原生停止回执与后续作业收尾分别核查。

本机进程回环实际每包device_position均为0，不能用于排序。ProcessTree显式使用首包QPC为原点，100ns QPC差换算native rate四舍五入得到timeline frame，允许吸收至多1帧量化抖动；原device_position首尾原样保留，basis=QpcRelativeRoundedFrames。麦克风/整端点使用真实device frame。QPC异常不能用墙钟或零值补造精确发生时刻：保留timestamp_errors，发生时间Unknown(UnreliableClock)。缺口按本时间轴半开帧区间给出；只有discontinuity标志而无位置证据时，end=None，不伪造丢失长度。

原声道samples以IEEE-float32 WAV保存，native rate/声道/原位深、帧/QPC和boot/单调锚完整保留。PCM16/24数值转换精确，PCM32会量化到float32，不能称为位级PCM32原轨归档；当前真实进程探针使用PCM16。`mwav`合法RIFF扩展chunk承载有界结构元数据，与同一加密raw blob共授权/过期/删除；不是提前发布空Transcript。独立libsndfile读回验证播放器波形和格式。模型单声道取声道算术均值，Rubato5.0.1 sinc重采样到16k（延迟/尾部修剪），半开绝对帧映射floor(end*16000/rate)-floor(start*16000/rate)，避免分块边界多算一帧。算法有固定版本，左右相消是算术平均的已知限制，不冒充保留立体方向信息。

每块为独立ING SourceRef；local evidence定位从该块16k归一化PCM的0开始，model_global_start_sample仅供连续流/覆盖排序，不能直接作块内EvidenceLocator。ING后台解码与SPC均使用16k归一化视图。原轨仅Received时ASR仍Pending，SourceStore成功才有来源回执；RunOnly只在RAM，不得将它包装为跨设备Stored ACK。大模型Agent绝不参与采集时间或来源回执判断。

真实背压与脉冲误差门：样本数符合半开映射；脉冲峰值相对预期≤3个16k样本；12kHz下采样到16k的混叠衰减>40dB；原轨预算≤30秒/64MiB，明确记录超限区间。每次运行记录二进制和源码SHA、公开播放器来源、设备/系统版本、实际墙钟及可独立解码WAV；raw只在ignored .local，不归档git。

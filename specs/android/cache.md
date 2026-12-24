# AND-002 本地VAD、Opus与加密缓存

Android使用固定Silero发布图SHA256 `9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6`，CPU ONNXRuntime Android1.24.3、1个推理线程，16kHz/512点和独立h/c状态。启动验证图hash；缺模型明确不可用，禁止云回退。`prepare-android-models.py`从已核对本地模型复制到ignored打包目录，含许可与manifest。不能从源码checkout无权重就宣称收音整理可用。

分段直接复用SPC的Kotlin Segmenter（门限、0.64秒静音、最长核心和0.16秒垫片）；原始样本坐标与核心语音坐标分别保存。系统silenced帧保持原始坐标、清空VAD状态并标记缺口，不压缩时间；片段覆盖缺口则quality=source_unavailable。524288点固定PCM环、单编码工作线程、最多2个等待任务；拥塞停止/解释，不无限堆积或覆盖旧数据。

实际MediaCodec Opus编码24kbps，MediaMuxer Ogg。可seek的临时inode在编码前即unlink，进程死亡由内核关闭，不留下有名称的明文音频；手机缓存只有AEAD文件。编解码引入的延迟不更改原始input/core坐标；解码时保持16k原始时间基，不能将编码垫片视为独立语音。

本机AndroidKeyStore生成非导出AES256/GCM密钥，AAD绑定不可复用UUID。一个加密文件同时包含版本化manifest和Opus字节，保存顺序为：校验→AEAD→.new写入/fsync→同目录原子rename→目录fsync→认证读回；只有最后一步成功才显示手机已保存。原文件SHA、流/设备/boot/序列、原时区与捕获UTC、单调开始时刻、input/core范围、模型版本和quality均绑定在AEAD内。不含权威任务、人物或项目结论。

启动先恢复/验证缓存，不恢复麦克风。孤立.new可清理；损坏的已提交文件拒绝读/确认，不静默替换。默认容量512MiB且保留4MiB文件系统余量；不足就停止/提示，不覆盖唯一未获主机存储ACK的音频。计数为本机原子提交文件，不等于电脑保存/整理回执。临时用途的到期/离线控制由AND-003/LIF继续接线，不将加密误作无限保留许可。

测试使用8份已锁定AISHELL/FLEURS公开录音及4个明确受控变体，共12例，原始日期未知；Android采样重放日期是仿真。实际Android与PC ONNX概率逐帧比较、Opus独立MediaExtractor/MediaCodec解码及Keystore加密读回，另有真实流式VAD→Opus→cache集成。编码中与manifest提交前分别实际kill应用进程，另一个PID恢复检查未提交音频没有saved回执、没有有内容的明文临时文件。模拟器成绩不替代手机功耗或自然远场质量。

依据：[ONNX Runtime Android](https://onnxruntime.ai/docs/tutorials/mobile/)、[Android Opus/Ogg支持](https://developer.android.com/reference/android/media/MediaMuxer)、[Keystore密钥规格](https://developer.android.com/reference/android/security/keystore/KeyGenParameterSpec)。

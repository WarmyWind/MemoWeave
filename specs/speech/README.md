# C-SPC-v1

SPC处理获准音频的分段、转写与修订，持久化通过ING表示版本完成。它不读其他模块的业务表，不授予身份、任务完成或模型出网权限。生产装配只注册MDL的本地AppContainer算子；接口替身仅用于确定性契约测试。

## 分段

16 kHz单声道，Silero模型帧512样本。FrameAssembler将任意PCM块拼成完整帧，最后一帧补零但保留valid_samples；非有限值、跳帧和结束后续写均拒绝。Segmenter接收带原始样本坐标的概率帧，模型状态由模型适配器持有，边界算法不持有音频正文。参数与13组独立边界真值见[segment-fixtures.json](segment-fixtures.json)。

开始阈值0.5、持续阈值0.35；640 ms静音自然结束。目标到15秒时遇到160 ms停顿即可切开；连续语音在474624个核心样本强制切开，前后各160 ms垫片后总输入不超过30秒。少于250 ms的有效语音保留并标记too_short；不会伪装成可靠交办。强制切分延续迟滞状态，避免边界后低于开始阈值的连续人声消失。

core_start/core_end唯一拥有语音，input_start/input_end是上下文范围，可能重叠。输出等到尾垫片已到达；结束时按实际样本数裁剪。SenseVoice只提供输入块时间，ASR因此只识别核心PCM；垫片用于VAD、声纹和邻句语境，不能作为第二份新交办输入。没有词级对齐时不以字符串去重冒充精确的语音边界。

Kotlin算法位于[kotlin/Segmenter.kt](kotlin/Segmenter.kt)，Android通过源码集引用；它与Rust使用同一份样本，容差0采样点。此核对验证边界算法，不代表Android麦克风或本地VAD适配器已经完成。

## 本地转写能力

SenseVoiceSmall候选支持zh/en/ja/ko/yue；当前算子固定4 CPU线程、ITN关闭。输出时间是送入的音频块边界；language与calibrated confidence在当前运行时不可得，均保留None。请求热词或字级对齐返回Unsupported，不调用后端，也不把候选纠词混进原始识别。

SpeechRecognizer将结果身份、输入修订、epochs、用途、音频时间范围再次核对；模型失败返回Pending，原始来源和处理水位保持待处理。此路径没有云端候选或收费回退。真实隔离和网络限制见MDL-002，SPC不以布尔配置替代操作系统隔离。

## 稳定语句与版本

初建utterance_id是来源设备/流/序号及原始核心音频范围的SHA-256。校订请求必须携带该ID；文字或时间范围变化均保留ID和TranscriptSegment序号。TranscriptDocument以SPC.transcript扩展随ING版本原子保存，未创建SPC私有业务表。

每次修订保存原始识别/邻句校订/用户校订的来源、提案和有效文字、样本范围、模型身份、是否应用及冲突。用户校订须有当前可解读的UserCorrection精确文字证据；确认后的整句及时间范围受保护。后来的模型旧解释可留下冲突修订，但有效值和用户确认状态不变。当前使用整句确认，后续UI若引入逐字段确认，需要扩展此版本结构。

同operation_id与相同输入回放不增加修订，返回change=None；同ID不同输入拒绝。实际模型请求还绑定PCM/范围/选项/模型/输入修订的指纹，供作业回放跳过重复推理。新操作必须CAS到当前ING修订。UtteranceChange明确creates_utterance、text_changed和time_changed，下游按utterance_id更新，不能把source.parsed的每个新版本当成新交办。

ContextReviser通过本地结构化生成端口，最多使用4条当前获准的邻句证据；输入和输出均受限，模型只能返回目标text。修订保存完整context_evidence，外部来源同时登记到ING表示扩展的依赖；提交前及读取时重检，撤销邻句后不能从校订正文或sidecar泄漏已复制内容。同来源历史邻句保留定位但不自依赖整个当前修订，避免修订环。校订产物仍为模型解释，日期/人名/否定词的实际质量必须继续评测；final表示处理稳定，不表示事实已由工具验证。

## 生命周期

ING扩展绑定Transcript可用性和人工校订来源依赖。排除/删除校订来源后，衍生文字和扩展读取一并拒绝，不回退到旧转录。原音过期与转录保留独立；新的模型转写提交要求原音当前可用，人工校订要求转录当前可用。RunOnly的正文与扩展仅在ING内存，结束随来源删除。

每次新提交还必须通过OPS注入的SpeechCommitGate（operation_id绑定作业租约和POL代际），不能只看来源今天重新获准。ING的物理历史清理、跨模块生命周期编排、全局查询水位和持续感知队列装配属于后续LIF/OPS卡，不能以本模块版本测试宣称系统删除或完整感知已验收。

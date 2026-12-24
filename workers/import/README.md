# ING 受限导入运行时

Core先加密接收原字节，随后由`ImportWorkerClient`监督独立Imports AppContainer解析。请求只含字节、固定格式枚举和来源/修订/作业/scope/epochs，不接收路径、命令或下载地址。Imports与Models使用不同SID；Job限制子进程数和内存，关闭broker即终止worker。每次启动核对冻结运行时文件，PDFium发行包必须无V8/XFA。依赖安装使用`requirements.txt`的版本和哈希；实际本机冻结记录见`specs/ingestion/import-runtime.json`。

支持UTF-8 TXT/MD、基本DOCX正文和简单表格、文字PDF、WAV/MP3/FLAC/Ogg Opus、PNG/JPEG。具体上限见`specs/ingestion/format-limits.json`。DOCX不解包落盘，不执行宏，不解析外部实体；外链、页眉脚注、复杂单元格等以gap标记。PDF空白/扫描页保持未解析，不假造OCR全文。图片经受限解码确认尺寸后，调用既有本地OCR适配器，保留编码图像坐标、EXIF方向、文字框、置信分和模型身份；方向不被暗中改写。OCR失败保留明确失败/待重试状态，无云端或VLM隐式回退。

音频固定解码为16kHz单声道f32，每30秒一段内存IPC，最长2小时；原始容器仍为同一个Source，解码结果不持久缓存。`decode_import_audio_segment`按原来源/表示修订的精确采样范围取段，供ASR、播放、声纹登记使用，单次取段最长30秒。解码、OCR与最终表示提交都要求Core注入当前作业和权限门；取消及撤权在运行中重检并关闭进程。只有使用当前许可的后续ASR修订才使音频文本可用，解码本身不代表已转录或已理解。

`ImportBatch`按项记录成功、部分成功、失败及尝试次数。只将失败项改为待重试；修复后字节改变必须接收新来源，保留替换关系。成功兄弟项不重跑、不换来源或修订。序列化检查点只包含状态和来源元数据，需由应用加密持久化；它不授予权限或租约。业务去重/事件合并属于ING-003/005，不能把这里的重试幂等当语义去重。

实际验证：`evals/fixtures/build_imports.py`构建27项真实公开资料衍生/明确合成的格式与恶意文件；`evals/modules/ING/matrix.py`走Rust→AppContainer→SQLCipher→精确锚点。另有`sandbox.py`实际系统资源拒绝、`hostile_formats.py`实际监听端点及越界文件canary。原始公开录音/截图和仿真日期分开记录；已安装中文字体只用于ignored本地夹具，不在源码中分发。冻结文件含PyAV/FFmpeg与PDFium各自上游许可信息，最终发行打包须按对应发行卡收集实际随包的许可证，不以项目自身许可证覆盖第三方组件。

# Windows 原生模型安装路径兼容修复

PRC真实验证发现，传入`canonicalize()`得到的`\\?\D:\...`项目路径时，Python字节broker可启动，但其派生的llama原生程序/工作目录组合退出失败。保持同一公开请求、同一AppContainer和模型，独立诊断中仅模型路径加前缀仍成功；broker自身路径也加前缀则稳定返回`native_inference_failed`。没有据此推断模型权重损坏。

`config_for_install`在Windows将规范化的盘符路径及UNC路径转换为同一安装位置的普通绝对拼写，保留Unicode；不改写GLOBALROOT/设备路径，不做有损字符串转换。Root仍决定安装根，业务输入不能选择程序或模型。驱动器、UNC和中文路径有契约回归，规范化Root上的真实Qwen端口已重测成功。没有改变模型/预处理文件或身份，既有CAM++/ASR特征空间不会因错误消息修复而换代。

LocalProvider的拒绝信息增加封闭的操作器错误分类：schema_validation/invalid_output_schema/operator_value/operator_timeout/operator_memory/operator_unspecified。只映射固定异常类名，不转发原生异常文本或模型/来源正文。诊断脚本仅允许本次公开原生操作探针，临时详细文本留ignored `.local`，不进入产品日志。

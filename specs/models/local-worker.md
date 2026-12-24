# 本地模型工作进程 C-MDL-v1

装配层固定解释器、broker、安装包目录、模型目录与manifest；来源内容不能选择文件、URL、命令、模型或启动参数。Rust `LocalProvider`启动时核对权重/许可证hash及模型身份，复用同一算子进程，支持显式卸载。调用接收`InferenceRequest`，原样绑定来源、输入修订、epoch和用途，返回结构合法但**未经业务采纳**的`InferenceResult`。

## 进程边界

- 父broker为受信安装代码；它没有主库连接、密钥、用户凭据或代理环境。它只中转有界JSON，使用固定本地runtime。
- Python模型worker及原生llama-completion在Windows AppContainer内运行，网络能力数为0。模型/依赖/程序目录只赋予本安装包SID读执行权限，不赋予应用profile或工作目录访问。系统公共文件及容器自身存储仍属于Windows默认可用资源，不能宣称整个文件系统完全不可读。
- Job Object限制内存和活跃进程数，设置kill-on-close。进程启动先挂起，装入Job后再运行。无法建立沙箱则关闭相应能力；不回退到非受限模型进程。
- 默认CPUworker上限1900MiB；探索性本地结构化生成上限6144MiB。联合常驻/峰值和闲置卸载由MDL-004/OPS继续验证，不能相加后宣称整机仍小于2GiB。
- 只继承stdin/stdout/stderr句柄。额外子进程被Job拒绝；实际文件/网络/内存负例见MDL-002交付记录。

## 字节协议与取消

输入单行JSON上限8MiB，输出2MiB；阶段消息为progress/ready，终态为result/error/fatal。每次调用有最长600秒配置上限，Core使用更短期限。网关每20ms检查取消、当前来源资格和期限，失败则终止broker并由Job关闭模型进程。队列提交仍必须执行自己的当前资格与租约guard。

原生生成所需的“文件”参数指向带包SID与当前用户ACL的随机Windows内核管道；没有落地明文prompt/schema文件。宿主与AppContainer的LOCAL管道名称映射已实测。禁用对话/交互模式，采用simple I/O避免中文编码转换。输出通过Schema校验；格式修复次数为0。业务模块继续核对确切证据、否定、时间、人物、项目、人工确认和CAS。

部署候选manifest位于[deployed-candidates](deployed-candidates/)。`freeze-worker-preprocessing.py`把实际worker/broker代码hash写入预处理身份；修改实现后必须重新绑定并复测。它们尚未通过MDL-004联合质量与资源冻结。

依据：[微软AppContainer实现](https://learn.microsoft.com/en-us/windows/win32/secauthz/implementing-an-appcontainer)、[微软IPC约束](https://learn.microsoft.com/en-us/windows/apps/develop/communication/interprocess-communication)、[固定llama.cpp参数实现](https://github.com/ggml-org/llama.cpp/blob/dcbff2166/common/arg.cpp)。

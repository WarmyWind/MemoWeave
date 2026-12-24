# 本地推理的作业绑定

`LocalProvider`是固定模型的可复用低层传输，通用`infer`本身不携带业务取消标志。OPS给SPC/SCR/IDN/UND等业务端口注入`JobBoundLocalProvider`，后者仍实现同一个ModelProvider接口，转而调用`infer_checked`，在等待模型锁、启动、发送、接收及返回时检查取消和当前资格。禁止在生产装配中把无作业绑定的低层`infer`直接当作已受C0控制的业务服务。

`ModelJobPermit`固定作业ID、处理epochs、scope及所有输入来源/修订；跨来源校订必须包括邻句，不能只登记目标。permit只是数据，构造仍要求Core的`ModelJobGate`验证作业租约、POL boot/generation/代际、每一来源的当前许可/可用性/版本、用途和截止时间；模型不能自行创建许可。请求只能命中固定输入、作业、处理epochs和scope。Worker能力、模型身份、schema和输出校验仍由原本地适配器完成。

来源捕获时的epochs与新处理作业的epochs分开：已保留且当前重新获准的来源可被新作业读取，业务请求调用`request_epochs(job,captured_epochs)`取得该作业不可变的处理stamp，不改写来源原始捕获信息。SPC转录/校订、SCR文字和IDN的VAD/嵌入已经使用此端口。结果与请求处理stamp比较；它不因来源重新授权而更新旧作业。RunOnly和LongTerm不会在此适配器中被互相转换，混合临时上下文的收窄读取仍需Core的专门用途处理，不能靠改scope冒充完成。

资格撤销或显式取消一经观察，该适配器进入单向terminal状态。重新授权不会复活它；新作业创建新绑定并可复用底层模型实例。真实BGE本地算子已经通过业务trait取消并重新启动；撤权/来源代际/请求越界另有受控传输故障测试。通用接口的低层启动测试不代替OPS的完整设备控制和所有业务输入撤权测试。

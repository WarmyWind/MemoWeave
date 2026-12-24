# RET 的本地向量边界

实际推理由MDL固定AppContainer算子执行：`workers/inference/host/worker.py`的embedding分支、固定BGE small zh v1.5 ONNX/Tokenizer。RET通过ModelProvider业务端口调用，正式Root必须使用JobBoundLocalProvider，不启动另一个不受限Python推理进程。本目录没有重复加载模型的第二套服务。

RET的分块器/结果核对位于`crates/retrieval/src/semantic.rs`。记录准确Unicode字符范围；初始480 scalar、40重叠，依据真实token_counts及截断告警判断。任何被截断批次的向量全部丢弃；至多7级缩小重试，每次仍覆盖整个原始范围，不截掉尾部。未知告警或最终仍超长则拒绝本次索引。查询由MDL固定前缀处理，多块查询做归一化均值；这些约定随chunker/vector-space版本绑定。

模型/权重转换/预处理/tokenizer身份来自MDL manifest，512维有限单位向量才能入库。更换模型使用新代次逐文档重建，完整计数/源修订集合核对后原子切换；旧新空间不混排。资料正文与权限仍属于ING/POL，向量不成为事实真源或独立证据。

实际中文资料与十万向量性能分开验证，见`evals/modules/RET/semantic_public.py`及`crates/retrieval/tests/cases/semantic_scale.rs`。前者真实BGE和30份CC-BY-4.0中文运维文档，后者为合成单位向量/4来源的存储与过滤压力，不能称为十万真实语义推理或十万独立来源验收。

# RET 语义索引、完整代次与精确召回

实现RET-003，增量迁移2拥有ret_generations、ret_generation_heads、ret_semantic_documents、ret_embeddings。模型采用本机固定BGE small zh v1.5，实际权重/转换/tokenizer/preprocessing hash见MDL候选manifest。VectorSpace也绑定chunker ID，维度512、上限512 token，provider身份必须一致，不以同为512维推断空间兼容。

## 输入与分块

GenerationPlan由Root对当前目标资料版本集合计数/计算manifest SHA，GenerationGate核对当时来源/目录/水位。逐文档SemanticIndexRequest须通过Root索引门禁及SourceStore当前修订；不能由模型指定任意源、项目或旧处理代际。Root使用MDL不可复活的作业绑定provider，将同一源/修订、用途、处理epochs、取消与输入字节绑定；不注入无租约的通用LocalProvider。

单文档最多1MiB文字、4096片。切块保留Unicode scalar精确范围；480 scalar/40重叠起步，真实tokenizer报告截断就丢弃本批结果并缩小，有限7级后拒绝。全部范围并集必须覆盖输入，无静默末尾丢失。输入不要求调用方预测WordPiece长度；真实token_counts在1..512，任何未知警告、形状/身份/修订/epochs/用途不符都拒绝。512维、有限数、归一化误差范围检查后编码float32小端BLOB。模型调用期间不持业务writer锁，写入最后再次检查。

## 代次与恢复

begin登记Building；upsert逐文档原子保存metadata和所有片向量，SourceRef/修订/项目/文档键构成计划集合。相同内容重投不重算已提交文档，换operation ID不增加支持。Building不供搜索；部分重建、未知/失败结果不替换旧活跃代次。activate核对总数及排序manifest SHA、所有不同原始证据当前可读，在同一SQLCipher事务退休旧head并激活新head。任何检索只使用一个活跃代次和其对应provider；切换中的旧查询在handoff前拒绝，不混空间。

真实进程退出77验证只写入一部分时仍不可查；重启继续剩余文档，不重新embed已提交文档，再完成切换。换模型用新GenerationPlan，不在旧代次覆写其向量。来源撤权、修订或删除使后续过滤/切换失败；FTS降级由RET-004混合层显式标缺口，本模块不声称语义Top-K覆盖完整报告期间。

## 检索与权限

SemanticQuery绑定真实问题来源，其原文必须恰等于query.text；query_id对应MDL本次作业，范围/epochs当前有效。当前项目/别名由MEM目录解析，拒绝不可读项目；筛选当前获准来源与源修订后做精确余弦，返回可回读的原始EvidenceRef及文字。score仅排序，不是事实置信度。查询/序列化前后再次检查Source、项目和active head。

语义检索按引用的文字维度核对当前可用性。转写引用使用转写状态，其他文本引用使用摘录状态。有可读片段的部分文字继续使用原引用解析。接管候选库沿相同索引流程从获准文字重新生成向量。[接管后语义重建](../lifecycle/export-backup.md#重建本机语义索引)

Root的SemanticSearchGate必须绑定POL/deletion及来源限制代际，任何限制先使该查询失效；单个查询内仅复用来源元数据判定，不缓存跨查询权限。源文件可用不自动表示有Memory/Agent/Cloud许可，Root仍分别核对用途。当前SourceStore与本模块保留既有精确UseScope；历史LongTerm向RunOnly只读收窄仍须后续明确适配，不能据新R1测试宣称支持。

## 性能与派生缓存

稳定按(generation_id,row_id)分页，固定ret_embeddings_generation_row索引，项目过滤在比较前进行。初始十万向量测试P95约14.66秒，真实SQLCipher EXPLAIN发现每页临时B-tree排序；增加按游标顺序访问的索引后Streaming查询约2.45秒，保存原失败基线与前后执行计划。

单一活跃代次可缓存最多384MiB派生向量和元数据；不缓存正文或来源资格。缓存绑定generation/处理epochs，切换/限制使旧查询拒绝，后续新epochs重新装载并过滤不可读源。每个新查询仍读取当前Source metadata及MEM项目，真正命中再resolve精确原文。Root/LIF在来源限制、物理清理、profile锁定时必须调用invalidate_vector_cache并排空旧读者；它不是物理删除已完成的声明。大于缓存预算采用有界SQL分页，R1使用原有有界私有内存（4096文档/16384向量/64运行），end_run擦除本模块持有的派生数值和键。

大代次冷装载使用现有 SQLCipher 只读连接池，最多四个读者分别读取行号区间。每页核对查询和代次的有效性，合并按行号排序，保留相同证据定位的首条记录。所有读者共用同一个缓存预算，超过预算转有界分页。逻辑核较少或范围较小时保持单读。合并后再次核对有效性才发布缓存。

冷装载和热查询分别报告。本机 Release 单位向量压力测试覆盖十万条 512 维向量、4 个来源和 2 个项目，项目内比较 50,000 条，撤权后冷、热查询均比较 25,000 条，不限定项目时比较 100,000 条。另用实际 BGE 和四份公开资料片段复验十万向量检索，冷、热延迟均计入查询推理。开发机容量、冻结设备和整机并行资源分别记录。[容量报告](../../evals/modules/OPS/performance-budget.md)

## 真实质量边界

30份固定commit的Kubernetes中文运维文档，719396字节原文、591343 scalar、1357实际BGE向量；问题为逐条编写的中文操作目标。实际CPU4/AppContainer、SourceStore/SQLCipher检索并核对目标文档ID，另记录90次序列化查询时延。该开发集检验近义目标的文档定位，非独立留出/一般工作事实正确率或对问题答案逐句人工评分。源码内容仅作字节数据，无kubectl/脚本执行。

来源锁与许可：[retrieval-docs.lock.json](../../evals/fixtures/public/retrieval-docs.lock.json)，Kubernetes文档贡献者CC-BY-4.0；模型依据：[BGE发布方模型卡](https://huggingface.co/BAAI/bge-small-zh-v1.5)。查询指令仅加于问题，不加于文档；不套用通用基准成绩作为织记质量。

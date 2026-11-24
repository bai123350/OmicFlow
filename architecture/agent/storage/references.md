# 科研数据库设计的上游依据

从 Kagent 的一段研究结论出发，应当能找到对应的论文或实验产物、生成产物的那次运行，以及比较两个数值时采用的口径。以下对照使用固定版本的上游源码。项目采用其中的数据关系，实际表名和约束以[本项目设计](README.md)为准。

## FOREST 的研究运行、工具和科研实体

FOREST 的 SQLAlchemy 模型定义了真实的关系表。`task_runs` 对“项目、请求”设唯一键，存运行状态与节点修订。`tool_executions` 以外键归属某次运行。`source_papers`、`source_passages` 和 `research_claims` 区分论文、段落与结论。`goal_contract_versions` 按项目固定每一版研究目标与成功条件。[运行与工具表](https://github.com/mikamikasuki/forest/blob/afa9fc448ace11d2477e707fc150f45133d5eaca/services/api/db.py#L86-L116) · [科研实体表](https://github.com/mikamikasuki/forest/blob/afa9fc448ace11d2477e707fc150f45133d5eaca/services/api/db.py#L123-L139) · [目标版本表](https://github.com/mikamikasuki/forest/blob/afa9fc448ace11d2477e707fc150f45133d5eaca/services/research_evolution/models.py#L6-L20)

Kagent 采用“运行 → 工具动作”和独立目标版本，落为 `research_runs`、`research_actions`、`research_plans`。本机只有一个会话库，请求键在库内唯一。依赖单列成有外键的边，让两台主机的结果可以并行汇合。远端工具的实际退出码和作业身份继续取自 `jobs`。论文、指标文件和报告可共用一张产物表，再用证据定位和结论关联表达用途。[Kagent 表结构](schema.sql)

## PaperQA 的引文与问题证据

PaperQA 的 `Doc` 保存文档标识、引文与可选的内容哈希。`Text` 将片段关联回文档。`Context` 再把片段与具体子问题、摘要和相关性分数关联起来，因此同一片段可以被用于回答不同问题。这些类型是 Pydantic 数据模型。它的磁盘搜索索引使用 Tantivy，要求包含 `file_location`、`body`，并分别设置索引文件和已处理文档的保存目录。[文档类型](https://github.com/Future-House/paper-qa/blob/c692d0dfeac4a0296599f7fe21a253a58b7ac12a/src/paperqa/types.py#L75-L89) · [片段与文档关联](https://github.com/Future-House/paper-qa/blob/c692d0dfeac4a0296599f7fe21a253a58b7ac12a/src/paperqa/types.py#L155-L174) · [问题证据](https://github.com/Future-House/paper-qa/blob/c692d0dfeac4a0296599f7fe21a253a58b7ac12a/src/paperqa/types.py#L238-L276) · [磁盘索引](https://github.com/Future-House/paper-qa/blob/c692d0dfeac4a0296599f7fe21a253a58b7ac12a/src/paperqa/agents/search.py#L113-L183)

**在 Kagent 中采用的关系。** 一条证据应能定位来源，引用证据的结论还应能定位所属的研究步骤。同一 DOI 可多次被检索到，需要分别保留各次取证的来源。当前 Crossref 返回的题名、DOI、作者等可以支持一条书目记录。要支持论文内容方面的结论，还需要实际读到的片段和页码、段落或其他稳定定位。未来增加全文检索时，索引可以从获准保留的文档重建，引文身份和已交付报告的证据链则保存在任务库中。[现有 Crossref 适配器](../../../apps/desktop/src/research/crossref.rs)

## AiiDA 的计算过程与数据的来源

AiiDA 的 PostgreSQL 模型 `db_dbnode` 为计算或数据节点分配主键和唯一 UUID，记录类型、时间、仓库元数据及可选的计算机外键。`db_dblink` 用 `input_id` 与 `output_id` 两个外键指定端点，用 `type` 和 `label` 标注派生关系。两个端点都建有索引，可从输出反查计算过程，也可从输入查找受影响的输出。[节点表](https://github.com/aiidateam/aiida-core/blob/5faff07feecf134770061368321f3eecdd1b1d7e/src/aiida/storage/psql_dos/models/node.py#L22-L62) · [关系表](https://github.com/aiidateam/aiida-core/blob/5faff07feecf134770061368321f3eecdd1b1d7e/src/aiida/storage/psql_dos/models/node.py#L149-L179)

**在 Kagent 中采用的关系。** 用有方向的外键表达“哪个步骤使用了哪个输入”“哪个操作生成了哪个结果”。远端作业已有操作编号和主机绑定，产物可通过这条关系回查工作目录与回执。相同路径可能出现在两台服务器，也可能在下一次实验中被覆盖。登记文件时应保留对应的主机、逻辑路径和可用的内容指纹。大文件留在其文件存储位置，SQLite 记录身份、位置、验证结果和引用关系。[当前作业记录](../../../apps/desktop/src/storage/jobs.rs) · [执行绑定](../../../crates/kagent-core/src/agent/execution.rs)

## Optuna 的试验身份与指标口径

Optuna 的关系表 `trials` 为每次试验保留独立主键、所属研究、状态及起止时间。`study_directions` 用研究与目标序号确定优化方向。`trial_values` 对“试验、目标序号”设置唯一约束。`trial_intermediate_values` 对“试验、步骤”设置另一条唯一约束。两类观测具有不同的统计意义。[试验表](https://github.com/optuna/optuna/blob/bc2372321a74b90b6846387c62715e70126c995d/optuna/storages/_rdb/models.py#L173-L188) · [目标方向](https://github.com/optuna/optuna/blob/bc2372321a74b90b6846387c62715e70126c995d/optuna/storages/_rdb/models.py#L92-L103) · [最终值](https://github.com/optuna/optuna/blob/bc2372321a74b90b6846387c62715e70126c995d/optuna/storages/_rdb/models.py#L403-L418) · [中间值](https://github.com/optuna/optuna/blob/bc2372321a74b90b6846387c62715e70126c995d/optuna/storages/_rdb/models.py#L465-L481)

**在 Kagent 中采用的关系。** 显式追加的实验拥有新的运行或操作身份。SSH 重连和重复读取一次回执沿用原身份。基线、数据集与划分、单位、样本数和聚合方式决定两个观测值能否比较。一个 `accuracy` 字段名或一条终端进度信息不能单独证明比较成立。当前远端目录内 `metrics.csv` 得到的统计结果需要和输入产物、原作业以及验收状态一起归档。[现有远端统计工具](../../../remote/kagent_metrics.py) · [科学比较的验收示例](../loop/research.md)

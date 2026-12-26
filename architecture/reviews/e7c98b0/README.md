# OmicFlow 下一轮科研功能对照

基线为 `e7c98b0`，采集于 2026-12-26。延续[上一轮的社区筛选标准](../82d4354/README.md)，以[已经交付的九项能力](../c8eabe0/README.md)为起点。本轮 15 个项目中，13 个是新增参考，MLflow 与 Optuna 在[早期数据库设计](../../agent/storage/references.md)中出现过，这次分别看数据用途追踪和多目标比较。

**建议先做跨实验样本重叠检查，再做输入预检和反证召回评估。** 三项都可以复用现有记录，先用离线样例验证，不需要引入新的模型服务。下文的优先级是依据已有功能、错误后果和实现成本给出的建议。表中的验收条件是针对 OmicFlow 的设计，尚未开发。

实施结果见[11 项科研功能的入口与验收](../5b5e5ec/README.md)。下文保留调研时的代码基线和建议。

## P0 · 优先解决会影响研究判断的问题

### 1. 预登记时核对样本重叠和数据用途

**现状。** [预登记](../../../apps/desktop/src/agent/experiments/preregistration.rs#L133-L154)要求独立验证更换输入，运行后[比对输入文件摘要](../../../apps/desktop/src/agent/experiments/preregistration.rs#L233-L250)。[界面](../../../apps/desktop/ui/features/professional/preregistration.js#L129-L133)明确标为“独立验证候选”，也提醒摘要不同不能证明样本独立。已有的[本地数据发现](../../../apps/desktop/src/research/discovery/local.rs#L184-L217)可以按个体标识的命名空间比较同批候选，尚未把这项比较贯穿历史运行。

**建议。** 借鉴 [MLflow 按数据名称、摘要和用途查询运行](https://mlflow.org/docs/latest/ml/search/search-runs/)，把数据版本、用途、运行和稿件引用关联起来。登记验证时展示它和首跑、训练、调参等相关数据集的重叠数。只在同一授权范围且标识可比时计算，界面不回传个体明细。重叠检查属于本项目的扩展。即使主键无交集，仍需研究者确认重复测量、同一实体不同标识及其他相关性。

**小样本核对。** 用 Node.js 为三组合成 CSV 计算 SHA-256，首跑键为 A、B、C，第二列由每个键固定生成。下表只验证摘要和集合交集之间的差异，未运行远端实验。

| 另选输入的键及顺序 | 文件摘要与首跑相同 | 重叠个体数 | 建议显示 |
| --- | --- | ---: | --- |
| C、A、B | 否 | 3 | 全部重复，仅改变顺序 |
| A、D、E | 否 | 1 | 部分重叠，列出涉及的运行 |
| D、E、F | 否 | 0 | 已核对的键无交集，独立性仍待确认 |

**验收。** 对上述三例分别显示 3、1、0。标识缺失、命名空间不可比时单列“未知”，禁止混入已核对的无交集统计。数据更新后重新计算。[MLflow #27119](https://github.com/mlflow/mlflow/pull/27119)修正了数据合并后摘要和概况未及时刷新的问题。

### 2. 脚本启动前一次查全输入问题

[远端执行器](../../../remote/kagent_experiment.py#L419-L454)已经为脚本、输入、伴随文件和锁定环境做快照检查。可为需要的 CSV、TSV 配方登记带版本的规则，检查必填列、类型、单位、范围、唯一键和缺失比例。在节点上核对脚本实际读取的快照，将规则版本和输入摘要写进回执。默认只返回错误分类、位置和总数，敏感值留在节点。

参考 [Pandera 批量校验](https://pandera.readthedocs.io/en/latest/lazy_validation.html)和 [Great Expectations 的结果明细级别](https://docs.greatexpectations.io/docs/core/trigger_actions_based_on_results/choose_a_result_format/)。[Pandera 修复](https://github.com/unionai-oss/pandera/blob/48e0e7e17ba15bd8da1e65ef6b57607adb307e4e/pandera/backends/pandas/base.py#L201-L215)采用完整检查结果判断失败行。[GX #11933](https://github.com/fivetran/great_expectations/issues/11933)反映只提供错误行标识时也可能漏显示结果。

**验收。** 两行同值越界，界面只预览一行，总数仍为两行。阻断规则失败时脚本启动次数为零。仅有警告时明确说明。输入或规则任一变化，旧校验结果失效。

### 3. 评估图谱问答漏掉了哪些反证

[限定文献问答](../../../apps/desktop/src/storage/studies/graph/questions.rs#L145-L214)会为每篇论文保留最佳摘录，最多展示六篇。[现有回放](../../../apps/desktop/ui/features/professional/screening-priority.js#L62)衡量先读哪些论文，无法回答特定问题下的证据是否找全。

参考 [Haystack 的文档召回评估](https://github.com/deepset-ai/haystack/blob/56aa89c7b3bec346a0106d497588d3aebc16cfbb/haystack/components/evaluators/document_recall.py#L72-L118)。允许复核者为问题标记应命中的论文 ID，并单独标注支持、反证或适用条件。对同一轮次的一次排名同时计算前 1、3、6 篇的召回，显示漏掉的题名。用人工标注集合做分母，不能推断未被标记的全部真实证据。

**验收。** 三篇应命中的论文分别排第 2、5、7，召回率应为 0、1/3、2/3。若第 7 篇是唯一反证，前六篇的反证召回为零。相同论文的多个摘录只计一次。撤稿、范围变化时提示复核标注，不能悄悄扩大查询范围。

## P1 · 让错误可回放，让结果可追溯

| 推荐设计与上游依据 | 已有能力与接入点 | 最小验收 |
| --- | --- | --- |
| **4. 将人工纠错变成项目回归样例。** 结合 [Langfuse 版本化样例](https://github.com/langfuse/langfuse/blob/e09b20ea261f3307ac23c5269058200e390eee0e/packages/shared/src/server/repositories/dataset-items.ts#L1594-L1636)和 [DeepEval 按轮核对工具](https://deepeval.com/docs/metrics-conversation-tool-correctness)。 | [同行复核](../../../apps/desktop/src/storage/studies/validation/peer_review.rs#L63-L104)已有退回理由，[质量评估](../../../apps/desktop/src/agent/experiments/quality/benchmark.rs#L195-L197)读取内置样例。由用户挑选失败回执，脱敏后核准预期结果、工具、轮次和次数，固定样例版本。 | 用[三题两库补查](../../../apps/desktop/src/models/tests/automatic_pagination/continuation/index_comparison/subquestions.rs#L246-L308)验证第二轮只能重试失败页一次。多调、早调、错页分别报错。[轨迹不全](../../../crates/kagent-core/src/chat/trace.rs#L60-L80)时显示无法判断。回放不访问外部服务。 |
| **5. 扫描页按需识别，检索保留上下文。** [Paperless-ngx](https://docs.paperless-ngx.com/configuration/#PAPERLESS_OCR_MODE)区分原件和识别归档。[RAGFlow](https://github.com/infiniflow/ragflow/pull/24201)保留切分位置和 PDF 坐标。 | [PDF 精读](../../../apps/desktop/ui/features/professional/pdf.js#L103-L152)已有文字层和指纹。优先对未取到可读文字的页提供可选本地 OCR，保存页码、原件摘要、引擎版本和区域。命中单个数值后带回同表表头、单位、脚注。 | 混排文件只识别需要的页。两个表都有“12”，点第二处仍回到第二个坐标。负号、单位和识别不清的数值由人工复核。原件不被覆盖。 |
| **6. 论文直接引用笔记结果快照。** [Quarto 按单元嵌入](https://quarto.org/docs/authoring/notebook-embed.html)及[重复渲染修复](https://github.com/quarto-dev/quarto-cli/pull/15006)。 | [笔记](../../../apps/desktop/src/notebook.rs#L100-L115)已有单元 ID 和图文输出，[稿件](../../../apps/desktop/src/storage/studies/manuscripts.rs#L397-L412)导出图题和引用。选取成功且未过期的输出，固定版本、摘要和授权范围，导出相对路径静态图片或表格。 | 调换笔记顺序、重新执行、连续导出并移动目录后，旧稿仍指向旧图。未经选择的代码不进入移交包。打开稿件不触发执行。 |
| **7. 提交实验前说明为什么需要重跑。** 参考 [Nextflow 缓存检查](https://www.nextflow.io/docs/latest/cache-and-resume.html)与 [DVC 运行缓存](https://dvc.org/doc/user-guide/pipelines/run-cache)。 | [运行记录](../../../apps/desktop/src/agent/experiments/records.rs#L237-L269)已有同编号重试保护。可在同项目新运行前展示数据、脚本、参数、环境、伴随文件和旧产物的逐项差异。 | [Nextflow #8070](https://github.com/nextflow-io/nextflow/issues/8070)提示输入映射也会影响结果。只改参数时指出具体字段，缺原件时禁止标为可复用。预登记复算和重复实验必须实际运行。 |
| **8. 长检索结果按需回读。** [Deep Agents](https://docs.langchain.com/oss/python/deepagents/context-engineering)将长工具输出移出当前上下文。 | [检索跟进](../../../apps/desktop/src/agent/service/automatic/followup.rs#L21-L43)仅保留一轮预算的摘录，[引用回执](../../../apps/desktop/src/research/citation_evidence.rs#L63-L83)也有长度限制。对允许保存的材料保留不可变快照，按来源和范围取回，记录取用位置、保存期限及授权。 | [空调用 ID 覆盖旧结果](https://github.com/langchain-ai/deepagents/issues/6302)是上游真实问题。两个无 ID 返回分别能回读。换项目、撤回授权或过期后拒绝。找不到材料时明确提示缺失。 |

## P2 · 扩展科研工作流和技能管理

| 建议 | 对照项目与现状 | 最小验收 |
| --- | --- | --- |
| **9. 从历史任务生成可编辑的执行流程。** | [Galaxy](https://training.galaxyproject.org/training-material/topics/galaxy-interface/tutorials/history-to-workflow/tutorial.html)能从历史提取流程。OmicFlow 已能把[模板的成功运行转为技能草稿](../../../apps/desktop/src/agent/templates/skill.rs#L85-L126)。可再让研究者从多次独立操作挑选步骤，填入[工作流模板](../../../apps/desktop/src/agent/templates/mod.rs#L16-L35)，明确输入、依赖和未解析参数。 | 把一次数据检查、两条并行分析和一次汇总提取成新模板。结果结构不丢分支，未确定依赖要求人工确认，不带原机器路径和执行授权。 |
| **10. 多目标实验比较。** | [Optuna](https://github.com/optuna/optuna/blob/9fa7c90e431008144a828c90b4e09c5a347df06e/optuna/study/_multi_objective.py#L19-L43)先筛可行结果再计算非支配集合。[实验树](../../../apps/desktop/src/agent/experiments/branches/tree.rs#L152-L185)目前按主指标选择父节点。可先在比较页并列展示误差更低、耗时更短等不同取舍。 | 同协议的三次运行，误差和秒数分别为 (0.10, 80)、(0.12, 40)、(0.15, 90)。前两项均保留，第三项标为两方面均较差。另列缺指标和超预算结果，不自动选择下一轮。 |
| **11. 技能批准前展示实际收益与退步。** | [DSPy GEPA](https://dspy.ai/api/optimizers/GEPA/overview/)保留候选谱系、逐样例得分与反馈。[技能审批](../../../apps/desktop/src/agent/templates/skill.rs#L209-L231)已绑定预览版本。依赖第 4 项的项目评测集，可为候选版本生成独立留出集上的对照报告。 | 新技能总分提高，但丢失一条反证时单独指出退步。训练示例不能同时充当留出集。对外模型调用须按已有授权执行，评分不代替批准。 |

## 社区筛选及可查证的数据

[下载统计快照 CSV](community.csv) 保存仓库名、采集时默认分支提交、讨论示例、下载目标、已合并 PR 和合并提交。项目名称链接到仓库。Issue 和 PR 数字链接到动态列表，讨论数链接到一条具体讨论。动态结果可能随时间变化。

| 项目 | Star | Fork | Issue | PR | 窗口内合并 | 讨论 | 下载信号 | 核对的合并 PR |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| [MLflow](https://github.com/mlflow/mlflow) | 30,486 | 6,859 | [6,442](https://github.com/mlflow/mlflow/issues?q=is%3Aissue) | [22,353](https://github.com/mlflow/mlflow/pulls?q=is%3Apr) | [1,979](https://github.com/mlflow/mlflow/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-27..2026-12-26) | [449](https://github.com/mlflow/mlflow/discussions/29513) | [mlflow 21,488,634](https://pypistats.org/api/packages/mlflow/recent) | [#27119](https://github.com/mlflow/mlflow/pull/27119) |
| [Pandera](https://github.com/unionai-oss/pandera) | 4,575 | 598 | [1,189](https://github.com/unionai-oss/pandera/issues?q=is%3Aissue) | [1,459](https://github.com/unionai-oss/pandera/pulls?q=is%3Apr) | [111](https://github.com/unionai-oss/pandera/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-27..2026-12-26) | [189](https://github.com/unionai-oss/pandera/discussions/1867) | [pandera 13,763,893](https://pypistats.org/api/packages/pandera/recent) | [#2611](https://github.com/unionai-oss/pandera/pull/2611) |
| [Great Expectations](https://github.com/fivetran/great_expectations) | 12,010 | 1,904 | [2,160](https://github.com/fivetran/great_expectations/issues?q=is%3Aissue) | [10,019](https://github.com/fivetran/great_expectations/pulls?q=is%3Apr) | [76](https://github.com/fivetran/great_expectations/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-27..2026-12-26) | [187](https://github.com/fivetran/great_expectations/discussions/12089) | [great-expectations 18,590,246](https://pypistats.org/api/packages/great-expectations/recent) | [#11935](https://github.com/fivetran/great_expectations/pull/11935) |
| [Haystack](https://github.com/deepset-ai/haystack) | 27,332 | 3,661 | [4,852](https://github.com/deepset-ai/haystack/issues?q=is%3Aissue) | [8,418](https://github.com/deepset-ai/haystack/pulls?q=is%3Apr) | [819](https://github.com/deepset-ai/haystack/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-27..2026-12-26) | [888](https://github.com/deepset-ai/haystack/discussions/14249) | [haystack-ai 649,699](https://pypistats.org/api/packages/haystack-ai/recent) | [#13795](https://github.com/deepset-ai/haystack/pull/13795) |
| [DeepEval](https://github.com/confident-ai/deepeval) | 20,494 | 2,558 | [925](https://github.com/confident-ai/deepeval/issues?q=is%3Aissue) | [3,327](https://github.com/confident-ai/deepeval/pulls?q=is%3Apr) | [169](https://github.com/confident-ai/deepeval/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-27..2026-12-26) | [74](https://github.com/confident-ai/deepeval/discussions/4259) | [deepeval 3,404,166](https://pypistats.org/api/packages/deepeval/recent) | [#3757](https://github.com/confident-ai/deepeval/pull/3757) |
| [Langfuse](https://github.com/langfuse/langfuse) | 39,074 | 4,529 | [3,506](https://github.com/langfuse/langfuse/issues?q=is%3Aissue) | [15,444](https://github.com/langfuse/langfuse/pulls?q=is%3Apr) | [3,200](https://github.com/langfuse/langfuse/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-27..2026-12-26) | [3,789](https://github.com/orgs/langfuse/discussions/22963) | [langfuse 33,237,035](https://pypistats.org/api/packages/langfuse/recent) | [#20060](https://github.com/langfuse/langfuse/pull/20060) |
| [Paperless-ngx](https://github.com/paperless-ngx/paperless-ngx) | 49,755 | 3,595 | [2,936](https://github.com/paperless-ngx/paperless-ngx/issues?q=is%3Aissue) | [5,194](https://github.com/paperless-ngx/paperless-ngx/pulls?q=is%3Apr) | [341](https://github.com/paperless-ngx/paperless-ngx/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-27..2026-12-26) | [6,780](https://github.com/paperless-ngx/paperless-ngx/discussions/15184) | [发行物 4,861](https://github.com/paperless-ngx/paperless-ngx/releases/tag/v3.6.3) | [#8157](https://github.com/paperless-ngx/paperless-ngx/pull/8157) |
| [RAGFlow](https://github.com/infiniflow/ragflow) | 95,922 | 11,737 | [8,391](https://github.com/infiniflow/ragflow/issues?q=is%3Aissue) | [14,941](https://github.com/infiniflow/ragflow/pulls?q=is%3Apr) | [2,515](https://github.com/infiniflow/ragflow/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-27..2026-12-26) | [637](https://github.com/orgs/infiniflow/discussions/24257) | [ragflow-sdk 22,247](https://pypistats.org/api/packages/ragflow-sdk/recent) | [#24201](https://github.com/infiniflow/ragflow/pull/24201) |
| [Quarto](https://github.com/quarto-dev/quarto-cli) | 6,306 | 508 | [6,705](https://github.com/quarto-dev/quarto-cli/issues?q=is%3Aissue) | [3,097](https://github.com/quarto-dev/quarto-cli/pulls?q=is%3Apr) | [286](https://github.com/quarto-dev/quarto-cli/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-27..2026-12-26) | [5,355](https://github.com/orgs/quarto-dev/discussions/15582) | [发行物 43,731](https://github.com/quarto-dev/quarto-cli/releases/tag/v1.11.10) | [#15006](https://github.com/quarto-dev/quarto-cli/pull/15006) |
| [Nextflow](https://github.com/nextflow-io/nextflow) | 3,558 | 835 | [4,118](https://github.com/nextflow-io/nextflow/issues?q=is%3Aissue) | [3,299](https://github.com/nextflow-io/nextflow/pulls?q=is%3Apr) | [335](https://github.com/nextflow-io/nextflow/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-27..2026-12-26) | [744](https://github.com/nextflow-io/nextflow/discussions/6185) | [发行物 3,432](https://github.com/nextflow-io/nextflow/releases/tag/v26.10.9) | [#8071](https://github.com/nextflow-io/nextflow/pull/8071) |
| [DVC](https://github.com/treeverse/dvc) | 16,066 | 1,369 | [4,918](https://github.com/treeverse/dvc/issues?q=is%3Aissue) | [5,880](https://github.com/treeverse/dvc/pulls?q=is%3Apr) | [11](https://github.com/treeverse/dvc/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-27..2026-12-26) | [209](https://github.com/treeverse/dvc/discussions/11000) | [dvc 1,833,708](https://pypistats.org/api/packages/dvc/recent) | [#10494](https://github.com/treeverse/dvc/pull/10494) |
| [Deep Agents](https://github.com/langchain-ai/deepagents) | 32,259 | 4,590 | [1,568](https://github.com/langchain-ai/deepagents/issues?q=is%3Aissue) | [7,139](https://github.com/langchain-ai/deepagents/pulls?q=is%3Apr) | [1,520](https://github.com/langchain-ai/deepagents/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-27..2026-12-26) | [81](https://github.com/langchain-ai/deepagents/discussions/8900) | [deepagents 12,105,377](https://pypistats.org/api/packages/deepagents/recent) | [#6316](https://github.com/langchain-ai/deepagents/pull/6316) |
| [Galaxy](https://github.com/galaxyproject/galaxy) | 1,921 | 1,205 | [8,017](https://github.com/galaxyproject/galaxy/issues?q=is%3Aissue) | [17,397](https://github.com/galaxyproject/galaxy/pulls?q=is%3Apr) | [1,354](https://github.com/galaxyproject/galaxy/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-27..2026-12-26) | [44](https://github.com/galaxyproject/galaxy/discussions/25465) | [galaxy-app 1,839](https://pypistats.org/api/packages/galaxy-app/recent) | [#25344](https://github.com/galaxyproject/galaxy/pull/25344) |
| [Optuna](https://github.com/optuna/optuna) | 15,296 | 1,555 | [1,852](https://github.com/optuna/optuna/issues?q=is%3Aissue) | [4,716](https://github.com/optuna/optuna/pulls?q=is%3Apr) | [60](https://github.com/optuna/optuna/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-27..2026-12-26) | [431](https://github.com/optuna/optuna/discussions/5777) | [optuna 14,535,437](https://pypistats.org/api/packages/optuna/recent) | [#3497](https://github.com/optuna/optuna/pull/3497) |
| [DSPy](https://github.com/stanfordnlp/dspy) | 39,671 | 3,659 | [1,802](https://github.com/stanfordnlp/dspy/issues?q=is%3Aissue) | [3,622](https://github.com/stanfordnlp/dspy/pulls?q=is%3Apr) | [239](https://github.com/stanfordnlp/dspy/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-27..2026-12-26) | [107](https://github.com/stanfordnlp/dspy/discussions/11186) | [dspy 6,271,280](https://pypistats.org/api/packages/dspy/recent) | [#10259](https://github.com/stanfordnlp/dspy/pull/10259) |

- **社区条件。** 公开且未归档，Star 严格大于 1,000，Fork 至少 200，累计 Issue 与 PR 各至少 200，有实际 GitHub Discussions 记录，2026-09-27 至 2026-12-26 采集时合并至少 10 个 PR。按仓库当前名称查询，迁移前的旧名可能漏计。每项另核实一条已经合并的相关 PR，案例可早于观察窗口。
- **统计方法。** 通过 GitHub GraphQL 分别读取仓库的 issues、pullRequests 和 discussions 总数，避免将 PR 算入 Issue。近期合并按 [GitHub 搜索条件](https://docs.github.com/en/search-github/searching-on-github/searching-issues-and-pull-requests)查询 `repo:OWNER/REPO is:pr is:merged merged:2026-09-27..2026-12-26`，包含自动化贡献。仓库迁移时仅按新名称计算。
- **采用信号。** 至少一项下载统计达到 1,000 次。包名对应 PyPI Stats 的 `last_month` 字段。发行物取 GitHub 指定版本单个文件的累计下载量，分别为 Paperless-ngx v3.6.3 源码归档、Quarto v1.11.10 Linux amd64 程序包、Nextflow v26.10.9 启动文件。RAGFlow 取 Python SDK。下载含重复、更新及自动化安装，不能推算独立用户数，也不适合跨项目排名。
- **范围。** 仅对照公开机制与本地源码，未安装、集成或压测上游项目。Langfuse 只参考[公开 MIT 范围内的实现](https://github.com/langfuse/langfuse/blob/e09b20ea261f3307ac23c5269058200e390eee0e/LICENSE#L3-L7)。本轮没有修改应用逻辑。

# OmicFlow 下一轮科研设计评审

**交付更新**　以下保留调研时的缺口与验收样例。P0、P1 和 P2 的实现入口及使用限制见[科研复核指南](../../agent/research-review.md)。

基于本地提交 `8adc8da`，2026-12-27。已对照[最近交付的 11 项功能](../5b5e5ec/README.md)和[更早的 9 项功能](../c8eabe0/README.md)。从 20 个此前未作重点对照的开源仓库中整理出 16 项候选。以下为设计和验收建议，应用尚未实现这些增量。

[20 个项目的社区与合并记录](community.md) · [原始统计 CSV](community.csv) · [交互示例](paired.html) · [可重复的合成数据检查](check_examples.py)

**最值得先做的是把跨节点预测核验分成两个判断。** 两个模型各自算对了多少样本可以核实，但这些样本是否按同一版真实标签评分，还缺一项检查。该问题能用现有代码稳定复现。建议先补这个判断，再显示配对区间。

| 使用时刻 | 建议在界面直接回答的问题 | 设计编号 |
| --- | --- | --- |
| 拿到两个实验结果时 | 两边评的是同一批、同一版标签吗？这 5 个百分点来自哪些变化？ | 1 |
| 登记独立验证时 | 有没有同一对象跨组、未来信息泄漏，或拿验证结果继续调参？ | 2、3 |
| 启动长任务时 | 断线后要补跑哪一步？并行请求会不会超额？某个检索库限流会不会拖住其他库？ | 4、5、6 |
| 筛文献、整理证据时 | 几篇论文对应几项研究？批量换算能撤回吗？文中的数值来自哪一页？ | 7、8、9、13 |
| 复现或改稿时 | 代码和结果能否独立核验？改动影响哪些结论？旧图能否在干净环境重现？ | 10、11、12 |
| 审查统计与智能体时 | 多重检验、样例泄漏和探索分支会怎样影响结论？ | 14、15、16 |

## P0 · 优先解决比较失真和重复执行

### 1. 跨节点先核对真实标签，再报告配对差异

**可复现的缺口。** [远端读取预测](../../../remote/kagent_metrics.py#L120-L153)把每行转换成“预测是否等于真值”，再与该节点的逐样本准确率比较。[桌面端](../../../crates/kagent-core/src/agent/comparison/predictions.rs#L122-L155)逐节点汇总核验结果。两份文件各自有摘要，但无法从两个不同的文件摘要推断变的是预测、真值还是行序。

[合成测试](check_examples.py)直接调用现有 `capture_predictions`，在内存中替代文件读取。两份文件都有 s1、s2，s2 完全相同。s1 在 A 中为 (真值 0，预测 0)，在 B 中为 (真值 1，预测 1)。两份回执都显示核对 2 行、错误 0 行。单边判断成立，跨节点真实标签冲突。测试覆盖读取和核验函数，未连接生产节点。

**接入方式。** 保留原有的[逐样本一致性提示](../../../crates/kagent-core/src/agent/comparison/predictions.rs#L68-L75)，另列“配对比较资格”。仅在已有授权允许同一计算节点读取两份固定版本的预测时，按样本键连接，校验任务定义、标签编码、样本集合与每行真值。只回传覆盖数、冲突数、两边对错的四格汇总和来源摘要。无联查权限、原件缺失、键重复、样本不齐或真值冲突时，不计算配对区间。不要为做这一步自动汇集原始数据。

**为什么值得做。** 以下两组均为 100 个独立合成样本，A 准确率 80%，B 为 85%。按 [SciPy 配对 Bootstrap 的共同索引原则](https://docs.scipy.org/doc/scipy/reference/generated/scipy.stats.bootstrap.html)同时重抽同一个样本在 A、B 下的结果，得到不同的差值分布。[SciPy #21718](https://github.com/scipy/scipy/pull/21718)专门澄清了这个参数。

| 两边都对 | 仅 A 对 | 仅 B 对 | 两边都错 | B 减 A | 配对百分位区间 95% |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 80 | 0 | 5 | 15 | +5 个百分点 | +1 到 +10 个百分点 |
| 65 | 15 | 20 | 0 | +5 个百分点 | −7 到 +17 个百分点 |

第一组中，B 纠正 5 个错误，没有丢掉 A 答对的样本。第二组中，B 新答对了 20 个，同时丢掉了 15 个。打开[离线示例](paired.html)拖动滑块即可比较中间情形。

**验收边界。** 每次有放回抽取 100 对，单次差值为 −1、0 或 +1。示例用离散分布的 2.5% 和 97.5% 分位数，Python 以整数权重枚举，网页用卷积。这里精确计算的是经验重抽样分布，未采用 SciPy 默认的 BCa 方法，也不能由此认定真实研究达到显著性。重复测量和时序相关数据需另选独立单位或分块策略。若现有记录未说明独立单位，只展示描述性统计。

### 2. 按研究目的检查分组和时间泄漏

[划分读取器](../../../remote/kagent_metrics.py#L74-L91)检查样本键唯一性，[跨运行样本核对](../../../apps/desktop/src/agent/experiments/preregistration/samples.rs#L419-L483)处理已声明的输入。追加一项折内审计，让研究者先选择要推广到新实体，还是预测同一实体的未来。参考 [GroupKFold](https://scikit-learn.org/stable/modules/generated/sklearn.model_selection.GroupKFold.html)、[TimeSeriesSplit](https://scikit-learn.org/stable/modules/generated/sklearn.model_selection.TimeSeriesSplit.html) 和[打乱后组索引错位的修复](https://github.com/scikit-learn/scikit-learn/pull/32540)。

- 按站点泛化时，s1 与 s2 分属训练和测试，但都来自站点 G1。应显示重复行键 0、跨组站点 1，阻止标作新站点验证。
- 同站点预测未来时，允许站点重现，核实时间顺序、特征可用时间和预设间隔。若训练截止第 3 条、间隔至少两条，测试从第 5 条开始失败，从第 6 条开始通过。按天规定的间隔必须核对真实时间戳。
- 缺实体列、时区不明、空折、分组字段与样本清单不一致时分别显示待核。先提供只读审计，不替用户重分数据。

### 3. 记录验证集何时被用来选模型

[实验树](../../../apps/desktop/src/agent/experiments/branches/tree.rs#L148-L179)按已看到的分数选择下一分支，[预登记复核](../../../apps/desktop/src/agent/experiments/preregistration.rs#L235-L251)比较本次与首跑的输入摘要。另一个问题是，研究者是否已经看过验证集得分并据此改过方案。[scikit-learn 嵌套验证示例](https://scikit-learn.org/stable/auto_examples/model_selection/plot_nested_cross_validation_iris.html)说明了选择参数和评估泛化能力分开的必要性。

建议在当前授权范围记录数据版本、成员摘要、方案锁定时间、计算完成时间及得分首次展示或进入选优的时间。将“运行过”“已看到结果”“用于调参”分开。对同一份文件改名时关联原记录，只有部分样本重叠时展示依据，无法核对外部使用史时标未知。

**验收。** 在 A 调参 20 次后锁定方案，在 B 评估一次。看到 B 的分数后修改参数再次评估 B，第二次列为探索，第一次留档。完全相同的预登记复算单列。对结果未披露就已冻结的一组方案，保留事先设计的成组比较，不能只按运行次数判定泄漏。

### 4. 工作流按步骤恢复，汇总前可要求人工审阅

[模板执行器](../../../apps/desktop/src/agent/templates/runtime.rs#L191-L237)在内存中保存各层输出，[整轮结束后](../../../apps/desktop/src/agent/templates/runtime.rs#L273-L302)记录回执。已有的[科研计划干预](../../agent/loop/replay.md)和工作流模板属于不同入口。可借鉴 [OpenAI Agents SDK 暂停与恢复](https://github.com/openai/openai-agents-python/blob/main/docs/human_in_the_loop.md)及[跨程序恢复审批的修复](https://github.com/openai/openai-agents-python/pull/7048)。

每次发出模型请求前保存执行意图，完成后立即保存经许可留存的输出、输入摘要和步骤状态。绑定项目、会话、模板、专家、模型配置及前序输出。明确失败才可重试，已发出但没有可靠回执的步骤进入人工核实。禁止保存的输出只留必要状态，重新开始前提示需要再次提供哪些材料。

**验收。** A 检查后并行执行 B 和 C，D 汇总。C 明确失败，重启后只重试 C。D 在人工批准前调用 0 次，重复点击批准也只启动一次。若 B 的输入变更，则 B 和 D 都须重核，C 的有效结果仍可保留。审批不授予 SSH 或文件写入权限。

## P1 · 让研究过程更可控，证据更容易复查

### 5. 在并行调用前预留项目额度

[项目设置](../../../apps/desktop/src/agent/settings.rs#L32-L50)控制轮数、页数和上下文来源数，[模板执行器](../../../apps/desktop/src/agent/templates/runtime.rs#L169-L177)会先核对步骤数。[模型请求和用量登记](../../../apps/desktop/src/models/mod.rs#L531-L540)并行启动，[Token 计数](../../../apps/desktop/src/token_usage.rs#L125-L179)随后更新。这些机制无法保证多个工作流同时发送请求时不超出项目日额度。[Pydantic AI #9255](https://github.com/pydantic/pydantic-ai/issues/9255)记录了并发委派超额的实例，[#19671](https://github.com/pydantic/pydantic-ai/pull/19671)处理了子任务与上级限额的关系。

建议将项目请求数作为可选硬上限，在共享存储中原子预留。对话、工作流、交叉审查和重试都走相同入口。记录预留、已发出、已结算、未确认。Token 估计和实报分别列出，不推算缺失的实际费用。

**验收。** 剩 1 次额度时，两个单次请求竞争只允许发出 1 次。若两项对照必须一起启动，则整组不发送。已发出后崩溃，不自动退款或重发。明确未发送的预留可以释放。

### 6. 让受限文献库等待，其他来源继续

[Crossref](../../../apps/desktop/src/research/crossref.rs#L134-L153)遇 429 直接返回错误，[PubMed](../../../apps/desktop/src/research/pubmed.rs#L346-L365)对特定后续页短暂失败等待 300 毫秒再试一次。[分题检索](../../../apps/desktop/src/agent/service/automatic/subquestions.rs#L573-L590)已能限制只重试失败事项。借鉴 [LangChain 的重试分类](https://github.com/langchain-ai/langchain/pull/38845)和 [Prefect 全局并发与速率限制](https://github.com/PrefectHQ/prefect/blob/main/docs/v3/concepts/global-concurrency-limits.mdx)，补上每个服务的最早可重试时间和等待原因。

**验收。** 模拟 Crossref 返回 429 并要求等待 60 秒。前 59 秒来自同一配额范围的新请求为零，其他库能继续。第 60 秒仅补失败页一次。重开程序保留等待时间。401、403、撤权和用户停止不自动重试。等待不能扩大已批准的检索范围、页数或期限。对外部写入操作不应用此策略。

### 7. 将“重复条目”和“同一研究的不同报告”分开

[筛选候选](../../../apps/desktop/src/storage/studies/screening/candidates.rs#L355-L416)已按共享标识归组并保护历史决定。参考 [JabRef 的加权候选比较](https://github.com/JabRef/user-documentation/blob/main/en/finding-sorting-and-cleaning-entries/findduplicates.md)和[条目类型匹配修复](https://github.com/JabRef/jabref/pull/17442)，新增相似标题、作者、年份的人工复核队列。缺元数据时降低候选置信度，不用题名强行合并。只在有限候选组内比较，避免在 2,000 篇范围内逐对全量比对。

**验收。** 无 DOI 的相同报告被识别为重复条目，同名不同作者仍保留。预印本和期刊版若经确认属于同一研究，显示 2 份报告、1 项研究，分别保留来源和更正状态。人工可暂缓或判否。来源变化后重新复核，既有引文键、撤稿标记和纳排决定不得自动迁移。

### 8. 证据表批量换算，先预览后确认

[单元校验和历史](../../../apps/desktop/src/storage/studies/matrix.rs#L193-L231)要求保留引句和转换理由，[当前写入](../../../apps/desktop/src/storage/studies/matrix.rs#L328-L364)以单格为单位。借鉴 [OpenRefine 操作历史复用](https://openrefine.org/docs/manual/running)及[执行前检查列依赖](https://github.com/OpenRefine/OpenRefine/pull/7095)。首版只开放明确量纲、比例和舍入规则的受限换算，记录原值、原单位、目标值、目标单位、规则版本和操作者。

**验收。** 长度列中的 0.5 m、50 cm、50 cm²、未报告得到 1 项转换、1 项无需变更、2 项明确跳过。原始证据不变。预览后任一待改格的版本变化时整批不提交。撤回写反向新版本，遇到之后的人工编辑先提示冲突。

### 9. 让每处正文引用带着对应页码移动

[当前稿件](../../../apps/desktop/src/storage/studies/manuscripts.rs#L424-L452)在节末追加来源，[Zotero 映射](../../../apps/desktop/src/storage/studies/screening/zotero.rs#L163-L182)输出基本书目信息。结合 [LlamaIndex 对片段编号与偏移的修复](https://github.com/run-llama/llama_index/pull/22537)和 [Pandoc 单次引用的定位信息](https://pandoc.org/MANUAL.html#citation-syntax)，将书目身份、引用位置和证据位置分开存储。正文采用稳定段落编号、引文附近的文本及相对位置，证据采用来源版本、页码、原句和可用坐标。

**验收。** 同一篇论文在两句中分别引用第 4 页和第 9 页。移动段落后页码不串位，书目只有一条。句子重复且无法定位时要求手选。导出含定位的 Markdown、被引用条目的 CSL JSON 与待核清单。缺作者、年份或来源失效时不猜填，不承诺生成文字处理器动态域。

### 10. 复现实验分别核验代码出处与产物内容

[方法复现](../../../apps/desktop/src/agent/experiments/methods/contract.rs#L105-L148)记录仓库和提交，现有[说明](../../agent/methods.md#L8-L9)明确未核对登记脚本是否出自该提交。[结果判断](../../../apps/desktop/src/agent/experiments/methods.rs#L202-L223)主要用回执指标和档案检查。可参考 [Hugging Face Datasets 的版本选择](https://huggingface.co/docs/datasets/loading)、[Harbor 的单独验证步骤](https://docs.harborframework.com/tasks/verifier)、[清理旧评分文件的修复](https://github.com/harbor-framework/harbor/pull/3692)与 [Inspect 的多个评分项](https://inspect.aisi.org.uk/multiple-scorers.html)。

建议把“仓库或数据版本已核对”“运行条件一致”“数值在容差内”“产物独立复算通过”分栏。只从研究者授权的本地快照或只读来源校验指定提交下的文件字节和数据修订，不执行仓库中的脚本。先内置有限的产物校验器，例如依据归档 CSV 独立复算指定均值。跨运行不得复用旧校验文件，缺原件时保留未知。

**验收。** 测试脚本自报均值 10，输出 CSV 为 8、10，复算结果为 9。即使指标容差检查通过，也应标明两者冲突。改一行脚本仍填原提交时显示出处不符。依赖未核实就只声明入口文件一致，不能扩大到整个环境。

### 11. 以旧稿中的具体结论为终点，列出最小复核范围

[现有校验](../../../apps/desktop/src/storage/studies/validation.rs#L221-L282)已能沿依据链传播待核状态，[稿件与运行引用](../../../apps/desktop/src/storage/studies/manuscripts/run_usage.rs#L6-L33)可以找到涉及的章节。借鉴 [Dagster 的代码版本与数据版本](https://dagster.io/docs/api/dagster/assets)和 [Kedro 的局部执行](https://docs.kedro.org/en/latest/build/slice_a_pipeline/)，增加从变更来源到目标结论的反向查询。按依赖类型区分直接影响、间接影响、仅说明文字变化和依据缺失。

**验收。** 分析 A 和 B 共用数据，分别产出图 1 和图 2，结论 C 汇总二者。只修改 A 的脚本时建议核对 A、图 1、C，保留 B 和图 2。换共用数据时两支都纳入。只有人工备注或同名关系时不能推断因果依赖。预览不调度，旧稿继续引用原快照。

### 12. 用干净内核检验笔记是否可以从头复现

[笔记编辑](../../../apps/desktop/src/notebook.rs#L151-L243)会标记受影响的输出，[论文快照](../../../apps/desktop/src/notebook/publication.rs#L138-L177)只接受有效单元，但交互内核可能留有历史变量。参考 [JupyterLab 重启后全部运行](https://jupyterlab.readthedocs.io/en/stable/user/commands.html)，新增独立复核操作，预览单元顺序、执行位置、工作目录、输入和预计时限，研究者另行批准后才在授权 Linux 节点执行。重启内核不能清除共用目录里的历史文件，应单独核对文件依赖。

**验收。** 手工先定义 x，随后删掉定义，保留依赖 x 的单元。新内核应在该处报告未定义并阻断下游。原交互内核、旧稿和已绑定图片保持不变。表格按预设容差复核，图片仅凭字节差异标待看。打开笔记或稿件不得触发复跑。

## P2 · 让复核和评估结果经得起追问

### 13. 把独立初筛与分歧裁决分开

[筛选历史](../../../apps/desktop/src/storage/studies/screening/ledger.rs#L3-L14)保存决定和理由。[同行复核](../../../apps/desktop/src/storage/studies/validation/peer_review.rs#L63-L104)另有复核人和结论。参考 [Terminal-Bench-Science 的领域审阅、技术审阅和最终批准](https://github.com/harbor-framework/terminal-bench-science/blob/main/REVIEWING.md)，在系统综述场景增加独立初筛模式。两人提交前互相隐藏决定，有分歧才交给第三人裁决。隐藏初筛意见是本项目的设计选择。

**验收。** 同一文献一人纳入、一人排除，显示待裁决，不进入最终纳入集。裁决后保留三方记录和依据。纳排标准变化后旧决定只供追溯。本地手填身份只能说明署名，不能声称已验证两名独立审稿人。首版可用两份分开填写的离线表单，导入时核对课题、轮次、来源版本和重复提交。

### 14. 预先声明要一起校正的统计检验

[两组比较](../../../remote/kagent_comparison.py#L60-L76)核对均值、方差、效应与标准误，[预登记](../../../apps/desktop/src/agent/experiments/preregistration.rs#L34-L56)记录指标和容差。[早期蓝图](../d6f4450/blueprint.md#L134)已提出事先限定比较范围。参考 [statsmodels 的多重检验实现](https://www.statsmodels.org/stable/generated/statsmodels.stats.multitest.multipletests.html)与[非法 p 值修复](https://github.com/statsmodels/statsmodels/pull/10310)，将范围落实为固定清单，预先记录各检验、观测单位、方法、适用前提和错误率控制目标。

**验收。** 已声明三个检验，原始 p 值为 0.01、0.04、0.90。若满足 Benjamini–Hochberg 的适用条件，调整值为 0.03、0.06、0.90，阈值 0.05 下仅第一项达到标准。缺一项时报告整组不完整，不静默缩小分母。未提供有效检验和原始 p 值时不从误差容差、标准误或最优分数臆造结果。

### 15. 检查训练样例和留出样例是否换了编号却仍引用同一材料

[现有分组](../../../apps/desktop/src/storage/studies/validation/regression.rs#L136-L147)按来源或续查链标识建立，[保存时](../../../apps/desktop/src/storage/studies/validation/regression.rs#L295-L310)阻止同一链跨组。两次独立检索仍可能基于相同材料。借鉴 [LM Evaluation Harness 的内容重叠检查](https://github.com/EleutherAI/lm-evaluation-harness/blob/main/docs/decontamination.md)和[提取字段错误的修复](https://github.com/EleutherAI/lm-evaluation-harness/pull/3718)。在授权范围内先核对相同的来源版本及证据位置，再对允许使用的材料生成近似候选。只对可读取的内容检查，不额外留存题干或回答。

**验收。** 两个新回执的同一证据片段跨组时标记风险，待人工判断后再决定能否计入独立得分。同一篇论文的不同问题不能自动判重复。只有公共模板重合时不直接剔除。撤回授权或材料缺失时显示未检查。保留原分数、排除理由及有效样例数，不能只展示调整后的分数。

### 16. 从历史会话的某一步分叉，保留已发生的外部操作

[现有会话管理](../../../apps/desktop/src/storage/sessions.rs#L289-L350)可保存和切换会话。参考 [Google ADK 的会话回退](https://adk.dev/sessions/rewind/)及其对外部副作用的限制，建议新增“从这一轮另开探索”。保留父会话，子会话只引入分叉点以前、经核验且仍有权读取的上下文。由研究者选择是否引用原课题档案，默认不复制审批状态、临时授权、后台任务和原始外发材料。

**验收。** 从生成假设后、提交实验前的一轮分叉。原任务仍可在父会话查看。子会话不能据此取消原任务、重用调用授权、自动重发作业。已生成文件和远端作业在界面中标成仍存在的外部结果。缺少可重建的历史前缀时只提供带来源的摘要，不声称已恢复完整现场。

## 建议交付顺序

1. **第一批先校验再展示。** 先将第 1 项的资格判断和第 2 项的分组检查写成独立验收。随后用第 3 项记录验证结果的披露历史。旧记录缺字段时统一保留待核状态。
2. **第二批保障长任务。** 第 4、5 项共用同一个请求编号和持久状态。第 6 项复用重试历史，但只作用于已批准的只读文献请求。优先做断电、超时和并发提交测试。
3. **第三批按研究流程选入口。** 文献综述先做第 7、8、9 项，再做第 13 项。方法复现先做第 10、11、12 项。第 14、15、16 项需要分别确认统计假设、样例可用范围和外部副作用。

## 如何复核本轮结果

从仓库根目录执行 `python -B architecture/reviews/8adc8da/check_examples.py`。四个用例覆盖真实标签冲突、相同平均差异的两种配对分布、行键不重复但同站点跨组，以及固定三项检验的 BH 校正。网页可从文件管理器直接打开，无网络请求。样本数固定为 100，滑块的 16 个位置均用独立的多项分布枚举核对过。

本轮没有接入第三方服务、运行真实模型、操作生产服务器或更改应用逻辑。统计样例用于验收设计，不能替代针对具体研究数据的分析方案。

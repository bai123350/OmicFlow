# 科研智能体设计对照与一次漏检复现

> 后续进展见[八项功能使用指南](../../agent/research-evidence.md)。本文保留调研时的代码基线、旧行为复现和验收目标。下文的“当前”指 `8861b42`。

基于 OmicFlow `8861b42` · 2026-12-27 · 5 个新增项目，2 个复查项目 · [社区数据](community.csv) · [交互演示](pagination.html) · [复现测试](probe.rs) · [已交付的 16 项功能](../../agent/research-review.md)

**优先修复分题检索的提前停止。** 以 8 页为上限、至少 21 篇为目标，在桌面端真实检索流程中注入固定的模拟响应。现有规则查到第 7 页就报告证据耗尽，只找到 20 篇。在独立副本里只放宽这项判断，程序用了同样的预算查到第 21 篇。这里验证了漏检机制，尚不知道它在真实项目中的发生率。

| 优先级 | 用户在什么地方会遇到问题 | 下一步的验收信号 |
| --- | --- | --- |
| P0 · 1 | 分题检索还有未读页，却显示已耗尽 | 同轮有遗漏时展示具体分题、来源和续查位置 |
| P0 · 2 | 一句话写了两项结果，引文只说明其中一项 | 每个可核查的结论都有独立证据状态 |
| P0 · 3 | 用户指定的检索范围超出能力或预算 | 发请求前说明缺口和可选范围 |
| P1 · 4 | 竞争假设只看到了最近的同方向材料 | 至少给最强反例一次进入比较的机会 |
| P1 · 5 | 两个预测在实际读数精度下无法区分 | 先核对可分辨性，再比较成本 |
| P1 · 6 | 主指标更好的方案违反硬约束 | 只在满足预登记约束的分支里推荐后继 |
| P2 · 7 | 流程回放正确，仍不知道某篇文献在哪一步消失 | 按检索、纳入、引用分段核对已知文献 |
| P2 · 8 | 多个研究分支合并时，已舍弃的材料可能污染引用 | 子任务只交回候选证据，由主流程分配引用号 |

下列 8 项是本轮建议，产品代码未修改。第 1 项有本地复现，其余是基于现有实现的设计评估。优先级按对研究结论的影响、现有证据和开发依赖排列。

## P0　先保证找全请求范围、说清证据边界

### 1　分题检索按同一轮的覆盖情况判断停查

[OpenResearch 的追加检索指南](https://github.com/alphaXiv/OpenResearch/blob/c4803af42817fa21a7ff9a81b60cf6483c6d8246/shipped-prompts/skills/orx-lit-review/references/follow-ups.md#L5-L19)要求保留其他成功的查询，每轮只补一个明确缺口。[GPT Researcher 的上下文预算测试](https://github.com/assafelovic/gpt-researcher/blob/4ba90d3d7280a5696f562b0bb24da476171c432f/tests/test_cost_budget_evidence.py#L194-L211)要求合并后仍能看到每个子题。这两点分别约束怎么找、怎么用。下面的停查方案由本地复现推导。

**为什么漏掉最后一页。** 当前[按页码与格子序号选下一项](../../../apps/desktop/src/agent/service/automatic/subquestions.rs#L606-L632)，先保障所有首页。[单格命中会写入关联](../../../apps/desktop/src/agent/service/automatic/subquestions.rs#L865-L895)，但是全局去重后的篇数没有增加就累计一次空批。首页走完且下一格没有待处理的缓存行时，[连续三次就退出](../../../apps/desktop/src/agent/service/automatic/subquestions.rs#L745-L757)。因此一批论文即使首次回答另一个分题，也可能被视为空批。

| 格子，按调度顺序 | 首页论文编号 | 第二页论文编号 | 这次运行 |
| --- | --- | --- | --- |
| A · Crossref 用电 | 1–5 | 16–20 | 新增 0 篇，首次与用电分题关联 |
| B · OpenAlex 成本 | 6–10 | 11–15 | 新增 0 篇，首次与成本分题关联 |
| C · OpenAlex 用电 | 11–15 | 6–10 | 新增 0 篇，首次与用电分题关联 |
| D · Crossref 成本 | 16–20 | 1–4、21 | 没有发出第 8 次查询 |

这是题录模式的合成例子。两个索引都启用，每格两页，预算足够，不涉及限流、追引、缓存余行或重试。第 21 篇只是需要阅读的线索，不能凭题录认定它持有相反结论。

**建议的改动。** 每个「分题 × 来源」分别保存游标、最近访问轮次、新论文数和新关联数。把本轮可访问的格子都检查一次后，再判断是否值得继续。若所有游标结束，可写“证据耗尽”。若仍可翻页但整轮收益低，显示“本轮未发现新证据，仍可继续”。到达目标、费用、页数或授权边界仍按现有规则停止。缓存余行先消费，明确失败的格子沿用现有的单独重试。

**回归要求。** 上表应得到 21 篇。预算改为 7 页应返回页数上限，明确 D 的第二页未查。把第 21 篇移到 A 的第二页应在第 5 页完成。已授权来源被关闭时不得通过其他库补齐。[离线演示](pagination.html)可调整预算与位置，演示只计算上述简化条件。

### 2　把复合结论拆开核对

[Local Deep Research 把问题拆成独立事实](https://github.com/LearningCircuit/local-deep-research/blob/2f8f9162ec1c4895c6533f68fc07fb1eff82197e/src/local_deep_research/advanced_search_system/questions/atomic_fact_question.py#L56-L76)并[保留同一链接的不同摘录](https://github.com/LearningCircuit/local-deep-research/pull/5900)。[DocsGPT 的文档追溯改动](https://github.com/arc53/DocsGPT/pull/3443)进一步区分文档和片段。OmicFlow 已经[逐句核对引文编号和两处可见原文](../../../apps/desktop/src/agent/service/automatic/claim_review.rs#L31-L148)，也会[检查方向相反的支持语句](../../../apps/desktop/src/projects/literature_summary/assessment.rs#L210-L275)。这些校验仍不能证明一句话中的每个结果都有对应证据。

**验收例。** “甲地用电量下降，乙地成本也下降 [1]。”若原文只报告甲地用电，就把前半句标为“已定位原文”，后半句标为“缺少证据”，显示覆盖 1/2。保留地区、时间、单位、否定词和比较对象。允许同一 DOI 的两条摘录分别支持两个结果，仍只计一篇。拆分有歧义时允许人工合并。逐字匹配不能自动升级为语义支持。

### 3　执行前对照用户指定的范围和实际可执行计划

[DocsGPT 在规划前判断是否需要澄清](https://github.com/arc53/DocsGPT/blob/88d41fe0007dacb1272c3f65fd9a118b73ed02f5/docsgpt/agents/research_agent.py#L284-L299)，并[按复杂度限制步骤](https://github.com/arc53/DocsGPT/blob/88d41fe0007dacb1272c3f65fd9a118b73ed02f5/docsgpt/agents/research_agent.py#L212-L233)。OmicFlow 已有[澄清字段](../../../crates/kagent-core/src/agent/decision.rs#L24-L42)。但[来源解析](../../../apps/desktop/src/research/coverage.rs#L89-L103)与[自动对照入口](../../../apps/desktop/src/agent/service/automatic/comparison.rs#L33-L62)只表达一对索引，用户明确点名三个库时，需要单独说明哪些能进入计划。

**验收例。** 三库、两题、总上限 4 页，按每格至少一页计算，首轮至少需 6 页。预览同时列出双库能力限制和缺少的 2 页，让用户选定两库或改为分批执行。未确认前不擅自删库、开启来源或提高预算。明确排除的数据库不计入所需范围。能按要求完成的普通请求无需新增交互。

## P1　把最有可能推翻结论的材料放进决策

### 4　让竞争假设看到更早的相反材料

[OpenScience 的假设指南](https://github.com/synthetic-sciences/openscience/blob/262f9fa8934396fa78d812b966142f638070f0be/backend/cli/skills/core/hypotheses/SKILL.md#L33-L46)要求先提出可解释同一观察的竞争解释，再写两者的预测。OmicFlow 已能[区分支持、相反与条件不可比](../../../apps/desktop/src/research/claim_check.rs#L739-L757)。但[生成假设时的文献材料](../../../apps/desktop/src/agent/experiments/hypotheses.rs#L157-L210)按当前会话倒序取，最多 4 条。较早出现的相关反例可能排在窗口外。

**验收例。** 最近四条都支持甲解释，第五条给出同一条件下相反的观察。在 4 条预算内，优先保留相同条件下最有力的反例、原始依据，再用来自不同研究的材料补齐。逐条显示入选原因和出处。若第五条采用不同口径，标注不可比。若没有反例，仅报告“本次范围内未找到”，不宣称结论新颖。已有的报告归组能避免同一研究的不同版本占满名额。

### 5　检查测量能否区分预测，再选成本低的实验

[OpenScience 先看能检测的差异，再比较信息与成本](https://github.com/synthetic-sciences/openscience/blob/262f9fa8934396fa78d812b966142f638070f0be/backend/cli/skills/core/hypotheses/SKILL.md#L39-L54)。本项目已[验证预测区间互不相交、指标曾被观测](../../../apps/desktop/src/agent/experiments/hypotheses/validate.rs#L106-L131)。入选后[按脚本最大秒数和名称选择](../../../apps/desktop/src/agent/experiments/hypotheses/validate.rs#L171-L202)。超时时限只表示容许上限，不能直接代表实际耗时或解释能力。

**验收例。** 同一仪器按 0.10 就近舍入。A 方案上限 30 秒，两种预测分别为 [0, 1.00] 和 [1.02, 2]，两个边界都可能读为 1.0。B 上限 60 秒，预测为 [0, 1.00] 和 [1.40, 2]。预算容许、其他条件一致时，提示 A 有读数重叠，优先 B。精度未知时标为未知。该检查只回答舍入能否混淆结果，统计功效还取决于方差、样本量等。若观测[两边都未命中](../../../apps/desktop/src/storage/studies/validation/observations.rs#L78-L89)，保留原预测并建议检查测量质量或提出第三种解释。

### 6　让预登记约束影响实验分支选择

[OpenResearch 用同轮基准展示速度与大小的取舍](https://github.com/alphaXiv/OpenResearch/blob/c4803af42817fa21a7ff9a81b60cf6483c6d8246/shipped-prompts/skills/orx-experiment-runs/references/examples/frontier.md#L1-L26)。[WrenAI 把指标含义和关联条件纳入版本管理](https://github.com/Canner/WrenAI/blob/f985275294323796f0d34c0213f91e2d24b3710f/README.md#L100-L105)，其[评测修正](https://github.com/Canner/WrenAI/pull/2929)把空值、缺项和零分开。OmicFlow 已核对[定义、单位和汇总方式](../../../crates/kagent-core/src/agent/comparison.rs#L574-L583)，[多指标前沿](../../agent/branches.md)用于展示，[分支选择](../../../apps/desktop/src/agent/experiments/branches/tree.rs#L169-L217)仍看主指标增益。

**验收例。** 预先锁定单次延迟上限 10 秒。相对基线有进步的两个候选分别为 92% / 30 秒和 90% / 5 秒。只推荐后者，前者保留在结果表并标出违规项。延迟缺失不能按 0 秒处理。所有分支不合格时暂停，不能自行放宽条件。

对自定义比率同时保存分子、分母、分组和空值处理。两个站点分别是 1/1 和 1/9，站点等权为 55.56%，合并计数为 20%。两条结果即使都叫“完成率”也不能直接排名。旧档案缺少这些字段时提示待核，沿用现有配对预测核验。

## P2　让评估和协作可追踪

### 7　用事先选定的论文检查整条检索流程

[OpenResearch 区分发现论文和实际阅读](https://github.com/alphaXiv/OpenResearch/blob/c4803af42817fa21a7ff9a81b60cf6483c6d8246/shipped-prompts/skills/orx-lit-review/SKILL.md#L90-L103)。[OpenScience 的复跑清单](https://github.com/synthetic-sciences/openscience/pull/1124)把参数、输入和版本绑定在一次运行上。可将两种做法结合到检索评估中。本项目的[召回核对](../../../apps/desktop/src/storage/studies/graph/questions/recall.rs#L79-L108)从已纳入论文中选预期项，[分题回放](../../../apps/desktop/src/storage/studies/validation/regression/replay.rs#L3-L49)核对工具、页码、顺序与成功状态。两者都难以回答某篇应检出的论文是否从未被返回。

**验收例。** 运行前单独锁定 5 个已知 DOI 或 PMID，不把这份清单交给检索模型。按相同标识归一规则对照来源回执、筛选记录、正文引文，得到“检出 4/5，纳入 3/5，引用 2/5”。每篇能定位首次缺失阶段和排除理由。合法排除或无需引用不算错误。缺少原始响应时显示不可核验。该比例只描述已知集合，不能外推到整个文献库。优先把第 1 项的第 21 篇加入离线回归。

### 8　拆分检索任务，统一管理证据与引用

[Onyx 给深度研究分配专门的子智能体](https://github.com/onyx-dot-app/onyx/pull/19059)。[GPT Researcher 修复了被舍弃条目覆盖引用的错误](https://github.com/assafelovic/gpt-researcher/pull/2624)。本地[三位审阅者彼此隔离且无工具](../../../apps/desktop/src/storage/studies/panel/agents.rs#L1-L35)，应保留这条边界。若未来把[分题调度](../../../apps/desktop/src/agent/service/automatic/subquestions.rs#L606-L632)并行化，检索子任务和审阅者应有不同权限。

**验收例。** 每个子任务只读已批准的来源，用“任务 ID + 局部证据 ID”交回候选、出处、原文范围和用量。主流程先验证、去重、筛选，再统一分配引用编号。两个任务都返回局部 [1]，其中一个被取消，即使晚到也不能覆盖另一个的引用。失败保留已产生的用量和可恢复位置。先用乱序回放证明串行与并行的保留结果一致，再考虑默认并发。

## 开发顺序与取舍

先用第 1 项修复停止条件，并从第 7 项提取一个最小回归样本。第 2 项的证据绑定能为第 4 项提供候选反例。第 3 项锁定范围和预算后，再评估第 8 项并发。第 5、6 项可以先展示判断依据，在用户锁定条件后才影响自动选择。当前无需增加一个通用研究角色或另一套工作台。

## 样本与社区核验

2026-12-27 通过 GitHub GraphQL 分开统计 Issue 和 PR，均包含已关闭记录。近 90 天指 2026-09-28 至 2026-12-26 这 90 个完整 UTC 日内合并的 PR，包含机器人。点数字可复查筛选，右栏为另外选取的设计变更，不限于这 90 天。[CSV 快照](community.csv) 记录各仓库当时的默认分支提交、讨论样本和下载来源。

| 项目 | 调研角色 | 星 | Fork | Issue | PR | 合并 / 90 天 | 讨论样本 | 分发信号 | 设计相关 PR |
| --- | --- | ---: | ---: | ---: | ---: | ---: | --- | --- | --- |
| [OpenResearch](https://github.com/alphaXiv/OpenResearch) | 新查 · 科研工作台 | 9355 | 685 | 248 | 1289 | [702](https://github.com/alphaXiv/OpenResearch/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-28..2026-12-26) | [#608](https://github.com/alphaXiv/OpenResearch/issues/608) · 4 人 / 6 评 | [DMG v0.2.32 2317](https://github.com/alphaXiv/OpenResearch/releases/tag/v0.2.32) | [#367](https://github.com/alphaXiv/OpenResearch/pull/367) · [#1450](https://github.com/alphaXiv/OpenResearch/pull/1450) |
| [OpenScience](https://github.com/synthetic-sciences/openscience) | 新查 · 科研智能体 | 4519 | 566 | 228 | 1001 | [224](https://github.com/synthetic-sciences/openscience/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-28..2026-12-26) | [#103](https://github.com/synthetic-sciences/openscience/issues/103) · 2 人 / 5 评 | [npm 30 天 6976](https://api.npmjs.org/downloads/point/last-month/@synsci%2fopenscience) | [#1124](https://github.com/synthetic-sciences/openscience/pull/1124) · [#1123](https://github.com/synthetic-sciences/openscience/pull/1123) |
| [DocsGPT](https://github.com/arc53/DocsGPT) | 新查 · 文档研究 | 18431 | 2315 | 721 | 2778 | [417](https://github.com/arc53/DocsGPT/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-28..2026-12-26) | [#369](https://github.com/arc53/DocsGPT/issues/369) · 8 人 / 25 评 | [Docker 累计 141746](https://hub.docker.com/v2/repositories/arc53/docsgpt/) | [#3441](https://github.com/arc53/DocsGPT/pull/3441) · [#3443](https://github.com/arc53/DocsGPT/pull/3443) |
| [Local Deep Research](https://github.com/LearningCircuit/local-deep-research) | 复查 · 深度检索 | 9897 | 1117 | 3404 | 8705 | [2079](https://github.com/LearningCircuit/local-deep-research/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-28..2026-12-26) | [#265](https://github.com/LearningCircuit/local-deep-research/issues/265) · 6 人 / 26 评 | [PyPI 近月 9251](https://pypistats.org/api/packages/local-deep-research/recent) | [#5900](https://github.com/LearningCircuit/local-deep-research/pull/5900) |
| [GPT Researcher](https://github.com/assafelovic/gpt-researcher) | 复查 · 深度检索 | 31365 | 4392 | 831 | 1548 | [286](https://github.com/assafelovic/gpt-researcher/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-28..2026-12-26) | [#166](https://github.com/assafelovic/gpt-researcher/issues/166) · 7 人 / 6 评 | [PyPI 近月 32984](https://pypistats.org/api/packages/gpt-researcher/recent) | [#2624](https://github.com/assafelovic/gpt-researcher/pull/2624) |
| [WrenAI](https://github.com/Canner/WrenAI) | 新查 · 数据分析 | 18642 | 2172 | 632 | 2217 | [119](https://github.com/Canner/WrenAI/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-28..2026-12-26) | [#1902](https://github.com/Canner/WrenAI/issues/1902) · 8 人 / 26 评 | [PyPI 近月 74668](https://pypistats.org/api/packages/wrenai/recent) | [#2929](https://github.com/Canner/WrenAI/pull/2929) |
| [Onyx](https://github.com/onyx-dot-app/onyx) | 新查 · 文档研究 | 33947 | 4853 | 1644 | 18244 | [3596](https://github.com/onyx-dot-app/onyx/pulls?q=is%3Apr+is%3Amerged+merged%3A2026-09-28..2026-12-26) | [#2281](https://github.com/onyx-dot-app/onyx/issues/2281) · 162 人 / 225 评 | [Docker 累计 2163721](https://hub.docker.com/v2/repositories/onyxdotapp/onyx-backend/) | [#19059](https://github.com/onyx-dot-app/onyx/pull/19059) · [#18970](https://github.com/onyx-dot-app/onyx/pull/18970) |

- 用户要求超过 1,000 星并有活跃社区。本轮进一步选取 Fork、Issue、PR 各超过 200，近 90 天至少合并 10 个 PR，且有一项公开下载或拉取数超过 1,000 的仓库。没有把高星低维护的项目按星数排到前列。
- 六个项目能举出最近 90 天内更新、至少 3 人参与和 5 条评论的 Issue。**OpenScience 单列为观察样本**，近期 #103 只有两位参与者，另一个满足人数和评论门槛的 [#145](https://github.com/synthetic-sciences/openscience/issues/145) 更新于 7 月 11 日。保留它是因为有直接相关的竞争假设设计、224 个近期合并和可查的分发记录。讨论样本只验证有人互动，不代表技术结论。
- 分发口径各异。OpenResearch 为单一版本的 OpenResearch.dmg 累计下载，npm 为 11 月 27 日至 12 月 26 日，PyPI 用 PyPI Stats 的 last_month，Docker 为单个镜像仓库的累计拉取。自动化、重复下载和镜像缓存都会影响数字，**不能换算为独立研究者人数，也不能横向排名**。
- 研究对象有不同侧重。前两个直接面向科研工作，DocsGPT、Local Deep Research 和 GPT Researcher 用于对照深度检索。数据分析只参考 [WrenAI 的开源核心](https://github.com/Canner/WrenAI/blob/f985275294323796f0d34c0213f91e2d24b3710f/README.md#L100-L105)，知识库与委派只看 [Onyx 社区版](https://github.com/onyx-dot-app/onyx/blob/b384c53f9ecd43a319b6b5efdebf6bc813acdd79/README.md#L140-L142)。后两者作为相邻领域的工程样本。复查的两个项目此前主要对照[文献存储](../../agent/storage/references.md)、[工具选择](../../agent/research-tooling.md)和[设置](../../agent/settings/README.md)，本次看证据处理。
- 证据分层。仓库内的技能说明是作者建议的研究方法，代码和测试用于核对具体行为，合并记录用于了解修正动机。下面的建议与验收数字均是针对 OmicFlow 的设计，除明确标注的本地测试外均未在产品中验证。

## 本地复现方法与结果

[probe.rs](probe.rs) 是基线行为的特征测试，通过代表成功复现了提前停止。使用桌面端现有的模拟模型、搜索页与会话测试设施，实际执行 Rust 调度、来源去重和停止判断。无需真实 API 密钥。未进行真实数据库的在线召回率评测。

| 运行 | 实际查询顺序 | 论文数 | 停止原因 |
| --- | --- | ---: | --- |
| 8861b42 原逻辑 | A1 B1 C1 D1 A2 B2 C2 | 20 | `EvidenceExhausted` |
| 同一副本只把连续空批阈值从 3 调到 4 | A1 B1 C1 D1 A2 B2 C2 D2 | 21 | `Completed` |

两轮各运行 1 条用例。对照实验只用于隔离触发原因，固定改成 4 在更多格子下仍然有相同风险。原工作区另跑分题索引测试组，14 条全部通过，说明原有测试没有排除这个场景。

**复现步骤**（从仓库根目录使用 PowerShell 7，需已缓存构建依赖）

```powershell
$ErrorActionPreference = 'Stop'
$base = '8861b42464fd9b29f2a59c7819dc37bdc8896220'
$dir = Join-Path (Get-Location) "target/review-$([guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Path $dir | Out-Null
git archive --format=zip -o "$dir/source.zip" $base
if ($LASTEXITCODE) { throw 'git archive failed' }
[System.IO.Compression.ZipFile]::ExtractToDirectory("$dir/source.zip", $dir)
Copy-Item -LiteralPath architecture/reviews/8861b42/probe.rs -Destination "$dir/probe.rs"
$test = Join-Path $dir 'apps/desktop/src/models/tests/automatic_pagination/continuation/index_comparison/subquestions.rs'
Add-Content -LiteralPath $test -Value 'include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../probe.rs"));'
cargo test --locked --offline --manifest-path "$dir/apps/desktop/Cargo.toml" review_duplicate_pages_hide_the_last_facet -- --nocapture
```

要做对照，仅在上述新目录中，把 [subquestions.rs 第 748 行](../../../apps/desktop/src/agent/service/automatic/subquestions.rs#L748) 的 `empty >= 3` 换成 `empty >= 4`。把副本 probe.rs 中的预期序列末尾增加 `"3.1"`，预期停止原因改为 `StopReason::Completed`，预期篇数改为 21。再次运行最后一行。两份测试都用 8 页预算，原仓库的源文件不参与改写。

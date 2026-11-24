# 科研循环如何判断证据充分

“列出相关论文”“比较两组实验”“结合论文解释实验结果”需要不同的完成条件。本设计让模型提出下一项研究动作，由 Rust 根据本步要交付的产物、已取得的证据和剩余预算决定能否继续。当前 Kagent 已能分别检索 Crossref 书目和在远端汇总指标。下文的跨步骤比较与结论验收是后续实现目标。[本机书目适配器](../../../apps/desktop/src/research/crossref.rs) · [远端指标汇总](../../../remote/kagent_metrics.py)

## 从两个科研 Agent 采用的做法

- **PaperQA 将找论文、为子问题取证和回答问题分开。** 搜索会积累文档与分页位置，取证工具针对指定问题更新证据上下文。环境在收到完成工具的回复后结束，也可以在回答尝试超限时结束并将成功状态留作未知。Kagent 可按用户要的交付物设定证据门槛。题名和 DOI 可以验收一份书目，解释某篇论文的实验发现还需要获准读取的原文片段及出处。[文档搜集](https://github.com/Future-House/paper-qa/blob/c692d0dfeac4a0296599f7fe21a253a58b7ac12a/src/paperqa/agents/tools.py#L175-L209) · [子问题取证](https://github.com/Future-House/paper-qa/blob/c692d0dfeac4a0296599f7fe21a253a58b7ac12a/src/paperqa/agents/tools.py#L240-L285) · [终止与成功状态](https://github.com/Future-House/paper-qa/blob/c692d0dfeac4a0296599f7fe21a253a58b7ac12a/src/paperqa/agents/env.py#L295-L345)
- **The AI Scientist 让实验产物反馈到下一轮计划。** 首轮提供基线结果并限制实验轮数。一次运行成功后，程序读取该轮目录中的 `final_info.json`，将指标反馈给下一轮。失败保留截取的错误信息，循环受迭代上限约束。Kagent 可将已登记的指标文件、任务回执和目标主机一起纳入验收，同时分开计数“新实验”和“同一步的修正尝试”。远端失联时应先查询原操作回执再决定下一步。[实验运行与产物](https://github.com/SakanaAI/AI-Scientist/blob/1de1dbc1f4ee2c5f61e9c94348d55eb51d7fa2eb/ai_scientist/perform_experiments.py#L34-L84) · [基线、轮数与迭代](https://github.com/SakanaAI/AI-Scientist/blob/1de1dbc1f4ee2c5f61e9c94348d55eb51d7fa2eb/ai_scientist/perform_experiments.py#L116-L141)

## 一个会改变下一步决定的例子

以下数字是设计用的测试数据。假设 A 报告准确率 `84.0%`，B 报告 `0.86`。两份文件都有名为 `accuracy` 的列，且两台机器回执都为零。Agent 仍有三种可能的下一步。

| 已知证据 | 允许得出的结论 | 下一步 |
|---|---|---|
| B 的输出没有单位，测试集也待确认 | 分列两项原始观测值。 | 从已授权的配置或结果清单补查单位与测试集标识。 |
| B 的单位确认为比例，两个测试集划分不同 | 可将 B 换算为 86%，并注明各自评测范围。 | 若用户只需要现状，交付分列结果。若要求排名，询问是否在相同划分上重新评测。 |
| 测试集、划分、指标定义、平均方式和基线均匹配 | 在该次评测中，B 比 A 高 2 个百分点。 | 将计算与两份产物一并引用。若研究问题还涉及差异的稳定性，继续核对重复次数、种子和离散程度。 |

任务开始时记录研究问题、基线、评价口径和允许的重复次数。后续若改口径或增加试验，写明新假设与计划修订，并保留已有结果。相反或空结果也是证据，可用来收窄结论。当前的 `metrics.csv` 工具汇总数值列，跨主机的科学解释将由上述验收步骤承担。[完整任务回放](replay.md) · [现有工作流验收](../../../crates/kagent-core/src/agent/workflow.rs)

# Kagent 科研技能设计

桌面端内置「论文精读」「方法审读」「论文对读」。每项技能都以独立的 `SKILL.md` 随应用编译，默认供 Agent 按阅读意图调用。用户可在「设置 → Skills」逐项关闭或恢复，也可从侧栏选择一项启用的技能填入草稿。执行前，Rust 核对技能开关及材料，再把所选技能的说明和材料交给当前模型。对读使用独占一行的 `---` 分隔两份材料。[技能包](../../../apps/desktop/skills/) · [内置技能注册表](../../../apps/desktop/src/research/paper_skills.rs) · [桌面执行入口](../../../apps/desktop/src/agent/service/papers.rs)

「论文筛选」可通过侧栏或 `论文筛选：` 调用。模型也可以在有明确筛选意图及两段材料时选用。用户将标准和摘要或原文用独占一行的 `---` 分隔。模型给出建议、理由和引文，Rust 在保存前检查引文是否逐字出现在论文一侧。最终筛选决定由读者作出。[操作示例](../../../apps/desktop/WINDOWS.md#通过-pubmed-找论文并审读) · [WispStudy 筛选校验](https://github.com/xuzhougeng/WispStudy/blob/9c53597e8541bb7628104900aa37f331732205d0/crates/core/src/ai.rs#L2188-L2282)

「文献证据综述」基于实际检索结果组织证据，可搭配 PubMed 或 WispStudy。「文献检索策略」把问题转成可复现的查询和筛选条件，可单独使用。模型先看到名称和用途，选中后才装入正文。答复阶段没有工具权限，来源编号由 Rust 校验。[内置技能](../../../apps/desktop/skills/) · [wisp-science 综述方法](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/skills/literature-review/SKILL.md)

工作台索引项目 `.agents/skills/<名称>/SKILL.md` 的 YAML 元数据。带 `metadata.omicflow-research: "true"` 的科研包可进入模型候选。用户可在项目清单核对名称、用途和路径。加载时重新检查命名、项目范围、元数据和正文大小。正文只作为当前科研问题的方法参考。[项目发现](../../../apps/desktop/src/projects/extensions.rs) · [Agent Skills 规范](https://agentskills.io/specification)

## 从发现到执行

| 阶段 | 设计 |
|---|---|
| 发现 | 索引 `.agents/skills/<name>/SKILL.md` 头部的 `name` 和 `description`，检查名称与目录一致。与内置技能同名时，给项目条目显示冲突来源。 |
| 加载 | 用户点名某项技能，或当前研究需求与其描述匹配时，加载该技能正文。正文写明输入、操作步骤、预期产物和验收条件。参考资料可随包放在 `references/`，在步骤需要时读取。交给本轮上下文的材料标明技能名称和来源。 |
| 执行 | 技能提供方法，Rust 校验用户需求、工具能力和目标节点后执行具体动作。文献检索走 Windows 本机，计算步骤沿用远端目录预检、调度及 tmux 回执。模型提出的检索词或步骤仍须经过对应工具入口。 |

当前自动加载范围是已选项目包的 `SKILL.md` 正文。通过选择清单分批引入参考资料属于后续设计。[Agent Skills 规范](https://agentskills.io/specification)

## 首个验收场景

以“图神经网络的书目调研”为例，候选技能先帮助用户确定关键词。用户在科研对话中发送 `检索文献：graph neural networks` 后，现有本机工具查询 Crossref。返回书目中的题名和 DOI 作为写作依据，回溯来源时使用实际检索回执。[科研指令解析](../../../crates/kagent-core/src/agent/research.rs) · [Crossref 适配器](../../../apps/desktop/src/research/crossref.rs)

验收时，用两个不同主题的测试技能和可计数的本机检索适配器回放同一轮对话。发现阶段只向上下文提供两个候选的名称与描述。用户选择书目调研后，本轮只装入该技能的正文。执行阶段应得到一次本机检索、带返回 DOI 的书目和零个远端作业。

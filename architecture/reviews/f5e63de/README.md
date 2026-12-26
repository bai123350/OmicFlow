# 从文献检索到论文定稿的代码审查

审查基线为 `f5e63de`，功能修订截至 `25ca62d`。本轮跟踪两条路径。一条从跨库检索、补读、引文核对走到历史稿件导出，另一条从实验回执、分支决策走到方法复现。审查重点是错误结果能否被当成论文依据，以及错误判断会不会启动下一次计算。

## 审查结果

| 影响 | 基线中的复现场景 | 修订与回归入口 |
| --- | --- | --- |
| 高 | 样例验证已通过，随后在原课题登记撤回。切换课题后仍可用旧的通过状态启动正式复现。 | `63a4e80` 在预留运行编号的事务内核对原课题、归档回执和可引用状态。保留数值，拒绝新派工。[撤回、删除和未归档的对照](../../../apps/desktop/src/agent/experiments/methods/tests.rs) |
| 高 | 最小化指标从 0.8 变为 0.7，阈值为 0.1。原先用浮点数算端点，把边界值误判为胜出，自动树可能多派一轮。 | `d494496` 统一容差比较，零容差仍严格比较。已依赖旧判断的树可回看，停止自动追加。测试同时检查派工表没有新增任务。[实验树回归](../../../apps/desktop/src/agent/experiments/branches/tree/tests.rs) |
| 高 | 原文写着「12 °C」，综述将「2 °C」作为原句。普通子串检查通过，负号和指数也可能被截去。 | `c73797a` 同时核对模型可见材料与归档材料的数字边界。重复片段按界面首次高亮位置判定，需补充上下文消除歧义。[引文回归](../../../apps/desktop/src/agent/service/automatic/claim_review.rs) |
| 高 | 历史回执显示成功，但脚本与登记版本不一致。图谱拒绝该数值，审查材料或稿件图表仍可能列出。正常回执的比较单位也可能在审查时丢失。 | `057a34e` 统一读取条件，保留单项或比较单位，检查图表产物摘要格式。新任务写入时原本已有验证。[共用规则](../../../apps/desktop/src/storage/studies/validation/plans.rs) |
| 中 | PubMed 初次返回缺少 DOI。补读后继续查 Crossref，同一工作可能得到第二个编号，冲突 DOI 也可能挂到原来源。 | `3ff6a6a` 手动和自动补读共用身份核对，合并前先检查所有标识归属。空摘要不会覆盖已保存正文。[跨库续查回归](../../../apps/desktop/src/models/tests/automatic_pagination/continuation/numbered_abstracts.rs) |
| 中 | 已保存的有效引用被新题录挤出最近 500 项，导出和质量评估随之误报未匹配。 | `4b4751a` 对已引用版本单独补查。伪造位置、跨项目和撤回均不能通过。定稿检查支持按章节跳转。[稿件回归](../../../apps/desktop/src/storage/studies/manuscripts.rs) |
| 中 | 先收到出版通知，后引用原文或调换章节，原订阅动态记录的是旧版本和章节号。 | `25ca62d` 按当前选中版本的 DOI 或 PubMed 链接重新匹配本会话已有通知，保留当时的历史记录。[订阅回归](../../../apps/desktop/src/storage/studies/subscriptions/tests.rs) |

## 参考设计和取舍

- [Wisp Science 的出版证据工作区](https://github.com/xuzhougeng/wisp-science/blob/e80702ac5f66b9e43a98dfa24eccb0a75ce0ad51/docs/publication-evidence.md)把图表来源、复核和历史版本放在稿件上下文中。OmicFlow 采用可重新执行的定稿检查，复核时保留原版本。档案可定位仅证明能追溯已记录的来源，尚未重读远端产物字节。
- [PaperQA2](https://github.com/Future-House/paper-qa/blob/b9cb21ff05529567606ebab0714562cc3bbc4d79/README.md)在文献元数据处理中包含撤稿检查。OmicFlow 复用已授权订阅的本地快照，只显示命中该稿件的类别。没有通知不能证明没有出版变更。手工记录和未订阅文献仍需回查出版方。
- [AI Scientist-v2 的实验树](https://github.com/SakanaAI/AI-Scientist-v2/blob/ca3e0112f250d9165d2a665d7ae2642abff15d29/README.md)和 [Wisp Science 的隔离探索](https://github.com/xuzhougeng/wisp-science/blob/d6c0a673e69507091db656eb534f9faf7dbe8d9a/docs/exploration-branches.md)提供了检查自动探索的两个切入点。这里继续使用项目已登记的单因素候选、明确预算和样例授权，分支结果处在容差内或历史判据发生变化时，不据此追加计算。

## 验证与限制

Windows 上运行核心库测试并包含 WSL 实例，141 项通过。桌面端默认 885 项通过。另行运行默认忽略的 3 项 WSL 实验回放与 1 项 Windows 目录联接检查，均通过。独立 Chrome Headless Shell 运行 96 项界面测试，Ubuntu 22.04 中的 tmux 回归 23 项通过。共 1,149 项通过。

未运行其余 16 项默认忽略的测试，包括真实模型、外部数据源、系统凭据、语音及持久化笔记环境。订阅与书目冲突使用可重复的本地样例。现有档案、历史评估和稿件正文不会被批量改写，未归档的旧运行保留原有回执校验。

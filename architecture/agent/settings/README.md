# 科研工作台设置设计

第一轮对照了下列 10 个开源项目的设置入口、配置定义和运行参数，第二轮另查了 13 个科研与深度研究 Agent，具体对照见[迭代次数与停止条件](iterations.md)。星数取自 2026-11-25 查阅的 GitHub 仓库元数据，四舍五入到 0.1k。源码链接固定到查阅的提交。GitHub 用于核对界面及参数定义，Context7 用于复核 GPT Researcher 的深入研究参数、PaperQA 的证据选择和 Crossref 的请求语义。

## 各项目把设置放在哪里

| 项目与星数 | 入口 | 可借鉴之处 |
|---|---|---|
| DeerFlow · 85.8k | 工作台设置对话框 | 模型、记忆、子 Agent、通知等各有独立页面。记忆页按主题展示可阅读的内容。Kagent 让用户先选主机和工作目录，再检查该范围的记忆。[设置导航](https://github.com/bytedance/deer-flow/blob/126ad9dc3728863314f3ebb4988e0a80f0a89057/frontend/src/components/workspace/settings/settings-dialog.tsx) · [记忆页](https://github.com/bytedance/deer-flow/blob/126ad9dc3728863314f3ebb4988e0a80f0a89057/frontend/src/components/workspace/settings/memory-settings-page.tsx) |
| Open Notebook · 42.2k | 模型设置页 | 对话、文本转换、工具和大上下文任务可以分别指定模型，部分用途可回退到对话模型。Kagent 的通用讨论和迭代调研使用所选模型，单次检索和导出各自使用确定性工具。[默认模型选择器](https://github.com/lfnovo/open-notebook/blob/0c1e7abbd77411057d8feef02fc4588ec9a556d6/frontend/src/components/settings/DefaultModelSelectors.tsx) |
| Khoj · 38.2k | 用户设置页 | 用户分别配置检索数据来源和生成回答的模型，可以指定需要索引的 GitHub 仓库。Kagent 在文献检索页直接标明 Crossref，在服务器中单独管理计算节点。[设置页](https://github.com/khoj-ai/khoj/blob/ae229ca894c0b80ad84664afcfdde523b5e87057/src/interface/web/app/settings/page.tsx) |
| GPT Researcher · 30.9k | 研究设置页、任务表单 | 研究、MCP、文档、后端分栏；报告类型、来源、语气及限定站点属于研究选项。Kagent 将检索条件与报告输出分开，保留当前会话的一次导出入口。[设置组件](https://github.com/assafelovic/gpt-researcher/blob/9d39a2f86d55e264f69dfeff2365f27fad3c1144/frontend/nextjs/app/%28gr%29/_components/Settings.tsx) |
| SurfSense · 16.9k | 桌面设置对话框 | 导航分为应用设置、模型和系统等组，模型按实际支持的模态细分，资源和存储也有独立入口。Kagent 的检索、报告和服务器分别对应用户要完成的工作。[设置对话框](https://github.com/MODSetter/SurfSense/blob/5d9e1294f59d58e8f037072fff5501885380101c/surfsense_local/frontend/src/features/settings/settings-dialog.tsx) |
| Local Deep Research · 9.7k | 可搜索的设置仪表板 | 可按名称、说明、类别找设置；引擎、模型和报告分别组织，并提供高级配置。Kagent 搜索静态设置名称、别名和选项，可从结果跳到对应控件。[设置仪表板](https://github.com/LearningCircuit/local-deep-research/blob/e6956d1b77e78118ca0ac048db61d369e333e2d8/src/local_deep_research/web/templates/settings_dashboard.html) |
| Stanford STORM · 31.9k | CLI 参数与预设演示 | 研究视角数、每个视角的访谈轮数和单次检索结果数各自独立。Kagent 的「每次检索条数」只调 Crossref 返回上限。[运行参数](https://github.com/stanford-oval/storm/blob/fb951af7744dab086e34962e9bc6fe878e145f83/examples/storm_examples/run_storm_wiki_serper.py) |
| LangChain Open Deep Research · 12.7k | 配置模型、LangGraph Studio | 将澄清问题、并发研究单元、搜索器、研究模型和最终报告模型绑定到执行阶段。后续接入多步科研循环时，可用这些边界定义预算和停止条件。[配置定义](https://github.com/langchain-ai/open_deep_research/blob/1b7d2e80db9faa586165c60e09096dbbfd483a64/src/open_deep_research/configuration.py) · [Studio 入口](https://github.com/langchain-ai/open_deep_research/blob/1b7d2e80db9faa586165c60e09096dbbfd483a64/README.md) |
| PaperQA2 · 9.7k | Python Settings、CLI 配置 | `evidence_k` 控制进入证据选择流程的候选文本数，`answer_max_sources` 约束答案所用来源数。这个区分适用于未来的全文研究。当前书目命中数只表示元数据条目。[设置说明](https://github.com/Future-House/paper-qa/blob/c692d0dfeac4a0296599f7fe21a253a58b7ac12a/README.md) |
| OpenScholar · 1.7k | 论文问答运行参数 | 可以限制候选段落总数和单篇论文贡献的段落数，并选择是否归一化引文。Kagent 的会话导出保留书目里已有的 DOI；跨论文去重、证据配额属于全文检索阶段。[官方运行示例](https://github.com/AkariAsai/OpenScholar/blob/0e9b8fb912273d3dae39e593da86e4f6d3bf8de1/README.md#L95-L109) |

## Kagent 中设置的作用范围

设置侧栏沿用 Wisp Science 的四个分组。「基础偏好」管理常规、会话预算和外观。「AI 配置」提供模型、快捷动作、专家、工作流、文献检索和记忆。「工具与连接」展示 Skills 和 MCP 目录。「系统与资源」提供运行环境、报告导出和软件更新。输入关键词或英文别名会在侧栏列出匹配项，右侧保留正在编辑的表单。按 Enter 可打开首个结果。[Wisp Science 设置布局](https://github.com/xuzhougeng/wisp-science/blob/c99d24a6de0d8b59cd7a1954b636ee07b5f41e01/docs/settings-layout.md#L7-L21)

| 入口 | 保存或读取什么 | 怎样验证 |
|---|---|---|
| Agent 运行 | 应用默认与当前项目分别保存最大决策轮数、最多检索页数和每轮可见书目条数。单次发送可覆盖决策轮数，回执保存任务启动时的预算 | 在 A 项目把轮数设为 4，另一个继承应用设置的同名项目仍显示应用默认值。A 项目恢复继承后即可使用最新的应用预算。 |
| 文献检索 | 应用默认的结果数、相关性或时间排序、出版年份上下限和出版物类型 | 发送「检索文献：graph neural networks」。改动会进入下一次 Crossref 请求，自定义条件一并写进当次回执。旧检索结果保留原文。 |
| 报告与导出 | 应用默认的文件格式以及是否附原始提问、文献引用关系和采样依据；每次导出选择当前会话和已打开的项目 | 在报告页把当前会话导出为 Markdown 或纯文本，打开新文件检查。导出使用已保存的最近最多 16 轮，生成独立文件；原文中的书目信息与 DOI 随回复保留。勾选“包含引用关系与采样依据”时，报告按本轮编号列出 OpenAlex 收录的引用方向。 |
| 项目记忆 | 主机标识和绝对工作目录共同确定范围；命名记忆保存在原有 SQLite 表 | 在两个不同目录保存同名记忆，按目录查询。撤回时以读到的版本为准，其他目录的值继续可用。 |
| 设置搜索 | 只索引设置标签、选项与预定义检索词 | 搜「年份」「Markdown」进入对应分类。会话消息、密钥、记忆正文不进入搜索索引。 |

文献检索和报告导出各自提供「恢复默认」按钮。重置只影响这一页之后的操作，以前的会话、书目和已导出文件仍可复查。

迭代调研已经记录模型决策次数、工具调用次数和停止原因。下一阶段可用逐轮持久化的证据记录比较不同预算带来的新增来源。[运行边界与扩展顺序](iterations.md)

## 运行期间更新设置

MCP 和 Skills 设置页可按名称、标识或描述搜索，再筛选已启用的内置项、已停用的内置项或项目清单。筛选时仍可切换开关，当前视图会随保存结果及项目重新扫描更新。借鉴了 Wisp Science 技能页的搜索和启用状态筛选。[Wisp Science 设置实现](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/ui/src/settings_view.rs#L7781-L7825)

Wisp Science 在设置里展示技能范围和来源路径，提供重新扫描入口。其模型设置会区分当前会话与新会话的模型，并按供应商、地址和模型识别过期的能力查询。这为 Kagent 的两个入口提供了参考。[Wisp Skills 文档](https://github.com/xuzhougeng/wisp-science/wiki/Skills-zh) · [Wisp v1.24.0 设置设计](https://github.com/xuzhougeng/wisp-science/blob/c99d24a6de0d8b59cd7a1954b636ee07b5f41e01/docs/settings-layout.md#L7-L28) · [模型请求识别](https://github.com/xuzhougeng/wisp-science/blob/c99d24a6de0d8b59cd7a1954b636ee07b5f41e01/ui/src/app_support/model_settings.rs#L38-L71)

| 用户的操作 | 生效时间与范围 |
|---|---|
| 在项目中添加、删除或改名技能包，编辑 `SKILL.md` 的用途或 `.mcp.json` | 打开项目后默认每五秒重新发现清单，也可在独立的 MCP 或 Skills 设置页手动检查。两种来源分别保存最近一次成功结果，修复文件后各自恢复。切换项目会清除旧快照，回到首页停止扫描。 |
| 在「模型与服务」刷新目录 | 联系已配置的模型服务，设置页展示可用模型与供应商返回的提示。对话框复用此次结果。 |
| 在调研期间保存另一个模型 | 已开始的调研沿用启动时的模型；新提交的任务使用新的选择。同一窗口的发送框会显示当前选择。 |

# Kagent 架构审查与数据集对话

审查基线为 `ba8f436`。本文从研究者连续两轮的操作出发，核对桌面入口、共享核心、模型、检索适配器、存储与后台任务。没有用户当时的会话快照，因此以下复现说明程序在哪些地方会漏掉意图，不能确定那次模型实际返回了什么。

## 一次检索后，用户究竟在问什么

先发送「找单细胞、空间转录组数据集」。再对照以下追问。

| 追问 | 预期的证据和动作 |
|---|---|
| 给我类似于 NCBI 的链接 | 读当前清单，沿用原编号。列出已取得的记录页或 DOI，说明缺少的 GEO 对应关系。 |
| 只给我第 2 条的 NCBI GEO 链接 | 仅检查第 2 条的 GSE 地址。只有 DOI 就指出缺项，继续保留第 2 条供下轮追问。 |
| 哪些是空间转录组？只发它们的 GEO 链接 | 模型在可见题名中选择编号和地址类型，宿主按回执核对。无法从题名确认时，应说明证据有限。 |
| 在 NCBI GEO 上找单细胞数据集 | 发起公开目录查询。只有经服务返回并核对的 GSE 系列页可以作为 GEO 结果。 |
| 给我 GSE100 的链接 | 用 [GEO Accession 字段](https://www.ncbi.nlm.nih.gov/geo/info/qqtutorial.html)精确查询，检查结果的系列编号与请求完全相同。 |
| 换到 GEO 重新查 | 复用同项目、同会话的原始公开研究方向，按原有最低数量要求发起新检索。清空旧游标并独立编号。新结果仅供选择，不能证明与上一批记录一一对应。 |

基线有三处相互独立的限制。普通数据集检索先查 DataCite，每个方向命中候选后便可能停止。四个仓储都无法直接检索 GEO。追问解析器只接受一组完整匹配的短语，遇到「类似于 NCBI」会退出。即使模型识别了追问，它原先只能提交来源编号，看不到该行有哪类地址。单独修改提示词无法补齐这三处缺失。

## 运行路径

```mermaid
flowchart TD
    UI[桌面对话和语音] --> C[chat_send]
    C --> R[共享运行时 respond]
    C --> W[课题工作台队列]
    W --> D[联合检索和归档]
    R --> L[本地追问与回执查询]
    R --> P[桌面提案和工具校验]
    P -->|明确检索| S[按主题和来源规划]
    P -->|需要语义判断| M[模型返回受限动作]
    M --> S
    M -->|只提交编号与类型| L
    S --> A[只读仓储适配器]
    D --> A
    A -->|普通对话| T[带编号的检索回执]
    T --> DB[(SQLite 会话与归档)]
    DB --> L
    L --> V[原编号和可打开的地址]
    R --> X[混合计划与远端调度]
    X --> J[SSH / tmux 作业和产物验收]
```

**职责边界。** [桌面入口](../../apps/desktop/src/main.rs)分派工作台、模板和普通聊天。[核心驱动](../../crates/kagent-core/src/agent/runtime.rs)先检查任务控制、记忆和本地动作，才请求模型提案。[桌面实现](../../apps/desktop/src/agent/service.rs)绑定项目、会话和模型。明确的数据集请求可绕过模型选库，中文关键词仍可能使用模型翻译。[自动检索](../../apps/desktop/src/agent/service/automatic/datasets.rs)按方向分配页数和编号。[GEO](../../apps/desktop/src/research/sources/datasets/geo.rs)按 NCBI UID 取摘要，核对 UID 后才从 accession 构建地址。一个检索页可能需要两次 HTTP 请求。

**对话与执行。** [上下文](../../apps/desktop/src/agent/service/source_followup/context.rs)限制模型可见的记录数量和字节数。[回执解析](../../apps/desktop/src/agent/service/source_followup/task.rs)核对项目和原始请求，必要时从[归档](../../apps/desktop/src/storage/sessions.rs)取回原轮次。[链接渲染](../../apps/desktop/src/agent/service/source_followup.rs)只引用已存地址。链接回放不会派发远端作业。需要计算时，另由[混合计划](../../apps/desktop/src/agent/mixed.rs)和[执行合同](../../crates/kagent-core/src/agent/execution.rs)负责操作编号、状态和验收。

**记录格式。** 新的 [DatasetRecord](../../crates/kagent-core/src/agent/research_loop.rs) 保存每条记录的编号、标题、定位信息和主地址。[读取时](../../apps/desktop/src/projects/literature_summary/sources.rs)会核对原始编号、分组、来源、网址和已保存的证据。旧会话缺少记录字段时仍可从原回答恢复。不一致的新记录会停止回放。模型只能提交类似以下的请求，宿主在可见记录范围内解析编号。

```json
{"action":"source_links","ids":[2,4],"link_kind":"geo"}
```

## GitHub 项目对照

选择依据是能否在源码中找到对应的数据结构或动作。下列链接固定到审查时的版本。项目承担的职责不同，后两项为检索工具。

| 项目与代码 | 对 Kagent 有用的做法 | 采用范围 |
|---|---|---|
| [PaperQA 的引用映射](https://github.com/Future-House/paper-qa/blob/c692d0dfeac4a0296599f7fe21a253a58b7ac12a/src/paperqa/types.py#L474-L515) | 从会话证据解析引用，按顺序去重 | 保留原编号，校验模型选择的 ID，网址由本机提供。 |
| [Co-STORM 的会话恢复](https://github.com/stanford-oval/storm/blob/fb951af7744dab086e34962e9bc6fe878e145f83/knowledge_storm/collaborative_storm/engine.py#L540-L577)和[引用编号映射](https://github.com/stanford-oval/storm/blob/fb951af7744dab086e34962e9bc6fe878e145f83/knowledge_storm/dataclass.py#L790-L823) | 一起恢复讨论和证据，区分本轮标号与持久引用 | 复用已有 ResearchFocus 和原始检索 ID，无需引入多角色讨论。 |
| [ToolUniverse 的 GEO 工具](https://github.com/mims-harvard/ToolUniverse/blob/4fcc0338f6d03e55511f731c0329489828e120f9/src/tooluniverse/geo_tool.py#L119-L199) | 区分主题检索、编号详情和补充文件 | 保持检索、回放、下载的意图分离。当前只查公开目录。 |
| [biodatafinder 的 GEO 适配器](https://github.com/fmdelgado/biodatafinder/blob/56ce9f21cf59389c3057f4826ec5fa12a099cb8c/src/biodatafinder/sources/geo.py#L106-L141) | 精确查号时复核返回的 accession | 在适配器内验证系列标识，仅放行固定格式的官方页。 |
| [ffq 的 GEO 记录层级](https://github.com/pachterlab/ffq/blob/4bed3242129fec509f6a81bb2729366ef28255ef/ffq/ffq.py#L428-L466) | 分开系列、样本与附属文件 | 只接入系列页，不从样本或文件地址推断数据集身份。 |

NCBI 的[程序访问说明](https://www.ncbi.nlm.nih.gov/geo/info/geo_paccess.html)区分搜索 UID 和系列 accession。[引用规范](https://www.ncbi.nlm.nih.gov/geo/info/linking.html)给出了系列页的固定地址格式。题名相似、论文 PMID 或其他仓储 DOI 都不能证明某个 GSE 就是同一份数据。

## 架构检查

按 [12-Factor Agents](https://github.com/humanlayer/12-factor-agents) 和额外的上下文预取项检查。范围为当前代码的主要运行路径。下表的 4 项较强、9 项部分覆盖，表示实现与这些准则的符合程度，不代表模型理解准确率。

| 检查项 | 判断 | 实现证据、缺口与建议 |
|---|---|---|
| 自然语言转动作 | 部分覆盖 | [模型解码](../../apps/desktop/src/models/mod.rs)的 `ResearchAction` 拒绝额外字段，直接指令仍分散在多组语法中。把同义追问和否定句纳入同一份回放语料。 |
| 提示词管理 | 部分覆盖 | [propose](../../apps/desktop/src/models/mod.rs)按 `previous_sources` 追加提示。协议升级还需同步改示例，建议按动作版本做契约测试。 |
| 上下文控制 | 较强 | [Window::project](../../apps/desktop/src/agent/service/source_followup/context.rs)先按方向排序，在 6144 字节和来源条数限制内保留原编号。[ModelContext](../../apps/desktop/src/models/paper_material.rs)再控制整次请求大小。窗口截断时继续显式区分可见条数与总数。 |
| 结构化工具调用 | 较强 | [Catalog::prepare_tool](../../apps/desktop/src/agent/service/automatic.rs)复核启用状态、年份和检索词。[MCP 返回校验](../../apps/desktop/src/research/sources/stdio.rs)限制数量和可打开地址。新仓储应补同样的错误响应和来源测试。 |
| 统一执行状态 | 部分覆盖 | [ResearchFocus](../../crates/kagent-core/src/chat.rs)与 [DatasetSearch](../../crates/kagent-core/src/agent/research_loop.rs)保存普通聊天意图和记录。[课题队列](../../apps/desktop/src/storage/studies/worker.rs)另有课题版本和归档。两类结果还缺一个共享的按批次读来源接口。 |
| 启动、暂停和恢复 | 部分覆盖 | [ControlAction](../../crates/kagent-core/src/agent/intervention.rs)支持任务干预。[数据集恢复](../../apps/desktop/src/agent/service/automatic/datasets/resume.rs)只恢复可验证的队列与页边界。将来可保存每库独立的后续页游标。 |
| 人工澄清 | 部分覆盖 | [Proposal::Clarify](../../crates/kagent-core/src/agent/decision.rs)保存问题与槽位，[回答入口](../../crates/kagent-core/src/agent/runtime.rs)检查版本。科研对话仍可增加「原记录链接」与「按主题换库」的明确选项。 |
| 控制流 | 较强 | [respond_inner](../../crates/kagent-core/src/agent/runtime.rs)按顺序处理任务、本地动作和提案。[检索循环](../../crates/kagent-core/src/agent/research_loop.rs)显式检查迭代上限。继续把离线限制放在联网动作之前。 |
| 错误反馈 | 部分覆盖 | [evidence_context](../../apps/desktop/src/agent/decision.rs)传回反馈和缺失字段。[数据集检索](../../apps/desktop/src/agent/service/automatic/datasets.rs)区分失败、未查和无结果。可继续区分限流、连接中断和上游记录异常。 |
| 功能分工 | 较强 | [模板执行](../../apps/desktop/src/agent/templates/runtime.rs)、[计划决策](../../apps/desktop/src/agent/decision.rs)、[数据集检索](../../apps/desktop/src/agent/service/automatic/datasets.rs)各有输入和执行范围。将链接选择继续留在检索回执层。 |
| 多入口 | 部分覆盖 | [main.rs](../../apps/desktop/src/main.rs)提供桌面命令与后台入口，[远程访问](../../apps/desktop/src/remote_access.rs)另有会话边界。应先验证不同入口的项目隔离，再决定是否增加独立 CLI。 |
| 状态更新与副作用分离 | 部分覆盖 | [Target::resolve](../../apps/desktop/src/agent/service/automatic/datasets/target.rs)可独立计算目标，[Plan::collect](../../apps/desktop/src/agent/service/automatic/datasets.rs)同时发请求和更新状态。新增分页前，可将页结果归并提取为独立函数。 |
| 上下文预取 | 部分覆盖 | [Window::attach](../../apps/desktop/src/agent/service/source_followup.rs)按会话和项目加载活跃清单。课题联合检索完成后仍需按课题版本显式绑定结果，防止回指之前的普通检索。 |

## 回归与实测

| 命令 | 覆盖范围和本次结果 |
|---|---|
| `cargo test --workspace --locked` | 894 项通过，21 项按配置跳过。含模拟模型选择、旧会话、损坏记录、编号范围、项目隔离、禁用来源、关闭历史和重复请求。 |
| `cargo test --workspace --locked live_geo_ -- --ignored --nocapture --test-threads=1` | 单独运行上一行跳过的两项 GEO 测试，均通过。[精确编号](../../apps/desktop/src/models/tests/automatic_pagination/continuation/index_comparison/datasets/geo.rs)验证 GSE100 和下轮链接回放。[按主题换库](../../apps/desktop/src/models/tests/automatic_pagination/continuation/index_comparison/datasets/followup/requery.rs)从模拟的 DataCite 结果出发，向真实 GEO 查询 single-cell，再禁止联网回放。 |
| `node --test apps/desktop/tests/terminal-ui.test.cjs` | 78 项通过，使用独立的测试浏览器。覆盖连接目录、开关和既有聊天交互。 |

这两项联网测试没有调用付费对话模型。对“哪几条符合某个条件”一类需要模型理解的追问，[固定响应测试](../../apps/desktop/src/models/tests/automatic_pagination/continuation/index_comparison/datasets/followup.rs)验证了模型可见的依据和程序如何处理输出，尚未测定特定供应商的真实语义识别率。

## 下一步的优先顺序

1. **接通课题工作台与聊天的结果引用。** [联合检索](../../apps/desktop/src/research/discovery/mod.rs)已有独立记录。建议在任务完成时把项目、会话、课题版本和结果批次一起绑定到聊天，按批次读取。验收时先查 A，再联合检索 B，随后追问「这些的链接」，不能误回 A。
2. **在有证据时补充跨库关联。** 目前每条记录保存一个主地址。后续可让同一条记录保存多个带出处的地址，分别标注系列、仓储 DOI、论文和文件。只有来源显式声明对应关系且能复核时才合并。
3. **扩展 GEO 分页及对话评测。** 目前 GEO 每个方向只取首页，最多五条。可按每库游标扩展，并用脱敏真实语句分别统计选库准确率、原编号保留率、无依据链接数及离线误联网次数。固定响应的测试不能替代真实模型评测。

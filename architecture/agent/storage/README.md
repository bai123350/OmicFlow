# 科研 Agent 的 SQLite 与文件存储设计

从报告里的“准确率 84%”反查，应能看到用了哪个字段、文件来自哪台服务器和哪个目录、由哪一次 tmux 作业取得。从某份输入数据正查，也应能找出哪些比较和报告受它影响。这两条查询决定了表之间的关系。

桌面版 0.6.0 的 v5 会话基础库有 **18 张表**。科研计划、指标证据和报告交付分别由 `mixed_plans`、`metric_artifacts` 和 `research_report_exports` 关联到任务。候选 v6 另含 **15 张科研表**，合计 33 张。其中两张沿用 Local Deep Research 的论文与检索记录关系，一张采用 MLflow 的实验参数结构。候选科研表在临时库中验证。[现有表逐项说明](current.md) · [候选建表 SQL](schema.sql) · [迁移与文件管理](lifecycle.md)

## 借鉴了哪些科研项目

FOREST 的实际数据库将研究运行、工具调用、目标合同版本和科研结论分别建表。Kagent 采用这个分工，给执行动作增加到既有 tmux 账本的唯一外键。AiiDA 的计算输入、输出有方向和角色，Kagent 据此区分“使用了文件”和“产生了文件”。PaperQA 的论文、片段、问题证据三层模型用于区分 DOI 与实际引文。Optuna 的试验与指标模型用于区分独立试验、最终指标和中途读数。适配对照和源码链接见[上游表与数据模型](references.md)。

## 实体关系

```mermaid
erDiagram
    research_runs ||--o{ research_plans : versions
    research_plans ||--o{ research_steps : contains
    research_steps ||--o{ research_dependencies : endpoints
    research_steps ||--o{ research_actions : schedules
    jobs o|--o| research_actions : executes
    research_actions ||--o{ research_params : records
    research_runs ||--o{ research_events : records
    research_actions o|--o{ research_events : observed
    research_actions ||--o| research_model_calls : describes
    research_model_calls o|--o{ research_actions : proposes
    research_actions ||--o{ research_artifacts : produces
    research_artifacts o|--o{ research_artifacts : imported_from
    research_papers ||--o{ research_paper_appearances : found
    research_artifacts ||--o| research_paper_appearances : identifies
    research_actions ||--o{ research_action_inputs : consumes
    research_artifacts ||--o{ research_action_inputs : supplies
    research_artifacts ||--o{ research_evidence : locates
    research_actions ||--o{ research_evidence : extracts
    research_artifacts ||--o{ research_claims : report
    research_claims ||--o{ research_claim_evidence : cites
    research_evidence ||--o{ research_claim_evidence : explains
```

## 新表字典

列名、可空性、索引和约束的完整定义在 [schema.sql](schema.sql)。时间字段统一使用 UTC Unix 秒。任务、动作、产物与证据的稳定 ID 由写入者生成。JSON 只用于版本化的参数、合同和附加说明，关系键和常用检索字段单列。

| 表 | 一行代表什么 | 键、关系与主要读法 |
|---|---|---|
| `research_runs` | 一次科研任务运行 | `id` 为主键，`request_key` 唯一，用来识别对话重发。`version` 用于比较并更新，`active_plan_rev` 必须是本次运行已有的版本。`parent_run_id` 标识从已结束任务派生的新运行。`budget_json` 保存预算及用量。 |
| `research_plans` | 一版研究目标和验收条件 | 主键 `(run_id, plan_rev)`。写入新修订再移动运行的活动指针，两步同事务完成。旧证据仍然指向原修订。 |
| `research_steps` | 该版计划的一个步骤 | 主键 `(run_id, plan_rev, step_no)`，具名的 `step_key` 在该修订内唯一。合同含执行角色、范围、工具能力、输入及预期产物。新建有未满足依赖的步骤显式写 `waiting`。 |
| `research_dependencies` | 某步骤需要哪一个前置步骤 | 两端复合外键均指向同一运行、同一计划。要求 `requires_no < step_no`，计划按拓扑顺序分配编号，可并行的步骤无需相互依赖。 |
| `research_actions` | 某一步里的一个逻辑动作 | `id` 唯一，`(运行, 修订, 步骤, action_key)` 唯一。稳定的动作键含该阶段的绑定或槽位及有意尝试号。相同键要比对工具、版本和参数后才能复用。远端动作必须引用唯一的 `jobs.operation`，状态取自原作业。其余动作使用本表的状态。 |
| `research_params` | 某次实验实际使用的一个具名参数 | 主键 `(action_id, key)`，值为文本。A、B 两台服务器各有自己的动作，可以分别记录 `seed=42` 和 `seed=7`。参数来自工具确认的配置或产物。研究步骤的启动请求仍保存在 `research_actions.args_json`。 |
| `research_events` | 驱动已接收的一次可重放事件 | 主键 `(run_id, seq)`，`(run_id, event_key)` 防止重投。按序号向对话视图补发事件。验收事件记录规则版本、证据 ID、判定与缺项。普通日志沿用原有输出游标。 |
| `research_model_calls` | 一次模型动作的调用清单 | 每个模型动作一行。记录实际供应商、模型、可用的供应商请求编号、结束原因及 token 用量。上下文清单记录范围、材料引用、偏好版本、Skill 版本和预算。由该次模型提议的动作通过 `proposed_by` 关联，可带原始 `tool_call_id`。同一提议可派到多台主机，每台保留自己的作业编号。 |
| `research_artifacts` | 一份带来源的资料、数据或报告 | 主键 `(run_id, id)`，必有同运行的产出动作。`output_key` 是动作内的输出槽，例如 `baseline.csv` 或规范 DOI。同一内容可有多个逻辑产物。位置分托管内容、远端相对路径、DOI、外部 URI。可用时记录 SHA-256、长度和媒体类型。 |
| `research_papers` | 本机书目库里的一篇论文 | 独立内部主键，DOI、arXiv ID、PMID 各自可空且唯一。题名和作者随书目元数据保存。没有可靠标识的同名论文可以分别建档。 |
| `research_paper_appearances` | 某次任务取得的一条论文来源 | 主键 `(run_id, artifact_id)`，关联该任务的 `paper` 产物及其书目身份。跨任务可以引用同一篇论文。检索动作与时间从对应产物回查，页码与摘录保存在该任务的 `research_evidence`。 |
| `research_action_inputs` | 某动作消费某产物时的角色 | 主键 `(run_id, action_id, role, artifact_id)`，两端都在同一次运行。角色可区分数据集、基线和方法依据。反向索引支持“换了这份数据，哪些动作受影响”。 |
| `research_evidence` | 从一份产物取得的一条具体观察 | 主键 `(run_id, id)`。分别关联被读取的产物与本次提取证据的动作，同一论文可被不同子问题再次取证。类型分书目、原文摘录、数值指标。`locator` 记录页段或表格行列。指标值用数值列，单位未知可空。指标元数据记录数据划分、样本数、平均方式、最终或中间读数。 |
| `research_claims` | 报告中的一项可核查结论 | 主键 `(run_id, id)`。带类型的外键只允许关联本次运行中类型为 `report` 的产物。一份报告可以包含多项结论。 |
| `research_claim_evidence` | 一条证据怎样影响一项结论 | 复合主键包含结论、证据和关系。可选 `supports`、`contradicts`、`limits`，保留反例和适用边界。同一来源可用于多个结论。 |

## 读写路径

**创建与恢复。** 在单例聊天库中，发送请求时保留 `request_key`，同键重发先校验原目标。恢复读取非终态运行、活动计划和未完成步骤。任务序号与聊天的 `conversation.revision`、作业的 `jobs.version`、日志读取版本各自独立。一次状态转换在 `BEGIN IMMEDIATE` 内检查事件幂等键、按期望版本更新运行、保存同序号事件及操作意图。任一条件失败则整个事务回滚。外部调用在提交后发生。远端意图与既有作业行必须由同一连接、同一事务创建。各动作独占一次数据库领取，已领取远端动作重启后只观察原操作。[现有派发协议](../loop/servers.md)

**选机依据。** 步骤合同写入所需资源、允许的节点角色和工作目录。每次派发在 `research_events` 保存一份决策快照，包括候选主机、采样时间、可用内存、CPU 使用率、在途作业数、预检结果和选中原因。Windows 本机只接受文献类工作。桌面退出后的采样空档保留为未知，重启后以新采样作决策。历史快照用于回答“当时为什么选了这台服务器”。逐次监测读数继续由监测模块管理。[采样与调度规则](../loop/servers.md)

**本机检索论文。** 写入者规范化源标识，在同一事务查找匹配的论文、登记本次取得的产物并关联两者。若多个标识指向不同书目记录，保留本次来源，待核对后再建立关联。阅读报告从当前任务获准使用的产物和证据进入书目库。同一 DOI 在其他项目出现过，并不赋予读取那些项目中摘录或 PDF 的权限。

**模型、Skill、MCP 与记忆。** 模型选项保留在 `chat_model_preference`，实际消费记入 `research_model_calls`。未知用量为空。首期捆绑 Skill 的名称、版本和摘要写入对应动作的工具版本及上下文清单。MCP 工具使用稳定的“服务标识、工具名、版本”并记录已筛选参数和证据来源。项目偏好由 `project_preferences(host, workdir)` 管理，多条具名记忆由 `agent_memories(host, workdir, name)` 管理。当前模型请求按作用域读取有效记录，候选持久清单只登记其键与版本。SSH 身份和供应商密钥由配置层管理。[上下文](../context/README.md) · [记忆](../memory/README.md)

**跨实验复用基线。** 在新运行中显式导入获准使用的既有产物，为它分配当前运行的 ID 和导入动作。复合外键 `(origin_run_id, origin_artifact_id)` 保留原始出处，原记录被引用期间受删除保护。托管快照可共用相同摘要。远端数据需经新动作核对绑定与内容版本，再登记本次取得的文件。后续步骤只使用本次运行的产物 ID，因此能区分有意引入的基线和串入其他任务的证据。

**报告溯源。** 下面的查询以运行和结论为条件，保留尚缺证据的草稿行。对于远端来源，还会返回真实的主机、工作目录和操作编号。对聚合文件可进一步沿 `research_action_inputs` 展开到原输入。

```sql
SELECT c.claim_text, link.relation, e.kind, e.locator AS evidence_at,
       e.value_num, e.unit, f.storage, f.locator AS source, f.sha256,
       j.host, j.workdir, j.operation
FROM research_claims AS c
LEFT JOIN research_claim_evidence AS link
  ON (link.run_id, link.claim_id) = (c.run_id, c.id)
LEFT JOIN research_evidence AS e
  ON (e.run_id, e.id) = (link.run_id, link.evidence_id)
LEFT JOIN research_artifacts AS f
  ON (f.run_id, f.id) = (e.run_id, e.artifact_id)
LEFT JOIN research_actions AS a
  ON (a.run_id, a.id) = (f.run_id, f.source_action_id)
LEFT JOIN jobs AS j ON j.operation = a.job_operation
WHERE c.run_id = :run_id AND c.id = :claim_id;
```

**数据库与验收器各自负责什么。** 外键约束任务作用域、动作类型和报告类型，唯一键防重复，拓扑编号排除步骤依赖成环。Rust 写入器核验状态转换、不可变修订、工具授权、文件来源和关联的先后顺序。新动作只能消费已存在且验收允许的产物，完成后登记输出，防止循环引用。验收器检查“证据是否足以支撑结论”。只有 DOI 的记录可交付书目清单，缺少单位的指标可以入库，但不能据此发布跨组排名。[科研验收规则](../loop/research.md)

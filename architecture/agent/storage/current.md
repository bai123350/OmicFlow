# 桌面端数据结构（SQLite v5）

桌面程序在应用本地数据目录创建 `conversation.sqlite3`，也可用绝对路径环境变量 `KAGENT_DATA_DIR` 指定其父目录。桌面启动时打开会话库和项目索引，设置 WAL、`synchronous=NORMAL`、外键约束和 3 秒忙等待。启动工作器前按 `user_version` 迁移会话库，此后阻塞线程复用每个库自己的连接。[数据目录](../../../apps/desktop/src/main.rs) · [建库入口](../../../apps/desktop/src/storage/schema.rs)

作业调度、日志观察、跨节点步骤和模型决策在启动时先检查已保存的任务。本进程提交队列变更后唤醒工作器，有延迟任务时按持久化的重试时间或租约到期时间复查。空队列每 60 秒复查一次，以发现其他桌面进程提交的更改。[工作器唤醒](../../../apps/desktop/src/storage/workers.rs)

## 表与读写责任

启动时在会话库检查或创建 `desktop_chat_sessions(id, title, snapshot)`。首个会话沿用原来的 `conversation` 记录。`snapshot` 为 NULL 的一行标记当前会话，部分唯一索引 `desktop_chat_session_active` 约束该标记。切换时在同一事务里保存原会话、恢复目标对话上下文并递增版本。[会话读写](../../../apps/desktop/src/storage/sessions.rs)

`research_journal_entries(id, session_id, project, body, created_at)` 保存[课题日志](../research-desk.md)。按项目路径和会话分组，以该组最新的自增编号作为追加时的预期版本，时间为 UTC。正文 JSON 包含记录类型、人工填写的文本、关联项类型与编号和标题。普通清空操作保留日志，单独勾选删除时在同一事务中清除当前会话所有项目的日志。删除会话行时外键级联删除。原始文献和运行由各自的表或回执保存，失效引用保留标题。[日志读写](../../../apps/desktop/src/storage/research_journal.rs) · [清空事务](../../../apps/desktop/src/storage/chat.rs)

读取模型设置时还会按需增加 `desktop_model_catalog(selection TEXT PRIMARY KEY)`。每条 JSON 记录包含手动添加的供应商、模型 ID，以及自定义连接的规范化基础地址。「保存并使用模型」在同一事务内登记模型并更新 `chat_model_preference`。模型密钥单独存入 Windows 凭据管理器。[模型设置读写](../../../apps/desktop/src/models/picker.rs)

科研设置使用启动时初始化的 `desktop_research_settings(section TEXT PRIMARY KEY, settings TEXT NOT NULL)`。`agent` 保存应用默认的最大迭代次数，`literature`、`report` 分别保存检索默认值与导出偏好。缺少对应行时使用默认值。单次覆盖只随任务传入。本次实际轮数、上限、工具调用数和停止原因随会话回执的 `agent_run` 保存，旧回执可以缺少此字段。[科研设置读写](../../../apps/desktop/src/storage/research_settings.rs) · [会话结构](../../../crates/kagent-core/src/chat.rs)

会话库初始化时检查或建立 `jobs_terminal_host` 索引，兼容既有 v5 数据库。终端按主机和辅助程序路径查找最近八个已启动或已有退出码的操作，以便找回轮询间隔内已经退出的 tmux 作业。

项目首页在同一应用数据目录使用独立的 `projects.sqlite3`。其中的 `recent_projects` 表保存 `id INTEGER PRIMARY KEY`、唯一的绝对目录 `path` 和显示名称 `name`。每次成功创建或打开文件夹时将它排在第一位，最多保留 32 条。淘汰记录只更新最近项目列表。科研文件保存在用户选择的本机文件夹，会话、远端任务和主机目录记忆继续使用下面的会话库。[项目登记实现](../../../apps/desktop/src/projects/mod.rs)

以下主键和唯一约束以新建的 v5 数据库为准。

| 表 | 键与主要字段 | 写入、读取与生命周期 |
|---|---|---|
| `conversation` | `id INTEGER PRIMARY KEY CHECK(id=1)`，`revision`、`body` | 会话写入者通过期望版本更新 JSON。保存最近 16 轮、关注主机、指标、最近任务及本会话各项目最近创建的科研计划编号。清空时写入 `{}` 并增加版本，阻止迟到回复覆盖。 |
| `desktop_chat_archive` | `id`、`session_id`、`turn` | 回合移出最近 16 轮时，在同一事务内按顺序保存原文。桌面历史和报告导出读取该会话的归档及最近问答。清空会话时一并删除其归档。 |
| `research_report_exports` | 主键 `request_id`，绑定 `session_id, project, task_id, question`，记录 `pending_markdown, sha256, byte_count` | 写文件前保存选定计划的报告正文。交付成功后清掉待写正文并保存摘要，和聊天回执一起提交。相同请求重放时按摘要核对磁盘文件。清空会话会删除该会话的导出绑定，已交付的项目文件可继续使用。[建表 SQL](../../../apps/desktop/src/storage/sql/report_exports.sql) · [交付事务](../../../apps/desktop/src/storage/report_exports.rs) |
| `job_requests` | `id TEXT PRIMARY KEY`，`turn` 可空 | 调度器保存原始分配回复。相同请求编号和用户原文可重读已有回执。清空对话时保留编号，将回复置空，防止旧请求重新派发。 |
| `workflow_contracts` | `id TEXT PRIMARY KEY` 对应请求编号，`hosts` 为 JSON 主机名单，`step_count >= 1` | 调度器对已绑定的作业批次写入范围，后续按主机名单核对每一步的回执。 |
| `workflow_steps` | 主键 `(request_id, ordinal)`，`ordinal >= 1`，`batch_id` 唯一 | 保存一个请求的步骤顺序与内部批次编号。第一步使用请求编号，后续步骤使用 `请求编号/序号`。 |
| `workflow_events` | `seq` 为全局递增序号，`(operation,version)` 唯一，按 `(task_id,seq)` 查询 | 在作业写事务中记录意图或状态改变。事件包含主机、目录、步骤、退出码和 UTC 毫秒时间。旧版作业首次生成 `legacy_snapshot`，时间留空；同状态轮询不产生新事件。随原作业清理。[建表与触发器](../../../apps/desktop/src/storage/sql/workflow_events.sql) |
| `mixed_plans` | `id` 对应对话请求，保存公开检索词 `topic`、研究目标 `goal` 和本机项目目录 `project` | 和对话回执一起创建。读取旧任务时用原检索词作为目标。 |
| `research_controls` | `plan_id` 主键，状态为 active、paused、cancelling、cancelled，独立保存控制修订号 | 没有干预过的任务按 active、修订 0 读取。暂停和取消在领取新工作时原子核对。 |
| `research_control_events` | 主键 `(plan_id,revision)`，含动作、补充正文、UTC 毫秒时间与唯一请求号 | 同一事务推进控制修订并追加事件。已发出的模型回复失效，SSH 作业仍按原编号确认。重复请求可取回收据，重启可重建历史。[任务控制 SQL](../../../apps/desktop/src/storage/sql/control.sql) |
| `research_decisions` | 每个计划最多一行，主键 `plan_id`。保存修订号、模型、决策检查点、领取令牌及到期时间、待复核标记 | 检查点包含轮数及上限、已放行步骤、必需指标列、当前澄清问题和历史回答。回复须匹配领取令牌、当前修订及证据。更换任务模型保留同一检查点。[决策表与变更触发器](../../../apps/desktop/src/storage/sql/decision.sql) |
| `mixed_steps` | 主键 `(plan_id,ordinal)`，保存步骤类型、主机、目录、辅助程序、依赖、书目证据及远端操作引用 | 本机只领取书目步骤，远端按操作 ID 关联作业记录和最后回执。汇合步骤按全部依赖计算状态。目录写入冲突在领取作业时检查。[跨节点计划 SQL](../../../apps/desktop/src/storage/sql/mixed.sql) |
| `jobs` | `operation TEXT PRIMARY KEY`，`UNIQUE(request_id, host)`。保存 `helper`、`workdir`、`kind`、`fingerprint`、`reason`、`state`、`detail`、`output`、`exit_code`、`version`、`next_poll` | 每行代表某一步在一台主机上的一次操作。这里的 `request_id` 保存步骤的 **batch_id**。工作者条件领取，按原操作编号恢复，按版本保存观察结果。 |
| `job_log_progress` | `operation TEXT PRIMARY KEY NOT NULL`，`stdout_cursor`、`stderr_cursor` 为独立 JSON 游标，另有 `version, status, detail, next_poll, failures, dropped` | 证据采集器按游标续读。一次事务更新游标、半行状态和发现记录。作业终态与日志采集完成可在不同时间到达。 |
| `metric_artifacts` | 主键 `operation`，同存 `request_id, host, helper, workdir, fingerprint, output, capture` | 一次已成功的绑定指标作业对应一行。`capture` 保存实际指标文件和清单的摘要、解析的清单与采集问题。第 2 版清单可附上划分文件摘要、选中样本的集合摘要、数量或采集错误。旧行按原格式读取。读取时与当前计划的原作业逐项匹配，删除作业触发 `metric_artifact_forget` 清理该行。[表和触发器](../../../apps/desktop/src/storage/sql/metric_artifacts.sql) · [关联与验证](../../../apps/desktop/src/storage/artifacts.rs) |
| `job_findings` | `id INTEGER PRIMARY KEY`，`UNIQUE(operation, stream, start_offset)`，另有 `end_offset`、`kind`、`excerpt` | 对话诊断和任务回执读取关键行。每操作保留最前 32 条、最后 32 条和中间至多 64 条，裁减数量累计在 `job_log_progress.dropped`。 |
| `project_preferences` | `PRIMARY KEY(host, workdir) WITHOUT ROWID`，`value` 为 1–1024 个 UTF-8 字节，`version`、`updated_at_unix` | 显式记忆指令新增、覆盖或撤回项目偏好。在同一事务中写入对话与递增版本，模型讨论按精确主机和绝对目录读取。 |
| `chat_model_preference` | `id INTEGER PRIMARY KEY CHECK(id=1)`，`selection` 为 JSON | 桌面模型选择器读写已选供应商与模型。尚未手动选择时可无记录。清空对话后继续沿用。 |
| `agent_memories` | 主键 `(host, workdir, name)`，正文 `value`、版本 `version`、时间 `updated_at_unix` | 每条记录是用户为项目命名的一条记忆。按名称更新和撤回。`agent_memories_recent` 支持按项目取最近更新的条目供讨论使用。[建表 SQL](../../../apps/desktop/src/storage/sql/named_memories.sql) |

对话数据、作业、日志和偏好分别有独立的读写入口。[会话结构](../../../crates/kagent-core/src/chat.rs) · [作业账本](../../../apps/desktop/src/storage/jobs.rs) · [日志读写](../../../apps/desktop/src/storage/evidence.rs) · [项目记忆](../../../apps/desktop/src/agent/memory.rs) · [模型选择](../../../apps/desktop/src/models/picker.rs)

## 关联、索引和清理

- **实际关联路径。** `job_requests.id → workflow_contracts.id → workflow_steps.request_id`，再经 `workflow_steps.batch_id → jobs.request_id` 连接到各主机操作。视图 `agent_jobs` 通过左连接派生 `task_id, step_index, step_count`，以 `jobs.rowid` 作排序列 `seq`。没有步骤映射的旧作业按原请求编号和单步骤显示，持久引用使用 `operation`。[工作流表与兼容视图](../../../apps/desktop/src/storage/sql/workflow.sql)
- **访问路径。** `jobs_poll(state,next_poll)` 支持轮询作业，部分索引 `job_log_due(next_poll) WHERE status <> 'complete'` 支持日志调度，`job_finding_order(operation,id)` 支持按操作读取关键行。`job_log_enroll` 在插入作业时初始化日志进度，`job_log_forget` 在删除作业时清理进度和摘录。其余逻辑关系依靠事务、唯一键和应用层校验维护。[证据 DDL](../../../apps/desktop/src/storage/sql/evidence.sql)
- **实际删除范围。** 清空对话按 `agent_jobs.task_id` 分组。仅当整组作业均为 `succeeded/failed/blocked` 时删除该组，随后清理无作业的步骤和空合同。含 `unknown` 或其他在途状态的组保留全部前置作业。项目偏好独立撤回，选定模型继续保留。新增证据、产物或实验来源若要跨清空保留，应拥有独立于可清理作业行的身份与留存规则。[清理实现](../../../apps/desktop/src/storage/chat.rs) · [依赖与清理回归](../../../apps/desktop/src/storage/jobs/workflow_tests.rs)

## 升级和文件边界

0.5.0 在已有 v5 库上增量创建 `metric_artifacts` 及清理触发器。旧作业保留原统计，缺少匹配清单的指标显示证据不足。回放从同一份本机数据库快照读取步骤、干预、日志与指标证据。实际 CSV 留在远端，报告文件由用户在所属项目中显式导出到 `reports/科研报告-<正文 SHA-256>.md`，可独立保留。[计划快照](../../../apps/desktop/src/storage/control.rs) · [报告写入](../../../apps/desktop/src/projects/delivery.rs)

升级采用 `BEGIN IMMEDIATE` 并在获得写锁后再次读取版本。v0 初始化对话、作业和日志，v0/v1 补工作流与项目偏好，v0–v2 补模型选择。v0–v3 在同一事务内新建独立的空记忆表、建立索引并升为 v5。项目偏好继续按原主键读取。v4 已用于早期科研设计验证，桌面识别到该版本会停止打开该文件。高于 v5 的版本同样拒绝写入。[兼容迁移与 v3 回归](../../../apps/desktop/src/storage/chat.rs) · [v1 作业回归](../../../apps/desktop/src/storage/jobs/workflow_tests.rs) · [v2 模型回归](../../../apps/desktop/src/models/picker.rs)

SSH 主机清单保存在会话库的 `desktop_research_settings` 表（`fleet_hosts`）。每个数据目录的数据库首次读取时可导入旧 WebView 清单。旧清单保留为只读迁移来源，当前数据库已有主机设置（包括空清单）时以数据库为准。最近采样时间与监测空档仍保存在 WebView 中。远端辅助程序在 `KAGENT_STATE_DIR` 或默认 `~/.local/state/kagent/jobs` 下按操作编号分目录，保存 `request.json`、`launched.json`、`receipt.json` 及 `stdout.log`、`stderr.log`。当前跨节点指标作业可将实验依据随 `receipt.json` 传回，书目证据随研究步骤保存。论文全文、通用产物及报告逐项引证的关系见候选科研表设计。[主机配置](../../../apps/desktop/ui/features/fleet/fleet.js) · [远端作业文件](../../../remote/kagent_tmux.py) · [候选科研表](README.md)

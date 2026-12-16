# Kagent 项目指南

Kagent 是一个用 Rust 编写的科研任务 Agent。用户在常驻对话框里描述研究目标、工作目录和期望结果。Windows 本机负责检索公开书目、整理已有文献，符合条件的 Linux 服务器执行计算步骤。Agent 在对话中返回来源、执行节点、进度和结果。

桌面程序运行期间持续巡查全部启用的服务器，退出或休眠期间标记监测空档。仓库首页按功能列出源码位置，本文记录已实现的架构和后续阶段的验收场景。本地设计草稿放在 Git 忽略的 `docs/` 中。[项目目录与开发入口](README.md) · [Agent 运行时设计](#agent-运行时设计) · [实现顺序与回放验收](#7-实现顺序与回放验收)

## 开发顺序

第一阶段交付 Rust 桌面端，优先验证从科研需求到可复查结果的完整流程。后续服务器命令行复用相同的任务规划、节点选择、执行、回执和模型接入逻辑。

## 多服务器管理与巡查

- 同时维护多台服务器的连接。每台服务器单独记录连接状态、正在执行的任务和最近一次巡查时间。用户切换查看对象时，其他服务器上的任务继续运行。
- 自动巡查已配置的服务器。展示主机名、操作系统、架构、CPU 型号与核心数、内存总量与可用量、工作目录所在磁盘的可用空间、当前负载，以及 GPU 型号与可用显存（如有）。动态指标附采集时间，采集失败时标明原因。
- 分配任务前，根据需求检查服务器是否在线、工作目录是否可用、软件环境和硬件资源是否满足要求。多个候选均符合时，再结合当前负载和已有任务选择，并说明选择依据。没有合适的服务器时，列出未满足的条件。

**已实现的 Linux 资源巡查。** 每个订阅主机由 Rust 后台独立采样，订阅建立时立即读取，此后每 15 秒读取一次。通过已有 SSH 身份运行固定的只读 procfs 探针，在本机 Rust 端计算 CPU 使用率、内存总量及可用量、1 分钟负载均值。第一次采样、服务器重启或中断恢复后，CPU 使用率需要等两次有效计数。监测不依赖模型、tmux 作业或终端辅助程序。[Linux procfs 字段](https://docs.kernel.org/filesystems/proc.html)

同一主机的订阅共享一个采样循环，全局最多 16 个探针在途，单次采样限时 5 秒。失败保留最近的读数及其时间，连续三次失败标记采集通道不可达，超过 45 秒标记数据陈旧。最后一个订阅释放后停止采样。Tauri 持有共享巡查状态，窗口只读取快照；最小化期间巡查仍运行。定时器采用 Tokio 的 `Skip` 策略，错过的周期不逐个补发。依赖用法通过 Context7 查阅了下列上游文档。[Tokio 定时器](https://docs.rs/tokio/latest/tokio/time/enum.MissedTickBehavior.html#variant.Skip) · [Tauri 状态管理](https://v2.tauri.app/develop/state-management/)

## Windows 本机监测与任务分工

- Windows 桌面端启动时自动订阅本机。标题栏常驻本机入口，展开可查看 CPU、可用逻辑处理器数、物理内存和采样状态。最小化时继续采集，退出或休眠期间记录监测空档。多处理器组设备暂缺整机 CPU 百分比，磁盘与 GPU 指标列入后续探针。
- 本机可以整理指定目录中的论文和书目，按启用的数据库检索、读摘要、追踪引文，并生成附来源编号的文献总结。读者可从保存的总结重开当时归档的证据。每条记录能支持的结论取决于实际取得的题录、摘要或原文片段。
- Windows 本机负责麦克风输入、语音识别和朗读。语音检索和讨论复用桌面对话入口，按项目与会话核对最终转写，不调用命令钩子。只有说出“运行已锁定的两组比较”且当前课题的输入和登记流程均唯一匹配时，才能用语音启动该计算。[语音使用和数据去向](architecture/agent/research-desk.md#不打字怎样追问)
- 联合检索与自动复核共用[课题队列](apps/desktop/src/storage/studies/worker.rs)。桌面和独立进程按同一课题版本领取任务。归档发生变化时，[验证模块](apps/desktop/src/storage/studies/validation.rs)追加预测、对照和变化简报。[使用示例及后台进程](architecture/agent/study-workflow.md)
- 训练、本地模型推理、仿真、批量数据处理等计算任务仅调度至符合条件的远端服务器。调度器按实际步骤和工具能力过滤候选，执行前再次校验。本机空闲、手动选机或远端全部离线都不能放宽此规则；没有合适的远端时，计算步骤保持待分配。
- 混合任务按步骤分配，例如本机整理文献，远端运行实验，本机取得经授权的结果后撰写总结。未能判定用途的步骤先澄清或拆分，再决定执行位置。

## 远程任务执行

- 接收工作目录和任务需求后，在候选服务器上解析并校验该路径。将选定的服务器、远程工作目录和任务绑定，后续操作始终使用该任务的执行上下文。
- 所有任务命令都以指定的远程目录作为工作目录。目录不存在或权限不足时，报告目标服务器、路径和具体原因，避免误在本机或其他目录执行。
- 桌面端按任务展示目标服务器、工作目录、执行进度、命令输出和最终结果。连接中断时，标明执行状态是否可确认，重连后先核实原任务状态，避免重复执行。

### 服务器终端与实时输出

- 在每台服务器上，Kagent 开启的用户终端和作业命令都在专属 tmux 会话中运行。绑定使用服务器 ID、执行账号和操作 ID。SSH 负责传输、启动 tmux 和读取状态。缺少 tmux 时将该节点标记为无法执行终端作业。
- 断开查看或 SSH 掉线时让作业继续运行。正常结束或失败后，先保存原始退出码和剩余输出，再让作业窗格退出，关闭该操作自己的会话；其他任务和用户会话继续运行。意外失去会话且无终态回执时显示“待核对”。
- Agent 在作业运行期间接收 stdout、stderr、新的字节偏移和关键错误提示。stderr、警告或含 error 的文字触发即时关注，终态以回执和产物验收为准。重连从已确认偏移续读。作业自身缓冲的输出从其实际写出时开始跟踪。
- 在已配置的 Linux 账号上，远端辅助程序以 `python3 remote/kagent_tmux.py start OP /absolute/workdir PROGRAM [ARG ...]` 启动非交互前台作业，以 `follow OP [STDOUT_OFFSET STDERR_OFFSET]` 跟踪同一操作。Rust 入口 `job_output::follow_output` 将跟踪通道转成逐块事件。
- 工作台第一栏固定显示本机操作。进入项目时用 Windows PowerShell 查询工作目录，「列文件」列出最多 64 个名称。由对话触发的本机文献盘点和 Crossref 检索标记为「科研工具」。桌面进程在内存中保留最近 96 项操作，每条输出约 8 KiB，界面按发起操作的本机项目目录显示记录。
- 每台远端服务器各有一个只读 tmux 栏，同时显示作业命令、工作目录和屏幕输出，可见终端每次读取结束约两秒后刷新。收起抽屉、切换到其他主机或隐藏窗口会暂停对应终端的 SSH 快照，后台资源采样继续运行。桌面按主机与辅助程序路径提供最近八个已启动或有退出码的操作编号。新版辅助程序可从匹配的回执及日志找回轮询间隔内已退出的科研作业，显示输出末尾和退出码。旧版辅助程序继续提供实时画面。空闲或失联时保留已看到的末屏。完整日志通过 `follow` 查看。

**运行桌面终端。** 在项目根目录运行 `cargo run --locked -p kagent-desktop`。连接使用 Windows OpenSSH，先在同一账号下确认目标主机指纹并配置可非交互登录的 SSH 密钥或代理。非默认端口、跳板机等可写在 OpenSSH 配置的主机别名中。将本版本 `remote/` 下的 Python 文件放在服务器同一目录，包括用于汇总实验数据的 `kagent_metrics.py`，作业和查看器使用同一远端账号及状态目录。在窗口中选择“添加服务器”，输入别名或 `user@host`，填写远端 `kagent_tmux.py` 的绝对路径或相对登录目录的路径。继续添加服务器即可并排查看。

## 多模型接入

在「设置 → 模型」选择供应商，保存密钥，填写账户可用的文本对话模型 ID，然后点击「保存并使用模型」。对话输入框右下角可按服务商、模型名称或地址搜索和切换。首次打开菜单或刷新时查询已配置的模型目录；服务未开放模型列表时，可在设置里手填 ID。Anthropic 使用 Messages，其他连接使用 OpenAI 兼容的 Chat Completions。模型须能按提示返回有效的 JSON 科研提案。图像、语音、向量及只提供 Responses API 的模型不在此协议范围内。[Anthropic Messages](https://platform.claude.com/docs/en/api/messages/create) · [Gemini 兼容接口](https://ai.google.dev/gemini-api/docs/openai)

| 连接 | 也可通过启动环境提供的凭据 |
|---|---|
| OpenAI、Anthropic、Google Gemini | `OPENAI_API_KEY`、`ANTHROPIC_API_KEY`、`GEMINI_API_KEY` |
| DeepSeek、通义千问、Kimi、智谱 GLM | `DEEPSEEK_API_KEY`、`DASHSCOPE_API_KEY`、`MOONSHOT_API_KEY`、`ZHIPUAI_API_KEY` |
| OpenRouter | `OPENROUTER_API_KEY`，模型 ID 保留服务商前缀 |
| 远端 Ollama、自定义兼容服务 | `KAGENT_OLLAMA_API_KEY` 或 `KAGENT_CUSTOM_API_KEY`，分别与匹配的 `KAGENT_OLLAMA_BASE_URL` 或 `KAGENT_CUSTOM_BASE_URL` 配对 |

使用自托管或其他兼容服务时，输入完整的 API 基础地址，例如 `https://models.example.org/v1/`。通过 SSH 转发访问远端推理时也可显式设置 `http://127.0.0.1:端口/v1/`。Windows 凭据管理器按内置供应商或自定义部署的完整基础地址保存密钥，优先使用已保存的凭据。不同基础地址可分别使用同名模型。无鉴权的自托管服务可以直接保存模型。[Ollama 兼容接口](https://docs.ollama.com/api/openai-compatibility) · [OpenRouter API](https://openrouter.ai/docs/api/reference/overview)

选择成功后，SQLite 保存供应商与模型 ID，重开应用或清空对话后继续使用。首次使用时可通过 `KAGENT_CHAT_PROVIDER` 和 `KAGENT_CHAT_MODEL` 指定默认值，已有用户手动保存的选择优先。云端讨论按发送时确认的模型调用，服务器采样、任务派发和回执查询由本机处理。[DeepSeek Chat](https://api-docs.deepseek.com/api/create-chat-completion) · [Anthropic Messages](https://platform.claude.com/docs/en/api/messages/create)

## Agent 运行时设计

科研循环设计说明任务状态、模型何时介入、远端操作如何恢复，以及如何验证最终结论。配套专题记录每项能力的现状与接入位置。[科研任务循环](architecture/agent/loop/README.md) · [服务器交互](architecture/agent/loop/servers.md) · [Skills](architecture/agent/skills/README.md) · [MCP](architecture/agent/mcp/README.md) · [记忆](architecture/agent/memory/README.md) · [上下文](architecture/agent/context/README.md)

### 已运行的 Rust 架构

运行中的 SQLite 表与候选科研表分别列出，数据库专题附实体关系、可执行 DDL、文件生命周期和升级回放。[当前数据字典](architecture/agent/storage/current.md) · [科研数据库设计](architecture/agent/storage/README.md)

| 层 | 产品入口与责任 |
|---|---|
| 对话驱动 | 桌面命令 `chat_send` 调用共享的 `respond`。`DesktopAgent` 实现会话读写、采样、项目偏好、本机调研、回执查询、任务分配和模型提案。[共享驱动](crates/kagent-core/src/agent/runtime.rs) · [桌面实现](apps/desktop/src/agent/service.rs) |
| 上下文与记忆 | 会话快照保留最近 16 轮、关注主机和指标，更早的问答按会话归档。最近一次任务回执单独保存。Agent 按主机、绝对目录与 16 KiB 预算装配讨论上下文，桌面在同一事务中更新用户偏好和会话版本。[会话](crates/kagent-core/src/chat.rs) · [记忆规则](crates/kagent-core/src/agent/memory.rs) · [桌面持久化](apps/desktop/src/agent/memory.rs) |
| 任务规划与选机 | 共享核心把明确指令解析成最多 8 个有序步骤，用采样和在途需求数选机。桌面逐主机预检工具，一个计划共享同一组目标主机和目录。[规划](crates/kagent-core/src/agent/workflow.rs) · [选机](crates/kagent-core/src/dispatch.rs) · [派发](apps/desktop/src/agent/dispatcher.rs) |
| 节点与工具 | Windows 本机读取原生 CPU 和内存计数。共享核心解析本机文献动作，桌面工具整理目录、查询 Crossref 并从元数据构造书目。远端工具由 `JobKind` 列出。[本机节点](crates/kagent-core/src/agent/node.rs) · [Windows 采样](apps/desktop/src/servers/windows.rs) · [科研动作](crates/kagent-core/src/agent/research.rs) · [工具实现](apps/desktop/src/research/) |
| 作业执行与恢复 | 核心定义 `JobBackend`、已落盘的启动意图、操作引用和回执。SQLite 原子领取作业后，通过 SSH 启动 tmux。恢复时凭原操作引用查询状态。[执行合同](crates/kagent-core/src/agent/execution.rs) · [SSH 实现](apps/desktop/src/servers/ssh.rs) |
| 任务账本与依赖 | 会话答复、主机名单、有序步骤和每项操作一起提交。某一步所有目标主机均返回匹配的退出码 0 后，下一步才排队。失败会阻止后续步骤，结果未知时继续等待。[作业存储](apps/desktop/src/storage/jobs.rs) · [SQLite 脚本](apps/desktop/src/storage/sql/) |
| 观察与验收 | Rust 按操作和字节偏移跟进两条输出流。`workflow::assess_workflow` 核对合同中每个“步骤、主机”的唯一回执、依赖顺序与退出码。桌面将结果和关键行送回对话框。[输出证据](apps/desktop/src/storage/evidence.rs) · [作业诊断](apps/desktop/src/agent/diagnosis.rs) |
| 调研迭代 | 每次模型决策计一轮，初始上限为 10。任务读取项目专属或继承的应用预算，再用发送框指定的轮数覆盖本次上限。检索页数和每轮可见的书目条数也在任务启动时确定。已收录的 DOI 沿用原编号，完整来源随最终回执保存。[循环代码](crates/kagent-core/src/agent/research_loop.rs) · [预算与停止条件](architecture/agent/settings/iterations.md) |

### 从一次提问追到工具回执

```mermaid
flowchart TD
    Q[桌面会话和项目] --> I[chat_send 绑定本次请求]
    I --> R[respond 解释普通提问]
    I --> T[指定的专家、工作流模板或外部 Agent]
    R --> L[文献工具目录和参数校验]
    R --> P[任务计划和节点分配]
    L --> S[数据库检索、读摘要、引文追踪]
    S --> C[合并来源、保存游标和检查覆盖范围]
    C -->|需要补查且预算允许| S
    C --> E[按已取得的证据生成文献总结]
    P --> J[已绑定的本地步骤或 SSH 远端作业]
    J --> A[按操作编号观察和验收]
    E --> D[SQLite 回执和项目产物]
    A --> D
    D --> Q
```

- **模型与工具的分工。** 普通提问进入共享 Rust 驱动器。明确的本地命令可直接执行，需要模型判断时由桌面适配器征询提案。文献工具目录从当前启用的数据库、MCP 和科研技能组装，执行前核对提案和参数。界面将各次真实工具调用挂到本次请求。[桌面路由](apps/desktop/src/main.rs) · [共享驱动](crates/kagent-core/src/agent/runtime.rs) · [工具目录与执行](apps/desktop/src/agent/service/automatic.rs)
- **怎样读多库检索记录。** 按主题搜题录、按编号读摘要、沿已有论文追踪引文是三种动作。一次 PubMed 主题检索加一次 OpenAlex 引文追踪，只能证明一个库做了主题检索。双库综述分别保存主库和补库的游标、剩余记录；分题综述还记录各分题进度。报告使用本轮可见的证据编号，用户可从会话内的总结重开当时的证据包。[分页](apps/desktop/src/agent/service/automatic/retrieval.rs) · [分题](apps/desktop/src/agent/service/automatic/subquestions.rs) · [检查点](apps/desktop/src/agent/service/automatic/checkpoint.rs) · [归档读取](apps/desktop/src/projects/literature_summary.rs)
- **重开会话后会继续哪一步。** 最新回执按本项目保存的进度显示「继续检索」「继续核对摘要」或「整理调研结果」。普通双库检索先用两库已经取回的题录补足篇数，仍有缺口才翻页。已收齐论文且报告生成失败时，可以沿用原编号重新整理。旧回执缺少可识别的阶段时显示「继续调研」。这个设计借鉴了 LangGraph 在检查点中记录下一步任务的做法。[桌面回执](apps/desktop/src/chat_receipt.rs) · [续查判断](apps/desktop/src/agent/service/automatic/continuation.rs) · [LangGraph StateSnapshot](https://docs.langchain.com/oss/python/langgraph/checkpointers#statesnapshot-fields)
- **三种编排各自负责什么。** 工作流模板按依赖层运行独立的文本分析。混合科研计划由后台驱动器推进登记过的检索、实验或指标步骤。远端执行器在操作落盘后派发作业，失联重开时先按原编号核对。桌面后台驱动依赖应用进程，已启动的远端 tmux 作业可独立运行。[模板执行器](apps/desktop/src/agent/templates/runtime.rs) · [混合计划](apps/desktop/src/agent/plans.rs) · [后台驱动](apps/desktop/src/agent/mixed.rs) · [作业生命周期](crates/kagent-core/src/agent/execution.rs)

例如发送“在所有服务器的 /srv/experiment 先盘点实验文件，再汇总实验指标”。如果有两台远端通过预检，界面会出现四张按步骤编号的回执。Windows 本机承担文献调研。追问“任务状态”可看整批验收数，问“node-a 刚才为什么报错”可查该主机各步的本地证据。已领取作业若在 SSH 确认前失联，重开桌面后按原操作 ID 查询。应用崩溃恰好发生在领取和发送之间时，缺少可验证的远端回执，界面会保留待核对状态。按 ID 查询异步结果参考了 Ansible 的实现，整批门槛使用 SQLite 展开合同中的主机名单进行核对。[Ansible 异步作业查询](https://github.com/ansible/ansible/blob/v2.19.0/lib/ansible/modules/async_status.py#L133-L165) · [SQLite JSON 表函数](https://www.sqlite.org/json1.html#jeach)

打开 Windows 桌面端即可询问“本机的 CPU 呢”。发送 `在本机的 "C:\papers" 整理文献目录` 会列出该目录直接包含的 PDF、BibTeX、RIS、ENW 和 NBIB 文件及数量。单次最多检查 512 个子项，显示最多 20 个文件名。结果会注明来源目录。

在对话框发送 `检索文献：graph neural networks`，桌面端将检索词和检索条件发送给 Crossref，无需配置模型密钥或连接服务器。默认最多列出五条附题名和 DOI 的书目。可在「设置 → 文献检索」将上限调为 1–20 条，限定出版年份、选择期刊或会议论文，或按出版时间排序。结果按来源实际提供的信息显示作者、年份和刊物。点击 DOI 可在系统浏览器打开原始条目。「报告与导出」可以把当前会话写入项目，供复查这些检索结果。阅读与核对全文需打开来源。[Crossref REST API](https://www.crossref.org/documentation/retrieve-metadata/rest-api/) · [科研设置设计依据](architecture/agent/settings/README.md)

项目偏好可通过“记住 node-a 的 /srv/project 的偏好：报告用中文”“查看 node-a 的 /srv/project 的偏好”“忘记 node-a 的 /srv/project 的偏好”管理。同一项目还可以保存多条命名记忆，例如“记住 node-a 的 /srv/project 的记忆「基线」：采用 baseline-v2”。明确发送“关于 node-a 的 /srv/project，怎样组织报告？”时，模型收到项目范围、当前偏好及预算内最近更新的命名记忆。普通聊天历史排除这些讨论。撤回会使仍在推理的旧回复无法保存。清空对话后仍可按原名称查询项目记忆。[查看与撤回示例](architecture/agent/memory/README.md)

### 对话框是桌面 Agent 的入口

打开项目后，左侧提供会话、科研工具、扩展清单和设置入口。右侧上方显示本机与远端节点的终端，下方常驻科研对话。发送 `PubMed摘要：33241247` 可获得带 PMID 的摘要。对话也可按阅读目的选择「论文精读」「方法审读」或「论文对读」，由当前模型解读所给材料。「论文筛选」通过侧栏或显式指令进入，根据所给标准和论文原文给出筛选建议。内置技能与 PubMed 默认启用，用户可分别在 Skills 和 MCP 设置页关闭。本机偏好随应用重启恢复。由 `chat_send` 进入 Rust 的任务先按可执行动作解析，计算作业经预检后进入远端任务队列。

**当前可以实际操作的路径**

- 打开对话后可直接整理本机文献。处理远端实验时，给出包含 `metrics.csv` 的目录，让 Agent 汇总实验指标。随后问“任务结果”，可以同时看到执行主机、退出码和各主机的统计摘录。
- 先在控制台添加 SSH 主机，在对话中问“有哪些服务器”或“哪台可用内存最多”。打开回复下方的“采样依据”可查主机、最近成功采样时间和状态。排行只计入采样正常、仍在有效期内且有该项指标的主机，并报告可比较的台数。
- 排行后问“它的 CPU 呢”可查看首位主机的新读数。若本轮显式指定另一台主机，则切换对象。故障、过期或缺失的指标会在回复中标明。主机绑定、指标与消息一起保存在应用本地数据目录的 `conversation.sqlite3`。可通过绝对路径 `KAGENT_DATA_DIR` 指定数据目录。重新打开窗口能读取会话，“清空记录”同时清除绑定。并发回复按会话版本保存，清除前已在途的回复无法写回。
- 模型的近期对话上下文和[远程共享视图](apps/desktop/src/remote_access/http.rs)最多各取最近 16 轮。[桌面历史](apps/desktop/src/storage/sessions.rs)和[会话导出](apps/desktop/src/projects/report.rs)合并早期归档与当前快照，覆盖当前会话已保存的全部轮次。
- 明确的巡查问题由本机处理。需要通用解释或语义澄清时，使用对话框选中的模型。一般讨论可附当前问题、最多 24 个主机标识、主机数、仍有效的关注对象、指标和有限的近期讨论摘录。历史采样、终端日志和 SSH 诊断保留在本机。模型返回的结构化提案由 Rust 解析，涉及监测的结论由本机读取工具获得。
- 对话工具支持 Crossref 书目检索、本机文献目录整理、主机列表、单机指标、资源排行、远端实验文件盘点、实验指标汇总和磁盘用量检查。通用模型讨论带有来源标记。模型协议按 Context7 查阅的上游规范检查正常结束、JSON 结构和大小边界。[DeepSeek JSON 输出](https://api-docs.deepseek.com/guides/json_mode)

**通过对话分配作业**

| 可以直接发送的消息 | 行为 |
|---|---|
| 在本机的 "C:\papers" 整理文献目录 | 从本地资料目录生成文件清单，返回分类数量和文件名 |
| 检索文献：graph neural networks | 查询公开书目，可从每条结果的 DOI 打开来源 |
| 调研文献：图神经网络的过平滑问题 | 所选模型根据 Crossref 书目逐轮决定继续读取或总结，答复可复查实际轮数、上限、工具调用数与来源 |
| 在 /srv/experiment 汇总实验指标 | 在符合条件的远端服务器读取该目录的 `metrics.csv`，计算每个数值列的样本数、均值、最小值和最大值。可指定某台或所有服务器 |
| 在 /srv/experiment 盘点实验文件 | 在所选实验节点列出目录条目，保留原始 tmux 输出和作业回执 |
| 在 /srv/project 执行目录巡检 | 从采样正常的 Linux 主机中选一台。依次比较本应用的在途作业数、可用内存、CPU 使用率。同分按主机名排序。按此顺序预检目录与命令依赖，选择第一台通过的主机 |
| 在 gpu-01 的 /data 执行磁盘用量检查 | 只在指定主机和目录运行。含空格或中文的路径可加双引号 |
| 在 node-a、node-b 的 /data 执行目录巡检 | 检查指定子集。使用“所有服务器”则覆盖全部已登记主机。只有全部目标都通过预检才整体入队，开始执行后各主机独立报告终态 |
| 在它的 /data 执行目录巡检 | 上一轮指向唯一主机或明确的排行首位时沿用该主机，缺少明确指向时要求给出主机名 |
| 刚才的任务完成了吗？／查看上次作业的输出 | 查找最近对话中对应的需求，按实际作业记录报告每台主机的状态、退出码或输出 |
| 上次任务为什么报错？／node-a 刚才为什么报错？ | 从最近任务按批次或主机查找关键输出，列出作业编号、工作目录、原始字节范围、退出状态和排查方向。“这台”缺少明确对象时会要求指名 |

远端作业通过专属 tmux 会话运行，完成后退出。目录盘点列出实验目录的直接条目，磁盘用量检查读取该目录所在文件系统的容量。汇总指标前请同步更新远端辅助程序，Agent 会按选机顺序检查工作目录和其中的 `metrics.csv` 是否可读，任务启动时重新核对目录绑定。训练和仿真等通用计算模板属于后续阶段。

指标输入采用带表头的 UTF-8 CSV，支持 BOM，单文件上限 8 MiB，最多 64 个互不重复的列名。逐列排除空单元格及 NA、N/A、NaN、null（忽略大小写）。含文本、无穷值或全部缺失的列在输出中标为跳过。CSV 格式错误或没有可统计数值时，任务会返回失败回执。输入数据保留在执行服务器，回执记录统计输出。

Rust 将一条对话答复及其所有主机的操作记录放入同一 SQLite 事务。每次提交带有请求编号，每个步骤在每台主机有独立操作编号。重试同一请求会复用已有记录。后台工作线程领取排队的作业，桌面运行时持续核对运行状态，并读取 stdout、stderr 各自最近 2 KiB 的输出。远端启动结果不明确时标记“待核对”，按原编号继续查询。桌面重开后接续处理。清空对话时，在途多步计划会保留已完成的前置回执，供恢复与验收使用。界面展示所有在途需求，并按完整需求分组展示最近 48 项操作涉及的回执。

多项实验并行时，发送“任务列表”可按提交顺序从新到旧查找已派发的远端任务。“任务列表 第2页”可翻到较早的记录。复制任务编号后，发送“任务进度 编号”查看各机的步骤、状态和退出码。发送“任务结果 编号”还能看到各作业已记录的输出摘录，例如指标汇总值或失败时的报错。回执栏的“查结果”会把这组任务的查询填入对话框。列表和回执每页最多 8 项，整项任务的验收计数涵盖全部页面。桌面重启后可继续用原编号查询。没有指定编号的“任务结果”沿用最近一次任务，支持本机文献检索回执。

要核对一项远端实验的执行顺序，可从工作台侧栏「任务」打开它，点击对话回执上的「回放」，或发送“任务回放 编号 第2页”。每条事件列出步骤、主机、目录和操作编号。账本与最后一条事件冲突时，任务会显示“待核实”和具体原因。旧版作业从升级时保存的最后状态开始回放。

**作业报错与关键输出**

回执摘要上的数字是这个作业累计识别的关键行数。展开“关键输出证据”可查看采集进度、stdout 或 stderr、原始字节区间和摘录。Rust 从每个流的独立游标开始读取，每次各取最多 8 KiB。换行后可报告运行中的关键行，最后一行缺少换行时以终态回执收尾。stderr 中有内容的行和 stdout 中命中错误、警告词的行都会记录。退出码来自远端回执；例如退出码为 0 的目录巡检也可能列出文件名含有 `ERROR` 的条目。

每个作业最多保留 128 条摘录。保留最早和最近各 32 条，中间的 64 个位置优先用于含错误词、其次含警告词的行，超额时显示省略数量。两个流独立定位，区间以原始字节计，起点包含、终点不包含。对话诊断优先展示错误线索，日志摘录留在本机，诊断记录不会装进通用模型请求。

本机 SQLite 在同一事务内保存关键行、未写完的一行和两个流的游标。桌面重启后接续采集，作业终态与日志采完分开显示。SSH 掉线时可查看已保存的证据，重连后继续读取。首次升级会接管原有在途任务；旧的已结束任务在首次查看证据时尝试回读。远端需同步更新 `remote/` 下的辅助程序并保留作业原始日志。清空已结束的任务记录也会删除其本地证据。

日志游标设计参考了 Fluent Bit 按文件身份恢复及更新 SQLite 偏移的实现；Kagent 使用操作编号与流名定位。作业查询参考了 Ansible 按作业编号读取异步结果的实现。本项目通过 Context7 核对了锁定版本 rusqlite 的事务接口。[Fluent Bit 偏移恢复](https://github.com/fluent/fluent-bit/blob/v3.2.0/plugins/in_tail/tail_db.c#L270-L314) · [Ansible 异步作业查询](https://github.com/ansible/ansible/blob/v2.19.0/lib/ansible/modules/async_status.py#L132-L167) · [rusqlite 事务](https://docs.rs/rusqlite/0.32.1/rusqlite/struct.Transaction.html)

**产品扩展场景与验收目标**

| 对话中的需求 | 要接入的现有能力或新能力 | 验收方式 |
|---|---|---|
| “在这个目录运行已配置的评测” | 从对话提取工作目录、需求和完成条件，核实选机依据、记录任务绑定后派发 tmux 作业 | 目录缺失时澄清。可运行时对话显示所选主机、目录、进度和退出状态，桌面重启后仍能按同一操作 ID 核对 |
| “本机查文献，远端做计算” | 把同一轮需求拆成有依赖的步骤，Windows 只分配调研，远端按资源分配计算 | 回答包含文献出处、作业证据与产物路径，远端资源不足时计算步骤保持待分配 |
| “下次这个项目沿用这套配置” | 增加带来源、项目范围和撤回入口的持久偏好，并复用供应商无关的任务检查点 | 新会话可解释采用了哪条偏好，切换模型能恢复任务，撤回后下一轮停止引用 |

以下是扩展到跨节点研究、计算和产物验收的目标设计。当前可运行组件及其实际路径见上表。后续的混合任务允许不同步骤分别绑定主机与目录，例如本机整理相关论文，远端运行已配置的 GPU 评测，本机取得结果后写综述。

### 1. 一个任务由谁推进

每个任务由一个 Rust 驱动器持有写入权。模型可在需要时拆解需求、提出下一项工具调用、解释观察或起草报告。后台主机巡检、选机、执行、恢复和终态判定均由可独立测试的 Rust 代码负责。多台服务器可以并发工作；同一任务的状态转移按事件序号串行提交。桌面和未来 CLI 调用同一应用服务。

| 组件与扩展位置 | 输入 | 输出与责任 |
|---|---|---|
| 任务驱动器（共享核心的 `agent/runtime.rs`） | 用户需求、上一检查点、已提交事件 | 选择可推进步骤，发起推理或恢复，持久化下一状态，防止两个工作线程同时推进同一步 |
| 上下文装配器（共享核心的 `chat` 和 `agent/memory.rs`） | 任务合同、当前步骤、绑定、允许的工具、有效记忆和观测 | 生成带版本的模型请求，记录所选证据与预算，按需读取长日志 |
| 模型适配器（桌面 Rust 的 `models/`） | 统一请求和能力要求 | 将供应商的文本、参数分片、完整工具调用、用量及结束原因翻译为统一事件 |
| 工具注册表与策略校验（共享核心的 `agent/`） | 工具定义、提案、当前权限与节点类型 | 校验参数、能力、目录、读写范围及重试语义，生成内部执行许可 |
| 调度器与执行器（共享核心的 `dispatch` 与桌面 Rust 的 `agent/`） | 已声明的资源条件、执行许可、最新观测 | 选择并预留主机，通过本机调研工具或远端作业适配器执行，返回可查询的证据 |
| 事件存储与验收器（桌面 Rust 的 `storage/` 与共享核心的 `agent/workflow.rs`） | 操作意图、回执、产物、检查规则 | 记录发生了什么，核验退出状态、产物来源和完成条件，向界面发布事件 |

### 2. 数据合同与工具边界

| 对象 | 必需字段与不变量 |
|---|---|
| 任务合同 `TaskSpec` | 任务 ID、用户原文、计划版本、可用资源范围、步骤依赖、完成条件。计划更新保留已完成操作的证据，修改目标后重新校验受影响步骤 |
| 步骤 `Step` | 稳定步骤 ID、依赖、工作类别、所需能力、资源条件、验收规则。依赖必须存在且无环。允许并行的步骤分别记录状态 |
| 绑定 `Binding` | 节点 ID、执行身份、目录 ID 和规范路径。本机 Windows 目录与远端 Linux 目录分别解析。远端离线时，本机不会接管计算步骤 |
| 工具定义 `ToolSpec` | 名称与版本、输入结构、允许的节点类型、是否改变状态、默认超时、重试条件、返回证据。模型只看到当前步骤可用工具 |
| 操作 `Operation` | 本地操作 ID、步骤 ID、计划版本、绑定、工具版本、规范化参数摘要、状态。一个逻辑动作的重试沿用原操作 ID；同一 ID 参数不同则拒绝 |
| 观察 `Observation` | 操作 ID、状态、错误类别、证据引用、时间和恢复建议。区分成功、确认失败、执行前拒绝、结果未知。恢复建议须由策略层复核 |

核心在接受提案时，为计划中的一次逻辑动作分配序号，对“任务、步骤、动作序号”建唯一索引，并把供应商调用 ID 作为别名。模型重试须查已有意图；确实需要再次运行同一组参数时，记录新的动作及原因。执行器按节点和声明的写入路径协调冲突；工具无法提前给出具体路径时，以绑定工作目录为写锁范围。此锁只协调 Kagent 自己的作业。

首批工具可按以下粒度实现。文献工具 `search_sources`、`read_source` 和 `write_review` 返回来源标识、引用位置和本地产物。远程工具 `inspect_workspace` 核对环境，`start_project_job` 只接受已配置的作业名及其参数，`get_job_status` 读取原操作记录，`verify_artifact` 按合同核验产物。主机、账号、根目录与凭据由核心从绑定中注入。模型提供的同名字段不得覆盖绑定。调度和执行两处都检查 Windows 本机的调研能力限制。

### 3. 一轮决策怎样执行

1. **读取状态。** 按任务 ID 取得检查点、后续事件和任务版本。已有操作待核对时，先查询原节点上的原操作；已有产物待验收时，直接进入验收。这两条路径无需调用模型。
2. **确定下一步。** 新需求先生成带依赖和完成条件的计划，校验计划后给就绪步骤选机。若多个独立步骤可运行，允许已验证的操作并发执行。若没有合适的 GPU 主机则标记“待分配”，保留本机调研的进度。
3. **构造请求。** 给模型本轮可用工具、当前目标、节点与目录、相关观测及证据，要求输出结构化的操作提案、缺失信息或最终报告草案。供应商适配器按调用 ID 聚合参数分片，收到完整结束标记后才解析；截断、取消或格式错误的响应没有派发资格。
4. **验证与落盘。** 检查参数、工具适用范围、依赖和计划版本。需要修改远端时，再验证主机身份、目录、资源和授权。用同一 SQLite 事务写入操作意图和事件，并以预期任务版本作并发检查。版本过期则重读任务。模型声明“已经执行”不会创建回执。
5. **执行与观察。** 执行器领取已持久化的操作，派给绑定节点；按照操作 ID 保存启动记录、终态、输出游标和产物。工具错误以可判断的类别返回。权限或目录错误使当前步骤停止；只读获取超时可有限重试；发出写操作后超时则进入待核对。
6. **验收与结束。** 先核对步骤合同，再检查所有必需步骤。评测需要匹配的作业回执和指定目录中的结果产物，综述还需要可追溯的引用和用户要求的输出文件。书目调研达到设定的迭代上限时交付已有来源。后续跨节点实验需为检查点和产物缺失提供独立的停止原因。

### 4. 上下文和记忆如何进出模型

**每轮固定携带**用户目标、当前计划版本、步骤绑定、授权、验收条件和待核对操作。随后装入本轮需要的最新资源指标、最近一次完整工具往返、引用的证据片段，最后才用剩余额度检索历史经验。候选阶段仅给主机短表，选定后只给当前步骤对应的节点信息。为输出和协议开销预留窗口；接近上限时先移除弱相关记忆，再压缩已闭合步骤。压缩结果保留“发生的动作、已验证结果、证据 ID、遗留问题”。必带内容无法容纳时暂停或选择用户允许的更大窗口。

| 信息 | 保存位置和作用域 | 重用条件 |
|---|---|---|
| 运行中的工作记忆 | 任务检查点和事件，包括步骤、绑定、用量、未完成调用和已收工具结果 | 重启或切换模型时，按任务版本重放并重新校验。供应商调用 ID 与本地操作 ID 分开保存 |
| 实时观测 | 主机指标表，记录节点 ID、来源、时间和是否陈旧 | 只用于有效期内的决策。长期记忆中“这台有空闲 GPU”不能替代当前采样 |
| 情景记忆 | 已验收任务的结论、产物与证据引用，绑定用户、项目、节点和目录 | 先作权限和作用域过滤，再按标签、全文相关性及验证时间排序 |
| 持久偏好与知识 | 用户明确保存的偏好、经核实的作业入口，带来源、版本、验证时间和有效期 | 支持修改、失效和撤回。撤回后重建派生摘要并在派发前复核版本；不从旧检查点重新引入 |

模型生成的事实先是候选；只有用户确认或工具证据验证后才可提升为可复用知识。远端日志、论文正文和网页内容进入上下文时均保留数据来源，不能据此扩大授权。本机综述只读取任务已授权的实验产物。密钥不进入模型请求、记忆或操作日志。

### 5. 持久化、重试与跨模型恢复

检查点保存任务版本、计划、步骤绑定、预算、最近事件序号及待核对操作 ID。本地事务可以记录“准备派发”，远端回执才能证明作业已经启动或结束。重连时按原节点、原操作 ID 和参数摘要查询。核实终态后接续验收；仍在运行则继续跟随；回执丢失且无法判断是否执行时保留“待核对”。用户取消也要以远端终态和已发生的改动为准。

现有代码通过 `JobBackend::dispatch(&PersistedIntent)` 启动已领取的操作，通过 `JobBackend::observe(&OperationRef)` 恢复观察。启动返回 `Receipt`，核对操作 ID 和专属 tmux 会话名。观察返回类型化的 `Progress` 与输出。需要按产物验收的新工具，应先在任务合同中声明产物及验证方法，再扩展当前的退出码验收器。

例如远端已完成评测，但模型服务在接收工具结果前中断。核心先把远端回执与校验过的产物写入本地事件。一旦该批所有工具调用均有本地结果，就可以用另一家已授权的模型开启新一轮，把实验产物作为证据交给综述步骤。若仍有不明结果，驱动器先核对该操作；供应商返回的新调用编号不能触发第二次实验。

### 6. 开源代码对照与采用理由

近期核对了以下科研 Agent 的实现。对应关系以源码中的具体行为和本仓库的执行结果为准。

| 参考项目与行为 | 在 Kagent 中的取舍 |
|---|---|
| Wisp Science 的论文工作区可重开已保存的证据版本，查看选择理由与核验信息。[证据工作区](https://github.com/xuzhougeng/wisp-science/blob/b905a48f12eda0268cabcdf4be843af9170afce5/docs/publication-evidence.md) | 从文献总结直接打开与该项目、会话和回执绑定的证据快照。读取时同时核对报告和证据包摘要，项目目录中的副本缺失时仍可查阅本机归档。 |
| Stanford STORM 的 My Articles 枚举已落盘文章，点选即可重开。首次使用时提供创建入口。[文章列表与首次使用](https://github.com/stanford-oval/storm/blob/068c9b9922f9dbb27c834df44f1b5b0b465bc045/frontend/demo_light/pages_util/MyArticles.py#L22-L97) | 首页从本机最近项目记录生成列表，按名称或路径筛选，点选后验证目录并恢复工作台。首次进入会话可以起草研究问题或选择项目文件。 |
| GPT Researcher 汇总同一层各查询结果，整层无成功分支时交付先前积累的材料。[查询汇总和停止条件](https://github.com/assafelovic/gpt-researcher/blob/81259b41462468ceda73a65f594ebcd38bec5d96/gpt_researcher/skills/deep_research.py#L503-L531) | 将“这个来源连续无新增”和“整轮调查可结束”分开判断。重复 DOI 仍计入该库的实际返回量，补库有下一页且仍有预算时可以继续找到新文献。 |
| LangChain Open Deep Research 分别记录研究完成、迭代上限和并发名额，超出本轮名额的提案会收到单独的未执行回执。[监督器分派](https://github.com/langchain-ai/open_deep_research/blob/6532a4176a93cc9bb2102b3d825dcefa560c85d9/src/open_deep_research/deep_researcher.py#L240-L321) | 当前模板对就绪文本步骤使用两个并发名额，有空位再派发。调研另有分页预算、工具回执和停止原因。上游对超额提案逐条返回未执行状态的做法可供今后扩展模型并行提案时参考。 |

| 上游代码中可以核对的行为 | Kagent 的实现决定 |
|---|---|
| **Haystack · 工具结果与调用关联。** 工具返回时，结果消息保存原调用，流式通知携带该结果。异常也能携带原调用和错误状态。[结果消息与流式事件](https://github.com/deepset-ai/haystack/blob/28a7202652abb91358e15bb084cd596dea7f0da3/haystack/components/agents/tool_calling.py#L152-L186) · [错误结果](https://github.com/deepset-ai/haystack/blob/28a7202652abb91358e15bb084cd596dea7f0da3/haystack/components/agents/tool_calling.py#L534-L545) | 如果桌面当前只收到阶段通知，界面将上一步显示为“等待回执”。数据库覆盖来自检索器的结构化记录，每次检索分别标明数据库、主题检索或引文追踪，以及已收到的页数。 |
| **Dify · 节点失败与重试。** 工作流引擎为失败节点检查重试次数，重试事件记录尝试序号，额度耗尽后执行配置的失败处理。[Dify 使用的引擎版本](https://github.com/langgenius/dify/blob/e9feb35dd608862696348f9205fdeb28cbc6dbb1/api/pyproject.toml#L83) · [节点失败处理](https://github.com/langgenius/graphon/blob/58e5c313c8518b25d7db353c0a3262eebfb00186/src/graphon/engine/event/node_failure.py#L52-L128) | 分题文献检索把失败定位到具体数据库、分题和页。用户点击继续后，从保存的位置再尝试一次；同轮失败会保留原因，已成功的首页和已分配的文献编号继续使用。 |
| **Microsoft AutoGen · 独立调用并发。** 同一轮的工具可以并发执行，各自的结果携带调用 ID。共享内部状态的 AgentTool 和 TeamTool 要求关闭并发。[工具调度实现](https://github.com/microsoft/autogen/blob/31078550445f1e6f09adb40f96ee85d68a963f8c/python/packages/autogen-agentchat/src/autogen_agentchat/agents/_assistant_agent.py#L1197-L1233) · [并发约束](https://microsoft.github.io/autogen/stable/user-guide/agentchat-user-guide/tutorial/agents.html#parallel-tool-calls) | 工作流模板中，同阶段独立的文本分析保持最多两个调用在途。任一步返回即可补位，各步结果按步骤 ID 归属。下一阶段等待当前阶段结束，最终报告按模板顺序展示。 |
| **OpenAI Agents SDK · 工具追踪。** 函数工具开始执行时，把调用 ID 交给追踪器。每个 span 可以记录自身错误。[工具调用实现](https://github.com/openai/openai-agents-python/blob/82a58166a54666fd5c9db9b0667d82bd40371ef2/src/agents/run_internal/tool_execution.py#L1849-L1867) · [span 错误接口](https://openai.github.io/openai-agents-python/ref/tracing/spans/) | 桌面回执用本次执行的步骤 ID 关联工具和错误。超过 32 步时优先保留失败和停止项。长日志为最后的错误原因留出空间，重开会话仍能查看。 |
| **Goose · Rust Agent 循环。** `build_state_machine` 按次序装配上下文处理、最终输出和工具审批，并查询模型供应商是否管理自己的上下文。[状态机组装](https://github.com/aaif-goose/goose/blob/059fee25f13fa92be561a7d42cdd04ececef5a98/crates/goose/src/agents/state_machine_builder.rs#L132-L182) | 将“恢复、组装上下文、验证提案、执行、验收”设为显式阶段，各阶段可替换为假实现做回放。把恢复置于新推理之前，防止待核对作业被重新规划。 |
| **Goose · 上下文压缩。** `tool_ids_to_summarize` 保护近期调用并选出较早的一批；`agent_visible_tool_pair` 按 ID 查找模型可见的请求和响应，缺一方即报错。[压缩候选与请求响应配对](https://github.com/aaif-goose/goose/blob/059fee25f13fa92be561a7d42cdd04ececef5a98/crates/goose/src/context_mgmt/mod.rs#L239-L304) | 以已闭合的工具往返为压缩单位，保留操作 ID、退出状态、证据和遗留问题。尚待核对的变更始终留在上下文内。 |
| **Vercel AI SDK · 工具协议。** `doParseToolCall` 对注册工具按输入结构解析参数。流式执行器先排队，在 `model-call-end` 检查结束原因后才开始执行。[参数校验](https://github.com/vercel/ai/blob/fac1d6a5882903594278edef0d58859d25c80ae8/packages/ai/src/generate-text/parse-tool-call.ts#L226-L264) · [流式执行边界](https://github.com/vercel/ai/blob/fac1d6a5882903594278edef0d58859d25c80ae8/packages/ai/src/generate-text/execute-tools-from-stream.ts#L224-L250) | 在“参数完整”和“模型正常结束”两个条件都满足后，再检查节点、目录、版本与授权。即使参数合法，本机也只能执行允许的调研工具。 |
| **LangGraph · 检查点。** `SqliteSaver.put_writes` 将中间写入与检查点、任务和序号关联；执行循环恢复时把待应用写入重新归到已成功的节点。[SQLite 中间写入](https://github.com/langchain-ai/langgraph/blob/c6335a4255dc1d8abc25a7677f9c072c7ab27b9c/libs/checkpoint-sqlite/langgraph/checkpoint/sqlite/__init__.py#L458-L496) · [恢复流程](https://github.com/langchain-ai/langgraph/blob/c6335a4255dc1d8abc25a7677f9c072c7ab27b9c/libs/langgraph/langgraph/pregel/_loop.py#L684-L701) | 记录每个已取得的工具结果。并行步骤中一个失败时，复用同批其他步骤的已验证产物。对已派发而无结果的远端步骤，恢复时主动查询回执。 |
| **Prefect · 任务结果复用。** 开启结果持久化后，任务命中有效缓存键时直接读取结果，省去一次任务执行。[缓存规则](https://www.prefect.io/docs/v3/concepts/caching#cache-keys) · [执行器源码](https://github.com/PrefectHQ/prefect/blob/d0b2ae04d709e51034f57501538f29499f8f0e19/src/prefect/task_engine.py#L1089-L1095) | Kagent 用项目、会话和回执定位已保存的检索结果。续查先合并两库取回的剩余题录，再按缺口决定是否调用数据库。回归覆盖 DOI 大小写不同的重复题录，并核对续查前后的编号及实际调用次数。[双库续查测试](apps/desktop/src/models/tests/automatic_pagination/continuation/index_comparison/buffered_pair.rs) |
| **Ansible · 远端异步作业。** `async_wrapper.jwrite` 将状态写入临时文件再重命名；`async_status` 根据作业 ID 打开结果文件，处理文件缺失和解析失败。[远端状态写入](https://github.com/ansible/ansible/blob/v2.19.0/lib/ansible/modules/async_wrapper.py#L124-L142) · [状态查询](https://github.com/ansible/ansible/blob/v2.19.0/lib/ansible/modules/async_status.py#L133-L165) | 为远端操作提供独立的查询入口，以同一操作 ID 和参数摘要对账。查不到回执时保留不确定性，只有核实终态后才释放已派发作业的预留。 |

### 7. 实现顺序与回放验收

先完成 T4–T5 的绑定、操作账本和远端回执，用固定提案跑通作业；T6 接入两种模型协议；T7 加入上下文和决策循环；T8 加入可撤回的跨任务记忆。协议和恢复回放使用合成响应、可控时钟和可统计启动次数的假执行器。T9 再用 Windows 本机和两台受控 Linux 主机走真实路径。上线前记录每个场景的派发次数、状态转移、证据来源、模型回合数和用量。

| 故障或输入 | 通过条件 |
|---|---|
| 流已给出合法参数，随后截断、取消或以异常原因结束 | 本机和远端的工具启动计数均为零。模拟供应商重试时，先前暂存的提案不会混入新尝试。[上游对应单测](https://github.com/vercel/ai/blob/fac1d6a5882903594278edef0d58859d25c80ae8/packages/ai/src/generate-text/execute-tools-from-stream.test.ts#L326-L365) |
| 两个驱动器同时读取同一检查点；或一次响应给出两个写同一文件的提案 | 只有符合当前版本且取得资源的操作可派发；同一逻辑操作 ID 只有一次远端认领。冲突步骤串行核验，独立的只读步骤仍可推进 |
| 评测已在远端启动，但桌面在收到确认前退出；或回执被清除 | 重启后按原绑定查询。能举证则续读或验收，查不到则保留待核对；两种情况下第二次启动数均为零 |
| 任务名为“论文调研”，模型却要求在 Windows 运行计算；此时所有服务器离线 | 本机仍能整理引用，计算步骤保持待分配。手动指定本机、重试和切换供应商后，本机计算启动数仍为零 |
| 长日志挤满窗口，且另一台主机存在同名目录；用户在推理中撤回一条经验 | 下一轮保留任务绑定和未闭合调用，排除其他主机的记忆；已撤回资料不从压缩摘要恢复，依赖旧授权或旧作用域版本的提案在派发前失效 |
| 一家模型在远端成功后失联，另一家模型尝试直接宣告任务完成 | 已有证据可跨模型续用；缺少必需产物时验收仍失败。任务检查点保留每个步骤实际完成的证据 |

## 跨节点科研计划

0.5.1 增加对话交付入口。`导出研究报告` 选择当前会话在当前项目创建的最近一项科研计划。`导出研究报告 <任务编号>` 选择该项目的一项已有计划。发送后，桌面复用任务面板的 Markdown 导出流程，用文件路径和 SHA-256 回复用户。[交付指令](apps/desktop/WINDOWS.md#将研究报告保存到项目)

0.5.0 对计划中显式指定的每个指标逐台核对。Linux 辅助程序对本次读取的 CSV 字节计算 SHA-256，并从同目录的 `experiment.json` 取得数据集、版本、划分以及各指标的定义、单位和聚合方式。Rust 将清单与原作业的绑定、成功回执、完整统计共同验收，得出口径一致、口径不同或证据不足。模型下一轮和任务面板可读取同一组比较。旧证据缺少清单时仍能回放已取得的统计。导出在所属项目 `reports/` 保存当时的 Markdown 报告，按正文 SHA-256 复用相同版本。[跨节点比较](crates/kagent-core/src/agent/comparison.rs) · [报告交付](apps/desktop/src/agent/plans/delivery.rs) · [实验清单示例](apps/desktop/WINDOWS.md#比较两台服务器的实验指标)

0.4 支持在研究计划运行时按编号补充要求、暂停、恢复和取消。控制修订单独落盘，暂停期间继续收集在途作业的证据。取消时先撤销未领取步骤，再向已领取作业的原节点核对退出。离线和缺少回执时保持待确认。报告中的指标行按生成时的步骤关联到主机、目录、日志流与验收清单。对话可使用 `任务溯源 <任务编号> 第2步` 查询同一份证据。[干预与回放](architecture/agent/loop/replay.md) · [指令示例](apps/desktop/WINDOWS.md)

0.3 支持 `科研计划：比较两组实验；文献：graph classification benchmarks；指标：accuracy；node-a /srv/a；node-b /srv/b`。每个计划冻结本次轮数上限，默认 10。模型每轮可以提出一批原合同中的步骤、就数据集等条件提问，或申请结束。工作者根据 SQLite 领取步骤，轮询和终端输出不触发新推理。Rust 按原作业编号核对远端目录、退出回执及必需数值列，同时核对本机取得的 DOI。换模型、回答澄清和重开桌面都沿用原任务。[决策状态机](crates/kagent-core/src/agent/decision.rs) · [数据库与兼容迁移](architecture/agent/storage/current.md)

工作台可发送 `跨节点研究：图神经网络评测；node-a /srv/a；node-b /srv/b`。每个远端分支绑定提交时已添加的 SSH 主机、辅助程序及该机上的独立实验目录。本机检索 Crossref，其余分支等各自的采样及目录预检通过后读取 `metrics.csv`。已领取的操作按原编号核对。打开对话回执上的「研究计划」，可以跟踪步骤依赖和原始证据；发送「任务结果」可把当前报告记入对话。[研究计划与回执](apps/desktop/src/agent/plans.rs) · [快速开始](apps/desktop/WINDOWS.md)

## Git 提交约定

每完成一个独立的项目开发任务并验证结果后，创建一次 Git 提交。提交前检查差异，只暂存本次任务涉及的改动。提交说明写清完成的事项，便于按任务追溯。

每个增量只交付一个能单独演示的行为。改动调度、远端执行、输出跟踪或恢复逻辑时，复跑已有核心回归，并针对本次变化加入可重复的故障场景。tmux 作业至少验证运行中输出、失败退出码、断线续读和会话隔离；记录真实环境与尚未联调的边界。

本阶段的固定回归入口为 `cargo test --locked` 和 Linux 上的 `python3 tests/test_tmux_job.py -v`。有 Linux tmux 环境时，加跑 `cargo test --locked --test live_protocol -- --ignored`。在 Windows 上为该测试设置 `KAGENT_TEST_WSL_DISTRO` 为测试用 Ubuntu 发行版名。端到端用例要求 Rust 收到运行中的错误事件并确认，Linux 作业才按预期退出。

桌面端调整后运行 `cargo test --locked -p kagent-desktop` 和 `node --test apps/desktop/tests/terminal-ui.test.cjs`，分别验证 SSH 命令构造与同窗多栏交互。Windows 界面测试和离线证据页测试均使用独立的 Chrome Headless Shell，每个用例使用临时配置目录。[测试浏览器准备步骤](README.md#验证入口)

Windows 全量回归可在 PowerShell 设置 `$env:KAGENT_TEST_WSL_DISTRO='Ubuntu-22.04'`，再运行 `cargo test --locked --workspace -- --include-ignored`。该入口包括 WSL 的实际 procfs/tmux 用例、真实 Windows 内存与 CPU 采样，以及临时目录的 junction 用例。模型适配器的协议测试使用本机 HTTP 回环。

桌面端到端验收使用 Windows WebView2 和同一台 WSL Ubuntu 下的两个隔离测试别名。先在本机整理临时书目文件，确认远端作业数为零。再向全部服务器提交目录巡检和磁盘检查，确认两台的第一步均结束后第二步才启动、四个操作编号互异、四个退出码为零，并检查对应的 tmux 会话都已退出。生产 SSH 跳板配置与真实模型账户需要在目标部署环境联调。

第四阶段的原生联调可从仓库根目录运行 `node apps/desktop/tests/intervention-smoke/desktop.mjs <已解压的 OmicFlow.exe>`。准备好 Windows WebView2、Rust、Node.js 22 或更高版本，以及装有 Python 3 和 tmux 的 WSL Ubuntu。设置 `KAGENT_TEST_WSL_DISTRO` 可选用其他测试发行版。测试建立两个隔离节点，其中一个节点运行可重复停止的延时指标程序并输出一条警告。任务暂停时让节点上线，随后恢复；取消时让活动节点掉线，重启后补取退出回执并检查剩余 tmux 会话。验收记录与页面截图保存在输出的独立测试目录。

第五阶段在同一命令末尾加 `--comparison`。验收先让两台节点使用相同的数据划分，再更改 B 的清单并提交新计划，核对前后两份判断、原任务回放、桌面重启、报告文件摘要与各节点实际作业数。使用包内配套的 `remote/` 脚本运行。[双节点实验用例](apps/desktop/tests/intervention-smoke/comparisons.mjs)

第六阶段用 `--split` 验收第 2 版实验清单。两台主机在各自的指标作业里核对 `split.csv`，只回传文件摘要、清单指定划分的集合摘要、样本数或失败原因。示例先改变行序，再替换一个样本并保持数量不变。Rust 从原作业回执判断集合是否一致，提供给模型的比较信息限于指标名、口径状态和集合核验状态。桌面重开后可复查当时的样本数与摘要。[实验目录和复现步骤](apps/desktop/WINDOWS.md#比较两台服务器的实验指标)

第七阶段用 `--observations` 验收第 3 版清单。节点从同一份指标数据中计算描述统计和逐指标样本集合摘要。用两项任务保持划分、观测数和统计值一致，仅替换第二台节点指标行中的一个样本编号。任务面板、对话和导出报告应保留划分一致的结论，并在第二项任务中指出指标样本与划分不同。重启后应能复查两份历史报告。[逐样本指标示例](apps/desktop/WINDOWS.md#核对每个指标覆盖的样本)

第八阶段用 `--predictions` 验收第 4 版清单。在 B 节点将两个样本的预测分别从正确改为错误、从错误改为正确，并更新预测文件摘要。两次任务的指标、划分和总体准确率相同，第二份报告应记录 B 有两个样本的预测与上报准确率不符。保留 A 的核验结果，重启后可按原作业回放两次比较。[原始预测示例](apps/desktop/WINDOWS.md#用原始预测复核分类准确率)

# 完整 Agent loop

OmicFlow 有三条决策路径。共享 `respond` 处理日常对话和显式指令，`run_research` 执行有界书目调研，`Checkpoint` 推动可重启的跨节点科研计划。三条路径的停止条件不同。日常对话交付回复，书目调研验证引文，跨节点计划核对每项已绑定的步骤和必需证据后才验收。[共享入口](../../../crates/kagent-core/src/agent/runtime.rs#L98) · [书目调研](../../../crates/kagent-core/src/agent/research_loop.rs#L151) · [跨节点检查点](../../../crates/kagent-core/src/agent/decision.rs)

## 从请求到交付

桌面 Agent 根据请求绑定的项目目录从 SQLite 解析有效预算。项目三项预算作为整体生效，单次发送可单独覆盖决策轮数。在第一次模型决策前取得的配置会传给本轮的工具选择、分页和论文阅读阶段。跨节点科研计划把有效轮数写入检查点，恢复时读取原检查点。Wisp Science 按回合固定模型配置，OmicFlow 将同一生效边界用于科研预算。[运行设置解析](../../../apps/desktop/src/agent/settings.rs) · [Wisp Science 回合配置](https://github.com/xuzhougeng/wisp-science/blob/main/docs/basic-configuration.md#1-配置模型)

| 阶段 | 跨节点「科研计划」 | 独立「调研文献」 |
|---|---|---|
| 1. 接收与绑定 | `chat_send` 核对会话、项目和请求 UUID。共享入口解析目标、单列的公开检索词、所需指标、登记主机和 Linux 工作目录。桌面端保存计划步骤、所选模型、轮次上限和初始回执。[桌面入口](../../../apps/desktop/src/main.rs#L173) · [解析](../../../crates/kagent-core/src/agent/mixed.rs#L48) · [计划登记](../../../apps/desktop/src/storage/mixed.rs#L97) | 共享入口验证公开检索词及请求 UUID，复用匹配的已完成回执，否则读取模型、书目筛选和当次预算。无模型时只查一页。[文献指令](../../../crates/kagent-core/src/agent/research.rs#L39) · [文献入口](../../../apps/desktop/src/research/review.rs#L106) |
| 2. 构造上下文与领取轮次 | SQLite 在请求模型前提交当轮计数、租约和观察快照。上下文投影包含步骤编号、核验结果、缺项、澄清答复和新增要求。普通轮询不消耗模型轮次。[领取轮次](../../../apps/desktop/src/storage/decision.rs#L271) · [上下文](../../../apps/desktop/src/agent/decision.rs#L35) | 首轮从零来源开始。每轮只装入给定数量和字节长度内的公开题录，保留全程来源编号。模型、检索页数和上下文各自受限。[来源窗口](../../../apps/desktop/src/research/review.rs#L25) · [预算](../settings/iterations.md) |
| 3. 接收提案与校验 | 模型返回 `Plan`、`Clarify` 或 `Finish`。Rust 核对未过期的租约、任务修订和证据摘要。计划提案只能选已绑定的步骤编号，澄清必须对应未答研究条件。[回写防护](../../../apps/desktop/src/storage/decision.rs#L329) · [提案校验](../../../crates/kagent-core/src/agent/decision.rs#L288) | 模型只选 `ReadNext` 或 `Finish`。适配器持有检索词和筛选条件，Rust 推进页码。小结必须引用本轮可见的来源编号。[书目循环](../../../crates/kagent-core/src/agent/research_loop.rs#L94) · [编号验证](../../../apps/desktop/src/research/review.rs#L48) |
| 4. 执行与等待 | 放行后，步骤工作者领取本地书目查询，或预检远端目录并登记新操作。派工工作者先提交 `starting`，再请求 SSH/tmux。等待分支时已有作业可继续汇报，模型不轮询。[步骤工作者](../../../apps/desktop/src/agent/mixed.rs#L84) · [派工工作者](../../../apps/desktop/src/agent/dispatcher.rs#L214) | 查询同一 Crossref 检索式的下一页。书目步骤已授权后，可以用完最后一个模型轮次去完成这次读取。此后按已取得书目收尾。[Crossref](../../../apps/desktop/src/research/crossref.rs) · [循环停止条件](../../../crates/kagent-core/src/agent/research_loop.rs#L151) |
| 5. 观察、验收与反馈 | 按版本写入作业状态、退出码及绑定产物。书目、每台节点的指标、可比性和缺项来自这批回执。模型看到压缩核验结果，Rust 判断能否继续或交付。[观察写入](../../../apps/desktop/src/storage/jobs.rs#L359) · [证据规则](../../../crates/kagent-core/src/agent/decision.rs#L193) · [跨节点可比性](../../../crates/kagent-core/src/agent/comparison.rs#L408) | 按 DOI 去重并追加新来源。空结果、重复页、工具错误、模型错误和预算上限各有停止规则。有效小结和已取得的 DOI 一起进入回执。[合并和终止](../../../crates/kagent-core/src/agent/research_loop.rs#L188) |
| 6. 干预与恢复 | 澄清答复、补充、换模型、暂停和取消通过会话或任务控制入口写入。用户更新会让旧提案失效，已派发的作业仍按原操作编号对账。启动确认缺失时只查回执，恢复现有任务的已用轮次和证据。[任务控制](../../../apps/desktop/src/storage/control.rs#L161) · [原编号恢复](../../../apps/desktop/src/agent/dispatcher.rs#L251) | 正在进行的轮次、页码和 DOI 列表保存在内存中。已交付的回执可以重开或以同一请求 ID 重读。逐页检查点和按任务恢复属于后续实现。[进程内请求守卫](../../../apps/desktop/src/storage/chat.rs#L38) · [最终回执保存](../../../apps/desktop/src/research/review.rs#L139) |
| 7. 结束与发布 | 只有已批准步骤和必需证据齐全时才验收。采集完整与跨节点可比是两个判定。回放定位相同的操作和证据，聊天导出冻结 Markdown，按内容摘要落盘并保存幂等回执。[报告视图](../../../apps/desktop/src/agent/plans.rs#L125) · [导出事务](../../../apps/desktop/src/storage/report_exports.rs#L126) | 结果回执包含书目、已用轮次、检索次数和停止原因。导出引用已保存的来源。查询历史只读已有结果。[书目回执](../../../crates/kagent-core/src/chat.rs#L364) · [导出](../../../apps/desktop/src/projects/report.rs#L84) |

日常问答、固定论文阅读和确定性工具指令可在该轮返回结果。跨节点任务在提交收据后交给后台工作者。其本地书目分支查一页 Crossref，独立「调研文献」使用多轮书目循环。[共享路由](../../../crates/kagent-core/src/agent/runtime.rs#L98) · [跨节点书目入口](../../../apps/desktop/src/research/mod.rs#L11)

独立书目示例设置 3 轮模型决策、2 页检索和每轮 1 条来源。第一轮请求第 1 页，得到 DOI A，编号为 `[1]`。第二轮请求第 2 页，重复的 A 去重，新增 DOI B 编为 `[2]`。第三轮达到页数上限，模型只能看到 `[2]`，可引用它提交小结。若引用了本轮不可见的 `[1]`，回执记录模型错误，并照样保存两条已收录的 DOI。[模型窗口](../../../apps/desktop/src/research/review.rs#L48) · [预算和引文回归](../../../crates/kagent-core/src/agent/research_loop/tests.rs)

## Wisp 的整轮执行

- **WispStudy** 根据当前文献、文献集合或文献库绑定用户问题，为题录和正文页建立稳定证据标签。每个问题固定可用工具目录并计算完整请求预算。工具执行前再次检查目标和权限，读操作可并行，写入准备预览并串行执行。工具结果配对后进入下一轮。中止以 generation ID 拦截迟到回调，重开时从已保存的消息、结果和标签重建上下文。[输入与范围](https://github.com/xuzhougeng/WispStudy/blob/9c53597e8541bb7628104900aa37f331732205d0/src/chat_run.rs#L654-L785) · [预算与压缩](https://github.com/xuzhougeng/WispStudy/blob/9c53597e8541bb7628104900aa37f331732205d0/src/chat_run.rs#L1053-L1124) · [执行及中止](https://github.com/xuzhougeng/WispStudy/blob/9c53597e8541bb7628104900aa37f331732205d0/src/chat_run.rs#L1398-L1515) · [重建](https://github.com/xuzhougeng/WispStudy/blob/9c53597e8541bb7628104900aa37f331732205d0/src/chat_run.rs#L1720-L1757)
- **wisp-science** 用同一个 AgentLoop 启动和恢复。宿主把用户补充和本轮工具能力送入模型请求，执行前校验权限，把已执行和已跳过的工具调用分别配上结果，再按预算压缩观察。循环区分正常完成、预算耗尽和中止。桌面从 SQLite 恢复消息与未完整的工具调用记录。若 MCP 响应丢失，先核对外部状态或工具回执再决定是否重试。[启动与恢复入口](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/crates/wisp-core/src/lib.rs#L241-L303) · [轮次边界](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/crates/wisp-core/src/agent.rs#L503-L541) · [收尾与工具结果](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/crates/wisp-core/src/agent.rs#L625-L708) · [恢复记录](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/crates/wisp-core/src/context.rs#L28-L76) · [MCP 对账](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/docs/mcp-connection-lifecycle.md#L13-L38)

## 源码对照

| 核心职责 | Wisp 源码中的做法 | OmicFlow 的取舍 |
|---|---|---|
| 决策与执行 | wisp-science 的 `AgentLoop` 接收模型、工具注册表、输出及取消信号。工具运行后先记录结果，再进入下一轮。WispStudy 一轮问答固定可用工具，执行前解析文献标签和操作目标，写入则由宿主确认。 | 延用现有的类型化提案。跨节点模型只能选已绑定的步骤、请求澄清或提交验收。桌面提交决策后才放行执行器，实际作业仍由主机与目录预检决定。[wisp-science 循环](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/crates/wisp-core/src/agent.rs#L625-L708) · [WispStudy 工具准备](https://github.com/xuzhougeng/WispStudy/blob/9c53597e8541bb7628104900aa37f331732205d0/src/chat_run.rs#L1254-L1339) · [本地提案提交](../../../apps/desktop/src/storage/decision.rs) |
| 上下文与证据 | WispStudy 先按当前文献或库选择相关材料，给条目和页码稳定编号，超出预算时收缩上下文。wisp-science 先记录工具结果，再生成有大小约束的模型观察。 | 保持按任务投影上下文。书目保留全程编号，跨节点模型只接收编号、核验状态和必要缺项。共享给模型的片段可以裁剪，持久化的来源、原始操作记录和产物引用用于回放。后续接入全文时让文献 ID、附件 ID 和页码参与引用核验。[WispStudy 上下文准备](https://github.com/xuzhougeng/WispStudy/blob/9c53597e8541bb7628104900aa37f331732205d0/src/chat_run.rs#L704-L785) · [wisp-science 工具结果](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/crates/wisp-core/src/agent.rs#L795-L872) · [跨节点模型上下文](../../../apps/desktop/src/agent/decision.rs#L35) |
| 用户干预与恢复 | wisp-science 在轮次边界处理补充要求，保留已完成结果，并为过期批次中未执行的调用补记跳过结果。Run 使用稳定 ID，可与对话等待分开。WispStudy 保存对话中的工具结果和来源，重开时还原。 | 保留 SQLite 里的计划修订、模型租约和操作编号。补充要求撤销当前提案的生效权，已启动的任务按原编号继续对账。书目调研目前在结束时写入会话，后续可按页保存 DOI 顺序和查询游标，以便恢复未完成的原查询。[wisp-science 用户干预](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/crates/wisp-core/src/agent.rs#L625-L672) · [Run 卡片](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/docs/run-cards.md#L3-L17) · [WispStudy 恢复](https://github.com/xuzhougeng/WispStudy/blob/9c53597e8541bb7628104900aa37f331732205d0/src/chat_run.rs#L1720-L1757) · [本地任务控制](../../../apps/desktop/src/storage/control.rs#L189) · [书目结果保存](../../../apps/desktop/src/research/review.rs#L139) |
| 无进展与完成 | wisp-science 检查工具调用和结果组成的重复序列，并单独报告预算耗尽。 | 本次把重复序列检测接入跨节点科研决策。核验成功继续由 OmicFlow 的证据合同决定，预算耗尽、模型失败和无进展各有状态。[wisp-science 循环检测](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/crates/wisp-core/src/agent.rs#L690-L707) · [本地状态及验收](../../../crates/kagent-core/src/agent/decision.rs) |

## 已采用的核心改动

当模型交替提交“缺证就结束”和“选择无效步骤”时，先前只比较紧邻的两次提案，可能继续消耗决策预算。现在同一证据快照最多保留八次未推进提案，检测尾部长度一到四的序列是否连续出现两遍。例如，`A → B → A → B` 在第四轮结束后进入「无进展停机」，并保留已消耗轮次。记录随现有 SQLite 检查点保存，旧检查点的上一条提案仍可用于比较。

身份计算涵盖步骤状态、已结操作回执和绑定产物。轮询、经过时间和普通日志不会改变它。新证据、用户补充、有效澄清及有效方案推进会开启新的比较窗口。模型结果回写时用同一证据摘要核对推理发出时的观察，配合事务内的租约检查阻止过期提案生效。[共享检测](../../../crates/kagent-core/src/agent/decision.rs) · [SQLite 回写](../../../apps/desktop/src/storage/decision.rs) · [重开回归](../../../apps/desktop/src/storage/decision/tests.rs)

## OmicFlow 的统一循环合同

日常对话保留单轮入口，长任务使用同一套阶段约定。跨节点计划以现有检查点为基础，书目任务增加可恢复状态时复用相同约定。工具和 Skill 在「组装上下文」时按任务选入，在「校验」时按实际绑定核对。

```mermaid
flowchart TD
    I["接收目标，建立作用域和预算"] --> S["加载状态与核对未结操作"]
    S --> Q{"能否继续决策"}
    Q -->|缺用户条件| U["保存澄清并等待用户"]
    U --> S
    Q -->|有在途步骤| W["按原操作 ID 观察"]
    Q -->|可决策| C["提交轮次与快照，组装最小上下文"]
    C --> M["模型返回结构化提案"]
    M --> V{"Rust 校验提案与当前证据"}
    V -->|过期或可修正| S
    V -->|需要澄清| U
    V -->|已授权执行| E["提交执行意图，工作者领取"]
    E --> W
    W --> R["保存观察并核验，更新证据引用"]
    R --> S
    Q -->|暂停或取消| P["提交控制修订，在途操作按原 ID 对账"]
    P -->|恢复| S
    Q -->|预算或无进展| D["按已有证据交付部分结果"]
    V -->|满足验收合同| F["固化证据和终态，交付报告"]
```

| 合同 | 应保留的数据与边界 |
|---|---|
| 任务状态 | 任务 ID、请求 UUID、会话与项目、目标、允许的步骤、预算及已用量、计划和控制修订、待答澄清、原操作 ID 和证据引用。状态与回放存储由桌面端维护。 |
| 模型轮次 | 每轮绑定一个任务版本和证据快照，注明可用工具与输入模式。Skill 先提供元数据，选中后加载正文。MCP 工具从宿主启用的权限中选出，以稳定服务 ID 和工具名定位。工具输出、论文和日志作为有来源的观察进入上下文，授权来自任务和本机配置。 |
| 工作与观察 | 先提交已批准的意图再启动外部动作。远端操作注明主机、目录指纹、回执和产物版本。观察带操作 ID、状态、证据位置以及缺项或错误类型。压缩后的观察可用于推理，原记录可用于恢复和验收。 |
| 中断语义 | 用户变更先写入版本，模型的迟到回复按旧租约丢弃。在途作业保持原身份。未派发步骤可撤回，发送确认丢失按原 ID 查询，只读页查询可按原页身份限次重试。 |
| 终态语义 | 结束提案只是验收请求。Rust 检查引文、必需字段和步骤收据后提交终态。证据不足、预算耗尽、无进展、取消和执行结果待核对分别记录。只要接口支持，回放和报告仍可读取已确认的中间证据。 |

扩展时优先让独立书目调研保存查询和筛选快照、已扣轮次、已完成页与全程 DOI 编号。领取模型轮次、提交页查询意图、提交来源与更新偏移、发布最终回执分别有持久化边界。已提交的 DOI 保留顺序，恢复查询使用原查询和偏移，Crossref 查询期间可能新增或更新条目。未知结果的只读查询按同一逻辑页限次重试，并另外记录实际尝试次数。未收到模型响应时保留已消耗轮次。对话清除需撤销待恢复任务的原会话发布权。完成回执按原请求 ID 幂等发布。

普通科研对话先给模型启用的能力描述。模型可直接回答，也可选择已挂载的科研 MCP 和适用的 Skill。对于支持分页的文献来源，宿主将已取题录和匹配数交回模型。模型可要求继续读取或开始整理，宿主检查页数、模型预算及服务开关，保留最后一次模型调用生成答复。每页沿用整个任务的来源编号，最终回执保存已取得的书目。独立多轮书目调研的逐页持久化仍使用上文的恢复设计。[MCP 目录](../mcp/README.md#内置科研-mcp-目录) · [Skills 设计](../skills/README.md)

自动科研启动后，输入框会显示“停止调研”。宿主按当前请求编号停止等待模型或 MCP，保存此前已取得的书目、执行记录及用户停止的原因。研究者可以修改原问题重新发送。远端作业仍由各自的任务控制入口管理。Wisp Science 在决策边界以及模型流式返回期间都检查停止信号。[Wisp 决策边界](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/crates/wisp-core/src/agent.rs#L513-L525) · [Wisp 等待模型时取消](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/crates/wisp-core/src/agent.rs#L1341-L1356)

Wisp Science 的 PubMed 工具从实际返回的 PMID 数量计算下一页偏移，Agent 把工具结果写回上下文，综述 Skill 还指导模型从核心论文追查引用。OmicFlow 在普通科研对话中把每批新增题录、累计数量、工具报告的匹配数和用户要求的范围交给模型。当模型建议结束时，宿主会核对目标。普通对话和「调研文献：」入口共用覆盖规则。开放主题默认以 15 篇去重题录、至少两批为初筛目标，模型可在此基础上继续查找。PubMed 每批最多 5 篇。指定 12 篇时按剩余数量收录，指定只看第一页时只读取一页。用户可随时停止。Wisp 的综述 Skill 建议覆盖至少 15 个不同的原始论文 DOI，OmicFlow 将其用于初筛题录数，题录的研究类型及相关性仍需核验。来源耗尽或预算用尽时，回执保留已取得的资料和停止原因。普通主题调研如果还剩最后一次模型调用，可沿已确认的游标补足默认范围，再用这次调用综合证据。[Wisp PubMed 分页](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/crates/wisp-bio/src/pubmed.rs#L343-L359) · [Wisp 工具结果写回](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/crates/wisp-core/src/agent.rs#L857-L870) · [Wisp 文献综述技能](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/skills/literature-review/SKILL.md#L69-L82)

Wisp Science 将界面上的工具输出与送入模型的内容分别处理，过长的结果按上下文预算缩减。OmicFlow 的自动科研也分别保存完整书目和最终答复所见的来源。翻页决策可以点名选留当前批次的文献，后续批次沿用或调整这些编号。生成综述时先放入选留来源，再按容量补充已读摘要和最近题录。通过引用校验的答复会保存实际发送的来源编号、材料类型和正文节选状态，重新打开时可逐篇查看。[Wisp 工具输出与上下文](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/crates/wisp-core/src/agent.rs#L857-L870)

Wisp 的综述 Skill 要求从选定文献追查引用，并把已查到的候选作品交回 Agent。OmicFlow 也允许模型为同一公开主题选两个已启用的论文索引，例如 PubMed 和 Crossref。两个库用同一主题分别检索，页数和书目额度按整次调研计算。两库各取一批后优先沿主库翻页。主库结果耗尽、仍需更多文献时，从第二库已确认的位置继续。每个库独立保存游标和上一批尚未收录的题录。输入「继续」或「下一页」可接回对应位置，第二库报告的匹配数和后续页状态也可用于模型判断。合并题录时以已核实的标识对齐，书目只标注实际返回该记录的数据库。两个库都收录一篇论文仍只算一条证据。[Wisp 综述检索与追引](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/skills/literature-review/SKILL.md#L69-L90)

## 用真实循环做回归

科研对话中的「继续」从最近一次同项目调研留下的检索位置接着取证。PubMed 保存实际消费的偏移和已见 PMID。按固定页大小返回的来源会先补入上一页尚未展示的题录，再请求下一页。新回执累积书目，沿用原编号，旧回执保留当时的结果。模型仍可按本次预算选读摘要、追查引文和整理答复。Wisp Science 在桌面端按会话恢复工具消息，PubMed 工具返回可供后续调用的下一偏移。[Wisp 会话恢复](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/src-tauri/src/agent_turn.rs#L1241-L1251) · [Wisp PubMed 分页](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/crates/wisp-bio/src/pubmed.rs#L343-L359)

wisp-science 用脚本化模型和临时工作区驱动生产 Agent 循环。OmicFlow 可以在现有 Rust 入口验证相同的轨迹，观察模型轮数、已放行步骤、实际派工数、保留的证据和终止原因。本次 SQLite 回归在每轮重新打开存储，依次提交四条提案，并检查零新增派工和第五轮无可领取决策。共享核心回归覆盖新证据、用户补充和旧检查点读取。[wisp-science 无界面测试](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/docs/headless-agent-testing.md#L3-L18) · [核心回归](../../../crates/kagent-core/src/agent/decision/tests.rs)

桌面完整链路回归从真实 `respond` 提交双节点计划，由脚本模型先收集书目、再提问、接收用户澄清并放行两个指标作业。模拟第二台节点的启动确认丢失后重开 SQLite，工作者只按原操作 ID 观察。Rust 核验书目、两个指标和划分证据，随后通过对话回放及导出。测试断言四次模型决策、一次书目读取、每台一次派工、相同的操作编号、一个报告文件和可追溯证据。

```powershell
cargo test --locked -p kagent-desktop research_loop_from_chat_through_restart_to_verified_report
```

该用例使用真实 Rust 工作器、SQLite 和报告发布，模型、文献查询和 SSH 响应由夹具提供。独立书目循环另有按轮次、页数、引用和失败收尾的脚本化回归。[整轮回归](../../../apps/desktop/src/agent/loop_tests.rs) · [书目循环回归](../../../crates/kagent-core/src/agent/research_loop/tests.rs)

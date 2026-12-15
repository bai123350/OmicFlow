# 架构审查与验证记录

[回到方案](README.md) · [改造蓝图](blueprint.md) · [语音接入](voice.md)

基线 `codex/research-audit-trail@d6f4450`。本次沿桌面操作、会话路由、模型和扩展、检索、数据、运行、存储、报告、后台恢复及远程访问检查。重点是普通研究者只给一个目标，系统能否持续工作并对每个判断给出证据。本文的 P0 表示开放自主执行或语音控制之前必须处理的风险。下文区分代码路径、临时复现和正式回归。未把设计稿当作已交付能力。

## 一次真实请求经过哪里

1. [桌面提交](../../../apps/desktop/ui/features/chat/chat.js#L1334-L1360)准备请求、选择项和附件。[chat_send](../../../apps/desktop/src/main.rs#L224-L250)检查当前会话，建立运行与 Hook 上下文。[桌面事件](../../../apps/desktop/src/main.rs#L251-L314)按请求编号发送进度、搜索记录、可停止状态与轨迹。
2. [宿主路由](../../../apps/desktop/src/main.rs#L315-L383)在 ACP、模板、专家、续检、读摘要和普通对话中选择一条路径，用项目权限、网络、模型用量等范围包住调用。普通对话进入 [respond](../../../crates/kagent-core/src/agent/runtime.rs#L98-L230)，通过 [AgentServices](../../../crates/kagent-core/src/agent/runtime.rs#L15-L83)调用桌面工具。只改 `respond` 会漏掉其他入口。
3. [桌面科研工具](../../../apps/desktop/src/agent/service.rs#L101-L146)处理登记分析、读编号文献、续检与总结等。[决策队列](../../../apps/desktop/src/agent/decision.rs#L123-L171)与[普通作业队列](../../../apps/desktop/src/agent/dispatcher.rs#L223-L279)已有持久化后的独立推进能力。[登记脚本运行](../../../apps/desktop/src/agent/experiments/records.rs#L237-L266)使用另一套运行记录。
4. [会话快照和归档](../../../apps/desktop/src/storage/chat.rs#L68-L109)、[课题日志](../../../apps/desktop/src/storage/research_journal.rs#L160-L205)、[工作台项目记录](../../../apps/desktop/src/storage/workspace_research.rs#L15-L52)、[冻结报告](../../../apps/desktop/src/projects/evidence_package.rs#L5-L35)各有用途。[桌面回执](../../../apps/desktop/src/chat_receipt.rs#L26-L60)把适合展示的内容交回界面。这几处目前没有共同、独立于会话的课题版本。

## 优先发现

### P0 · 查看结果可能触发启动　代码路径确认

单次运行先写入 `receipt: None`。对话中的[实验结果和复核结果](../../../apps/desktop/src/agent/experiments/dialogue.rs#L223-L230)、[刷新命令](../../../apps/desktop/src/agent/experiments.rs#L386-L400)与[组刷新](../../../apps/desktop/src/agent/experiments/replication.rs#L93-L120)都可到达 [advance](../../../apps/desktop/src/agent/experiments.rs#L184-L209)。无回执时该函数选择 `None => "start"`。复核组先查远端，确认为缺失后仍可启动。[侧栏自动刷新条件](../../../apps/desktop/ui/features/research-sidebar/experiments.js#L335-L337)和[定时调用](../../../apps/desktop/ui/features/research-sidebar/experiments.js#L583-L619)也要纳入。 注意，自动刷新只覆盖运行中或复核组中无回执的记录，普通单次运行无回执时需从其他入口触发。

远端已有[运行目录和原意图的保护](../../../remote/kagent_experiment.py#L464-L534)。这里确认的是查看调用有机会**首次启动**，没有证明同一运行被执行了两次。没有向真实服务器派发实验。

**改动**　从 `advance` 分出只读查询和启动命令。只有持有已登记意图与有效租约的工作者可以启动。无远端记录时查看仅显示未确认。用假传输记录每一种操作，在无回执、组内部分缺失、超时、自动刷新、语音追问与并发重试下断言查看产生的 `start` 次数为零。

### P0 · 原文存在与结论有依据之间有缺口　已局部复现

[综述校验](../../../apps/desktop/src/agent/service/automatic.rs#L733-L749)检查引用编号以及指定场景是否至少引用过可读来源。[引文校验](../../../apps/desktop/src/agent/service/automatic/claim_review.rs#L34-L59)会在模型可见文本和留存文本中双重查找，值得保留。但[候选句提取](../../../apps/desktop/src/agent/service/automatic/claim_review.rs#L103-L108)依赖方括号，[缺失引用](../../../apps/desktop/src/agent/service/automatic/claim_review.rs#L176-L209)只记录在对应句上。[工作台来源提醒](../../../apps/desktop/ui/features/research-desk/records.js#L17-L39)根据深度、是否留存、截断和反证标记判断，没有使用 `missing_source_ids`。

用真实 `KagentDeskRecords.collect` 注入一条合成回执。摘要存在，结论没有任何引文，`missing_source_ids=[1]`。得到 `attention=false`、`note="[1] 摘要"`。这是**工作台来源行**的复现，没有让在线模型产生该结论，也没有断言界面显示了“已证实”。[正文渲染](../../../apps/desktop/src/projects/literature_summary/render.rs#L105-L126)与[引文说明](../../../apps/desktop/src/projects/literature_summary/render.rs#L384-L444)分离，听简报的人更容易错过限制条件。

**改动**　来源保留“可读”，结论单列“缺少原文支持”。先校验主张再生成事实句。没有引用、引用不符、数字相反、研究对象不符、仅有关联却声称因果等病例分别测试。聊天、看板、语音与报告共用判定。引用能定位只证明文字存在，语义关系仍需单独评估。

### P1 · 输入检索式和判断数据是否可用还依赖熟手　静态检查

[快捷检索](../../../apps/desktop/ui/features/research-desk/desk.js#L256-L270)填入占位主题。[公共检索词](../../../apps/desktop/src/agent/service/automatic.rs#L264-L273)要求取自当前问题，以免把私有材料带出去。[部分索引](../../../apps/desktop/src/agent/service/automatic/retrieval.rs#L213-L248)已支持输入翻译或改写。[排序](../../../apps/desktop/src/agent/service/automatic/relevance.rs#L59-L90)考虑可读性和词项。[深度不足提示](../../../apps/desktop/src/agent/service/automatic/synthesis_evidence.rs#L359-L375)能解释为何无法总结。

[DataCite、Zenodo、Figshare、Dryad](../../../apps/desktop/src/research/sources/datasets.rs#L5-L68)适合作为候选题录入口。题录命中仍需连接到可访问的版本、合法可用的实际文件、可比较的字段和独立样本。[假设模块](../../../apps/desktop/src/agent/experiments/hypotheses.rs#L94-L170)能使用用户观察、已有运行和文献，[验证结构](../../../apps/desktop/src/agent/experiments/hypotheses/validate.rs#L4-L39)已有解释、预测和引用字段。缺少将这些环节围绕同一研究目标自动串联的机制。

**改动**　从课题生成公开概念清单，保留出站限制。给每个候选数据标明准入、拒绝或未决理由，并显式追踪重复队列。仅在有合格文件、可比范围和匹配的分析能力时进入计算。

### P1 · 课题证据会受对话生命周期和展示格式影响　静态检查

[来源恢复](../../../apps/desktop/src/projects/literature_summary/sources.rs#L55-L65)仍依赖[解析回答标题和分隔符](../../../apps/desktop/src/projects/literature_summary/sources.rs#L90-L119)。[保存文献总结](../../../apps/desktop/src/main.rs#L384-L399)失败时记录错误，聊天仍可能成功。[清会话事务](../../../apps/desktop/src/storage/chat.rs#L242-L319)可保留日志，却会删会话总结、已完成运行等。[复核单](../../../apps/desktop/ui/features/research-desk/review.js#L31-L56)从当前记录解引用。已导出的离线包和数据库记录的生命周期有区别。

此外，[项目共用会话列表](../../../README.md#L25)。[recent_dialogue](../../../crates/kagent-core/src/chat.rs#L962-L989)在此函数内按动作和长度过滤，未见项目参数。项目专属记忆已有[主机和路径范围](../../../apps/desktop/src/agent/memory.rs#L141-L157)。需验证同一会话切换项目时普通讨论是否被误纳入，**尚未复现跨项目泄露**。

**改动**　新记录直接写结构化来源与课题快照，解析旧正文仅用于兼容。保存失败显示“尚未归档”并自动补写。按项目与课题作用域取上下文，历史归属不明时隔离。测试清会话、重开离线包、切项目又切回和源文件被替换。

### P1 · 已冻结入口脚本和输入，环境与查看时的文件仍可能变化　静态检查

[Linux 执行器](../../../remote/kagent_experiment.py#L351-L386)先快照脚本和输入，校验摘要值，再使用 `sys.executable` 或 `shutil.which("Rscript")`。[回执核验](../../../apps/desktop/src/agent/experiments/transport.rs#L168-L226)能查产物摘要等。[脚本查看](../../../apps/desktop/src/agent/experiments.rs#L370-L383)会重验摘要与作用域，[产物查看](../../../apps/desktop/ui/features/research-sidebar/experiments.js#L540-L552)则把路径和主机传给[通用阅读路径](../../../apps/desktop/src/workspace_files.rs#L452-L468)。这条路径没有带上当时的预期摘要。没有在生产主机上模拟环境漂移。

**改动**　先保存实际运行环境指纹，再增加强制匹配的环境锁。读取历史图表和数据走按内容核验的入口。锁不匹配不能静默换版本，原始产物缺失不能以同名文件顶替。复跑区分字节一致、容差内一致和无法复现。

### P1 · 关闭侧栏和退出桌面会改变自动推进能力　静态检查

[启动入口](../../../apps/desktop/src/main.rs#L442-L450)与[队列](../../../apps/desktop/src/storage/workers.rs#L14-L52)覆盖 Jobs、Evidence、Mixed、Decision。[关闭视图](../../../apps/desktop/ui/features/research-sidebar/experiments.js#L38-L53)清定时器，登记运行的这条刷新链依赖界面。远端已启动的作业可继续，桌面退出后的新规划、轮询和摘要缺少同等常驻保证。[用量记录](../../../apps/desktop/src/token_usage.rs#L124-L159)不能单独证明下发前已锁住总预算。

**改动**　将登记分析对账交给可恢复的后台工作者，前端只订阅。先验证关侧栏、关窗口、进程重启、断网重连、两个实例竞争同一任务，再提供可选常驻运行模式。派发前预占资源，超时状态未知时保留原运行编号并对账。

### P1 · 候选数据库验证已失效　已复现

桌面[实际迁移入口](../../../apps/desktop/src/storage/schema.rs#L41-L57)仍使用 v5。候选 [v6 研究表](../../../architecture/agent/storage/schema.sql#L5-L23)不是线上数据库。[验证脚本](../../../architecture/agent/storage/verify_schema.py#L66-L72)从旧文件查版本标记，8 项测试均在准备阶段失败。临时补入 `schema.rs` 文本后 6 项通过，另 2 项仍按[旧函数签名](../../../architecture/agent/storage/verify_schema.py#L114)定位清空代码。仅在内存中将新函数名映射成旧匹配名，8 项通过。未修改验证器、迁移或真实数据库。

**改动**　改用实际 Rust 初始化和清理函数在临时库测试，加入[持续集成](../../../.github/workflows/checks.yml)。在迁移前补课题范围、证据生命周期和故障回滚测试。内存适配成功仅用于定位过时的测试依赖。

## 自动运行还要继承哪些现有边界

这些是已存在的保护或能力，表格最后一列是拟增加的验收项。

| 领域 | 现有依据 | 接入新能力时的验证 |
| --- | --- | --- |
| 项目上下文与反证 | [项目指令](../../../apps/desktop/src/project_context.rs#L157-L170)有会话版本。[主张复查](../../../apps/desktop/src/agent/claim_checks.rs#L13-L27)限制搜索次数、论文与模型调用，[启动前](../../../apps/desktop/src/agent/claim_checks.rs#L48-L66)识别已有记录并绑定来源。 | 沿用指令版本、已检查项与预算。同一结论被多次追问不能重复消耗。 |
| 扩展和本地程序 | [MCP 选择](../../../apps/desktop/src/research/custom_mcp.rs#L408-L430)与[调用时版本复查](../../../apps/desktop/src/research/custom_mcp.rs#L442-L450)，[项目 Hook 绑定文件摘要](../../../apps/desktop/src/agent_hooks.rs#L317-L336)，[外部 Agent 调用](../../../apps/desktop/src/agent/acp/mod.rs#L268-L292)单独处理。 | 配置变更后旧队列不能继续使用已撤销的能力。只读跳转和播报不触发可执行 Hook。 |
| 权限、网络与凭据 | [现有四项能力](../../../apps/desktop/src/project_permissions.rs#L13-L37)有各自开关及默认值。[模型和检索客户端](../../../apps/desktop/src/network.rs#L302-L316)分开构造。[辅助程序启动](../../../apps/desktop/src/model_credentials.rs#L10-L21)已有移除模型密钥的封装。 | 现有开关不能推导出录音、云端语音或额外计算授权。检查子进程环境、日志和外发内容。 |
| 交付与更新 | [完成通知](../../../apps/desktop/src/general_notice.rs#L43-L74)考虑窗口状态和用户设置。[程序更新](../../../apps/desktop/src/updates.rs#L9-L30)记录当前与候选版本。 | 课题变化通知遵循原开关，默认不在锁屏展示研究内容。升级前后保留运行程序、模型、辅助程序和回执协议版本，验证未完成任务可以恢复。 |

## Agent 架构的 13 个检查项

每一行从当前实现推到改造建议，最后一列为设计示意。评级衡量各入口能否共同满足长期科研任务需求，不代表论文准确率。

| 检查项 | 现有实现与证据 | 评级与缺口 | 建议改变 |
| --- | --- | --- | --- |
| 1 自然语言到调用 | [Proposal](../../../crates/kagent-core/src/agent/decision.rs#L15-L22) 使用 `deny_unknown_fields` 与 `Plan { steps }`。[分析入口](../../../apps/desktop/src/agent/experiments/dialogue.rs#L205-L218)用 `strip_prefix` 识别部分指令。 | Partial · 路由依赖入口及措辞 | `"看结果" → Inspect(run)`，不得降级为启动。 |
| 2 提示词可控 | [SYSTEM 和 RESEARCH_SYSTEM](../../../apps/desktop/src/models/mod.rs#L45-L52)、[决策 SYSTEM](../../../apps/desktop/src/models/decision.rs#L5-L15) 随源码维护。 | Partial · 难从一次运行直接定位各次调用的模板和实际版本 | `prompt_ref = (id, revision, digest)` 随行动保存。 |
| 3 上下文管理 | [recent_dialogue](../../../crates/kagent-core/src/chat.rs#L950-L989) 过滤动作并裁剪，[dialogue 默认 3](../../../apps/desktop/src/session_context.rs#L10-L18)。 | Partial · 近期聊天不等于跨会话的课题状态，需隔离项目 | `load(scope, question, pinned_evidence)`，仅纳入当前课题。 |
| 4 工具结构化 | [prepare_tool](../../../apps/desktop/src/agent/service/automatic.rs#L191-L221) 验证参数，[decode_research_answer](../../../apps/desktop/src/models/mod.rs#L568-L580) 允许 `claims = Value::Null`。 | Partial · 调用约束强于结果约束 | `ClaimDraft → validate → ClaimVersion`，缺项不能进入结论。 |
| 5 统一状态 | [Queue](../../../apps/desktop/src/storage/workers.rs#L43-L52) 含 `Jobs` 等四类，[Run](../../../apps/desktop/src/agent/experiments/records.rs#L248-L265) 另存 `receipt: None`。 | Partial · 登记分析和通用作业状态边界不一致 | `StudyRun → Action → BackendRef`，保留已有执行后端。 |
| 6 启停与恢复 | [next_action](../../../crates/kagent-core/src/agent/execution.rs#L133-L145) 区分派发和观察，[advance](../../../apps/desktop/src/agent/experiments.rs#L184-L209) 混合二者。 | Partial · 部分恢复依赖视图 | `Unknown → Reconcile`，重启先观察原编号。 |
| 7 处理用户输入 | [Slot](../../../crates/kagent-core/src/agent/decision.rs#L24-L52) 结构化目标和口径，[NeedsClarification](../../../crates/kagent-core/src/agent/decision.rs#L338-L355) 等待答复。 | Partial · 有时能由项目数据解答，却会打断用户 | `resolve(slot) → evidence / alternatives / gap`，仅阻塞受影响分支。 |
| 8 控制流 | [NoProgress 与 verified](../../../crates/kagent-core/src/agent/decision.rs#L260-L365) 限制重复决策和结束条件，[store.claim](../../../apps/desktop/src/agent/dispatcher.rs#L240-L260) 先认领。 | Strong · 混合任务由宿主控制，验证范围仍是技术完成条件 | 保留 `verified(steps)`，追加独立的 `publishable(claim)`。 |
| 9 压缩错误反馈 | [citation_feedback](../../../apps/desktop/src/agent/service/automatic.rs#L768-L795) 有限纠错，[归档错误](../../../apps/desktop/src/main.rs#L384-L395) 仅 `eprintln!`。 | Partial · 部分本机失败未进入任务状态 | `ArchivePending(reason, retry_at)`，只重试归档。 |
| 10 专注的子任务 | [模板 1 至 8 步](../../../apps/desktop/src/agent/templates/mod.rs#L85-L102)，[tokio::join!](../../../apps/desktop/src/agent/templates/runtime.rs#L193-L228) 按依赖分层。[Execution](../../../apps/desktop/src/agent/templates/runtime.rs#L48-L56) 共用模型选择。 | Partial · 有分工，多个角色的相同输出缺乏独立性 | `Assignment → EvidenceRefs + Findings + Gaps`，按原始数据去重。 |
| 11 多入口 | [桌面路由](../../../apps/desktop/src/main.rs#L315-L368)完整，[远程 run_text_task](../../../apps/desktop/src/remote_access/http.rs#L151-L189) 刻意限于文本。 | Partial · 语音缺统一入口，远程限制合理 | `DesktopText / Voice → submit_turn`，维持远程只读文字边界。 |
| 12 可重放决策 | [verified](../../../crates/kagent-core/src/agent/decision.rs#L193-L201) 可单测，[evaluate](../../../apps/desktop/src/agent/decision.rs#L123-L139) 将 `propose` 与 `decision_apply` 分开。 | Partial · 课题级变化还不能只靠记录重建 | `reduce(state, event) → state, intents`，重放禁用真实调用。 |
| 13 前置取上下文 | [近期上下文](../../../apps/desktop/src/agent/service.rs#L256-L269) 和 [Catalog::load](../../../apps/desktop/src/agent/service.rs#L310-L345) 先于模型。 | Partial · 课题内重复检索、数据适配和过期证据未统一识别 | `prefetch(scope, question)` 取当前版本、冲突和已有运行，避免重复开工。 |

合计 **1 Strong、12 Partial、0 Weak**。现有模块多数有扎实的局部实现。优先把已有验证延伸到从问题到交付的全过程。单独增加模型或子 Agent 数量解决不了上述缺口。

## 验证记录

| 在基线上实际执行的命令 | 结果 |
| --- | --- |
| `cargo test --workspace --locked -- --test-threads=4` | Rust 126 + 4 + 603 = 733 通过，16 默认忽略 |
| `node --test apps/desktop/tests/*.test.cjs` | 77 通过，使用测试用桌面环境，未运行打包版 |
| WSL Ubuntu 22.04 下 `python3 -B -m unittest discover -s tests -v` | 45 通过 |
| `python -B architecture/agent/storage/verify_schema.py` | 独立候选设计验证 8 项准备失败，未计入上三组 |

**常规回归 855 项通过。** 下列临时复现独立计数。未用生产 SSH 主机、真实模型账户、在线文献库或麦克风做端到端测试。没有测量检索召回率、论文语义正确率、语音时延或科研有效性。以上代码审查不能替代这些验证。

<details>
<summary>复现工作台的提醒缺口</summary>

在仓库根目录用 Node 执行以下代码。合成材料只用于检查前端如何读取现有标记。

```js
global.window = {KagentLocale: {text: cn => cn}}
require('./apps/desktop/ui/features/research-desk/records.js')
const source = {id: 1, title: 'Synthetic source', level: 'abstract'}
const t = {
  request_id: 'r1',
  desk_literature: {project: 'A', sources: [source]},
  research_tool: {source_evidence: {
    project: 'A', sources: [{...source, text: 'No difference detected.'}],
    claims: [{text: 'The difference is significant [1].',
              missing_source_ids: [1], evidence: []}]
  }}
}
const n = window.KagentDeskRecords.collect(
  {projectPath: 'A', sessionId: 1}, [t], [], []
).get('literature:r1/1')
console.log({attention: n.attention, note: n.note})
```

</details>

<details>
<summary>只在内存里检查候选验证器的旧文本依赖</summary>

以下 Python 诊断从仓库根目录运行。修改的是测试进程读取的字符串，不代表原命令已通过。

```python
import sys, unittest
sys.path.insert(0, 'architecture/agent/storage')
import verify_schema as v
v.CHAT_RS = (v.STORAGE / 'schema.rs').read_text(encoding='utf-8') + v.CHAT_RS.replace(
    'async fn clear_session_records(', 'pub async fn clear('
)
unittest.main(module=v, verbosity=2)
```

</details>

# 一次科研调研可以迭代多少轮

在「设置 → Agent 运行」设置默认最大迭代次数。首次使用和恢复默认时为 10 轮。可以输入正整数，设置、请求与回执统一使用 32 位无符号整数，最大可表示 4,294,967,295。用模型提交文献调研或科研计划时，可以在对话框单独指定本次上限。一次模型决策消耗一轮，包括要求检索、要求结束以及返回无效结果的尝试。Rust 负责计数，并在发起下一次模型请求之前检查余额。

跨节点科研计划在首次发出模型请求前将本次用量计入 SQLite。等待 tmux 作业、回答澄清、刷新任务面板和更换模型均不会清零或增加已用轮数。若模型调用中断，任务面板显示原因，可在预算内从原证据重试。[决策领取与回写](../../../apps/desktop/src/storage/decision.rs)

## 运行实例

假设用「调研文献：图神经网络的过平滑问题」发起调研，模型预算为 **3 轮**，Crossref 每页返回 5 条。模型先请求书目，桌面读取第一页。若模型看到 5 条后建议结束，宿主会核对默认的 15 篇初筛目标并读取下一页。当只剩最后一次模型调用且来源仍有结果时，宿主沿原查询继续取证，随后用这次调用整理已有书目。页数上限、来源耗尽或连续无新增均可提前结束检索。设为本地模式时仍可预览一页。

| 位置 | 谁决定什么 | 用户怎样核对 |
|---|---|---|
| 应用设置 | SQLite 保存用户设置的预算。旧版设置中的轮数继续生效，新选项留空 | 保存 30 后重开桌面仍为 30。恢复此页默认值后，决策轮数回到 10，两个可选上限清空 |
| 发送任务 | 优先采用本次指定的轮数，再取应用默认值。一次调研使用同一模型、查询和文献筛选条件 | 发送时选定轮数。后续调整默认值只影响新任务 |
| 共享运行时 | 先计一轮，再请求模型。模型可以要求读取下一页，或基于已取得的书目结束。只使用本次查询返回的书目组装后续上下文 | 运行中显示当前轮次和读取书目的进度，服务器采样与终端轮询各自继续 |
| 证据与终止 | Rust 按 DOI 去重，为每条来源分配稳定编号。单轮请求在 32 KiB 协议预算内装入最新书目，并告知模型累计来源数。达到轮数上限或工具出错时交付已取得的来源 | 会话回执保存完整书目、实际轮数、当时的上限、工具调用数和停止原因。重开会话或将会话导出为报告都可以复查 |

本地模式下，迭代调研入口可直接做一次书目查询，计为 0 次模型决策。「检索文献」仍适合已知关键词的一次性查询。远端实验工作流凭 tmux 作业、依赖和回执推进。设置文献结果数会改变一次检索可取得的记录数；调高迭代上限会给模型更多次决定是否继续的机会。

## 检索和模型上下文的独立上限

PaperQA 分开设置一次搜索返回的候选数与交给模型的证据数。LangChain Open Deep Research 也分别限制监督循环和研究工具调用。Kagent 将这个区分用在 Crossref 分页和每轮可见的书目上。模型收到的数据是已收录书目的元数据，按收录顺序保留最近条目。[PaperQA 设置](https://github.com/Future-House/paper-qa/blob/c692d0dfeac4a0296599f7fe21a253a58b7ac12a/src/paperqa/settings.py#L643-L650) · [PaperQA 选择证据](https://github.com/Future-House/paper-qa/blob/c692d0dfeac4a0296599f7fe21a253a58b7ac12a/src/paperqa/agents/tools.py#L279-L293) · [Open Deep Research 预算定义](https://github.com/langchain-ai/open_deep_research/blob/1b7d2e80db9faa586165c60e09096dbbfd483a64/src/open_deep_research/configuration.py#L94-L119)

- **最多检索页数**限制本次迭代调研访问 Crossref 的页数。达到上限后，如果仍有决策轮数，模型可基于已有书目总结。模型再次要求翻页时，Rust 直接返回已收录书目，并记录「达到书目检索页数上限」。留空时，翻页由剩余决策轮数、实际结果和模型选择决定。
- **每轮模型可见书目条数**限制一次模型请求携带的来源数，留空时由请求容量决定。「调研文献：」命令从最近收录的 Crossref 题录中取材。自动科研在翻页时展示新题录，模型可跨批选留来源供最终答复使用。例如上限设为 2 时，可在收录 7 篇后同时归纳首批的 [4] 和第二批的 [7]。完整书目保留各篇的原编号。
- 两项设置在调研启动时读取。运行期间保存新值只影响后续任务。单次发送覆盖决策轮数时，仍沿用已保存的检索与上下文上限。

模型提交小结时，必须用 `[1]` 这样的编号引用本次书目。Rust 校验编号，引用缺失或越界时保留已取得的来源并标明模型错误。重试已完成的相同请求时，桌面在当前会话保留的记录中复用原回执。追问「任务结果」只回看已有答复。运行中的中间步骤保存在内存，桌面异常退出后可恢复已提交的回执。

### 怎样读运行回执

因轮数或页数达到上限时，对话的「执行记录」会显示本次采用的上限。点击「调整运行预算」可打开 Agent 设置，为之后的任务修改预算。历史回执使用任务当时保存的数值，缺少上限的旧记录只显示停止原因。此交互借鉴了 Wisp Science 在迭代用尽时提供设置入口的做法。[Wisp Science 基础配置](https://github.com/xuzhougeng/wisp-science/blob/main/docs/basic-configuration.md#1-配置模型)

| 停止原因 | 触发条件 |
|---|---|
| `completed` | 模型基于已取得的书目提交小结，引用编号通过检查。 |
| `iteration_limit` | 已用尽允许的决策次数。即使最后一次工具调用返回更多文献，也直接交付现有书目。 |
| `evidence_exhausted` | 查询没有可用来源，或已到最后一页、翻页未带来新 DOI 后模型仍要求继续取证。 |
| `model_error` | 模型连接、响应协议或小结引用检查失败。发送前的本地配置检查失败时，实际调用数可为零。 |
| `tool_error` | Crossref 检索出错，例如超时或限流。工具调用数包含本次失败的尝试。 |
| `local_only` | 使用本地模式完成一次书目读取，模型决策数为零。 |

共享循环只依赖决策和翻页接口，可用脚本化模型和页面重放。桌面适配器把题名、作者等书目元数据整理成下一轮的观察，为本机终端记录检索操作，并向发起请求的对话展示进度。模型适配器沿用已选服务的协议。Markdown 和纯文本导出都附带此次实际计数和停止原因。[共享循环](../../../crates/kagent-core/src/agent/research_loop.rs) · [循环测试](../../../crates/kagent-core/src/agent/research_loop/tests.rs) · [桌面接入](../../../apps/desktop/src/research/review.rs)

## 此轮新增调研的 13 个科研与深度研究 Agent

以下仓库与[第一轮设置调研](README.md)的十个仓库分别计数。星数为 2026-11-25 查阅的 GitHub 近似值，链接固定到当时核对的源码提交。表中注明了界面、配置和运行代码各自能验证的行为。

| 项目 | 可核对的实现 | 对 Kagent 的启示 |
|---|---|---|
| Alibaba DeepResearch · 20.2k | 运行器递减模型调用预算，识别最终答案，预算到头进入收尾分支。[ReAct 运行器](https://github.com/Alibaba-NLP/DeepResearch/blob/f72f75d8c3eb842f2bbbab096a12206ff66e270f/inference/react_agent.py#L136-L185) | 在模型适配器外强制检查上限，保留终止原因。 |
| dzhng/deep-research · 19.9k | CLI 分别收集检索广度和深度，长报告模式先澄清问题。[交互入口](https://github.com/dzhng/deep-research/blob/1f8f3e285bbc23e80b98a66a64effab9069f3ad4/src/run.ts#L38-L75) | 单页条数和调研轮数使用独立控件。 |
| Gemini Fullstack LangGraph Quickstart · 18.4k | 聊天中的三个力度档映射到实际初始查询数和最大循环数。[任务提交](https://github.com/google-gemini/gemini-fullstack-langgraph-quickstart/blob/e34e569de465340e42f36cd3cab4fac0c3ce7036/frontend/src/App.tsx#L103-L142) | 在发送任务的位置提供本次覆盖，并显示轮数。 |
| Microsoft RD-Agent · 15.5k | 数据科学循环支持步骤数、完整迭代数和时间限制。[循环启动参数](https://github.com/microsoft/RD-Agent/blob/484776c211e4fbbeef03e0ec00d6bbee7362a4f4/rdagent/app/data_science/loop.py#L35-L45) | 分别定义模型决策、检索操作和远端实验步骤的单位。 |
| Sakana AI Scientist · 15.0k | 启动器可选择实验模板、想法数、并行进程、GPU 和是否检查新颖性。[命令行选项](https://github.com/SakanaAI/AI-Scientist/blob/1de1dbc1f4ee2c5f61e9c94348d55eb51d7fa2eb/launch_scientist.py#L31-L84) | 远端实验的并行度应由调度器独立管理。 |
| LangChain Local Deep Researcher · 9.4k | Studio 和环境变量可配置所用模型、搜索引擎及研究轮数，文档解释配置优先级。[项目配置](https://github.com/langchain-ai/local-deep-researcher/blob/96555649619b9c482442f2cba043312bd7692507/README.md#L57-L75) | 明确默认值与任务级覆盖的优先级。 |
| MiroThinker · 8.5k | 编排器分别保存有效轮数上限和尝试数上限，主 Agent 和子 Agent 各自有预算。[编排器](https://github.com/MiroMindAI/MiroThinker/blob/1c4253f6774bf40314271a827304b842100e054c/apps/miroflow-agent/src/core/orchestrator.py#L378-L393) | 模型返回协议错误也消耗本次尝试，避免无上限重试。 |
| MindSearch · 6.9k | 规划器受最大轮数约束，生成回答节点可提前结束。[规划器循环](https://github.com/InternLM/MindSearch/blob/7952c5f8a956fe6a44228a6a7d528a35340e7c87/mindsearch/agent/mindsearch_agent.py#L56-L115) | 在有书目证据时允许提前给出结论。 |
| Agent Laboratory · 5.9k | 实验 YAML 将论文数、求解步数、写作步数和阶段模型分开。[实验配置](https://github.com/SamuelSchmidgall/AgentLaboratory/blob/d9017d90e329112d2a80b7712f37ee9094d2cd27/experiment_configs/MATH_agentlab.yaml#L1-L28) | 以后的实验与写作阶段分别设预算，并保持阶段名称可见。 |
| HKUDS AI-Researcher · 5.9k | 环境模板分别定义研究模型、低成本模型、计算绑定和工作区。[模板](https://github.com/HKUDS/AI-Researcher/blob/6183315df2d475fbfd123ea7a0756cc54a632d57/.env.template#L2-L26) | 模型、检索工具与计算主机通过不同的配置和服务接入。 |
| Jina DeepResearch · 5.3k | 运行代码跟踪 token 消耗，为最终作答预留预算。[Agent 运行器](https://github.com/jina-ai/node-DeepResearch/blob/5ece300e77c84c871f4f46a5ab13414ab53aae9f/src/agent.ts#L469-L523) | 收尾也有成本。Kagent 在迭代预算用完时由 Rust 整理已取得的书目。 |
| AIDE · 1.6k | 设置文件分别定义数据目录、优化目标、最大步数、执行超时和模型角色。[默认配置](https://github.com/WecoAI/aideml/blob/b39bb0e145e7785bcbc29e1b5d123f01d8f04c2c/aide/utils/config.yaml#L1-L65) | 实验执行时限与模型预算属于不同阶段。 |
| WebThinker · 1.5k | 每题搜索次数与 token 预算共同限制继续检索。[检索判定](https://github.com/RUC-NLPIR/WebThinker/blob/db387eb3261de9b5e2db7d2d7fb20af2aceb7882/scripts/run_web_thinker.py#L463-L472) | 分别向用户报告模型决策次数、实际工具次数。 |

另通过 Context7 核对了 Hugging Face smolagents 的 `max_steps`。它在常规步骤用尽后可以再发起一次最终答案请求。Kagent 的设置约束实际模型决策请求的总数，最后一轮结束后直接从已有数据生成回执。这一差别在最大值设为 1 时就能验证。[smolagents 官方 API](https://huggingface.co/docs/smolagents/reference/agents) · [运行实现](https://github.com/huggingface/smolagents/blob/d0ec5966bd0bc723988a62f91ae81ffacdddd2fe/src/smolagents/agents.py)

## 后续扩展顺序

1. **项目默认值。** 以项目身份保存预算，加入「继承应用默认值」操作。验收时打开两个项目，分别提交继承和覆盖的任务，核对运行回执中的取值及来源。配置分层可参考 Nextflow 的实际优先级。[Nextflow 配置文档](https://github.com/nextflow-io/nextflow/blob/273c22a94a420f7743a609e8a50facfd2c53a712/docs/config.mdx#L10-L20)
2. **可恢复的逐轮记录。** 将每次决策、读到的 DOI、页码和终止原因存为运行事件。退出桌面后可由用户检查最后一个已确认步骤，再决定是否继续。当前进度事件面向运行中的窗口，重开会话能查看已落盘的最终回执。
3. **跨服务器实验预算。** 在远端任务合同上独立记录实验次数、运行时长和绑定的节点。以同时运行两个 tmux 作业、其中一台掉线为验收场景，检查等待与重连期间的模型调用计数。

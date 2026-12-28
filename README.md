# OmicFlow 科研工作台

[新交付的 8 项科研复核功能与使用入口](architecture/agent/research-evidence.md) · [7 个开源项目设计对照](architecture/reviews/8861b42/README.md) · [修复前的漏检复现](architecture/reviews/8861b42/pagination.html)

[P0、P1、P2 的 16 项科研功能与使用入口](architecture/agent/research-review.md) · [20 个开源项目的设计对照](architecture/reviews/8adc8da/README.md) · [配对比较演示](architecture/reviews/8adc8da/paired.html)

[11 项科研功能与验收](architecture/reviews/5b5e5ec/README.md) · [上一轮九项功能](architecture/reviews/c8eabe0/README.md) · [PDF 精读](apps/desktop/PDF.md) · [交互分析与笔记助手](apps/desktop/NOTEBOOK.md) · [项目移交与原件核对](apps/desktop/HANDOFF.md)

OmicFlow 是一个 Rust 桌面科研 Agent。打开项目，在 **课题工作台** 查看自动归档的文献、分析回执、假设和 Agent 协作记录。换会话后仍能回查同一课题的原句、缺口和历史版本。课题日志和团队复核单可按需使用。

**请同行复核一条判断。** 展开「课题工作台 → 查看依据和历史版本」，在一条文献判断或一份分析回执下打开复核入口。可先预览并复制不带已有意见的复核单，再把同事的意见和理由记到原版本。新版本须重新判断。[复核流程与证据限制](architecture/agent/research-desk.md#逐条复核归档证据)

试着说或输入 **“联合检索 城市绿地与气温”**。工作台会分别展示主题文献、反例线索、数据集和本地文件检查。用[站点温度示例](architecture/agent/study-workflow.md)可以接着做一次锁定比较，点图表回查原始结果行，再看复算与更正怎样影响判断。

在 Windows 上点击对话框的 **语音**，试说“看数据”“打开第二篇”“读摘要”“看验证计划”“有什么变化”。说“停一下”可暂停播报，“接着说”可恢复。识别与朗读在本机完成，公开检索词发往启用的检索服务，PubMed 经 Anthropic 连接，自由讨论的文字会交给所选模型。[课题档案、语音使用和证据边界](architecture/agent/research-desk.md)

Windows 本机负责检索，已登记的 Python 或 R 分析在 Linux 服务器上运行。可在启动前检查代码，结束后对照该次脚本快照、输入、关键阶段、日志和产物。已有节点请一起更新 [remote/](remote/) 下的辅助程序。环境锁目前支持 Python 3.8 及以上的标准库流程。[登记分析并核对结果](apps/desktop/WINDOWS.md#在-linux-服务器上运行已登记的实验)

在「设置 → AI 配置」中可以保存专家指令、编排多步工作流，并为选中的对话文字绑定快捷动作。例如，选取一段论文摘要，使用绑定「证据审读」的动作，核对输入框里的材料后发送。当前模型会分别提取结论和依据，再将两步结果交给核对步骤。各步回答随会话保存。[工作流使用说明](apps/desktop/WINDOWS.md#本机先做一次调研)

在 Windows 仓库根目录运行 `cargo run --locked -p kagent-desktop` 启动桌面程序。服务器接入步骤、支持的科研指令和 Agent 设计见[项目指南](agent.md)。

**下载 Windows x64 开发版**　登录 GitHub，打开 [dev 分支的 Checks 记录](https://github.com/bai123350/OmicFlow/actions/workflows/checks.yml?query=branch%3Adev+event%3Apush)，选择对应提交的成功运行。在 Summary 中点击 **Download OmicFlow for Windows x64**，或在 Artifacts 中下载 `OmicFlow-dev-构建号.尝试次数-提交短码-windows-x64.zip`。压缩包保留 14 天。完整解压后，在装有 WebView2 的 Windows 上双击 `OmicFlow.exe`。开发版沿用应用版本号，可用文件名和摘要中的 SHA-256 核对具体构建。

每次推送 `dev` 都会运行 Rust、界面和 Linux 测试。三组通过后才编译 Release、解压核对并用实际 EXE 验证并发任务、重启和桌面启动，全部通过后上传。手动构建同一提交可在该次运行中选择 **Re-run all jobs**。若 Actions 显示 **Run workflow**，选择 `dev` 即可构建最新提交。GitHub 的新建运行按钮取决于默认分支上的工作流声明。其他分支和拉取请求只执行检查。

Windows x64 桌面版也可解压后运行 `OmicFlow.exe`。在项目对话中发送 `跨节点研究：图神经网络评测；node-a /srv/exp-a；node-b /srv/exp-b`，本机会检索公开书目，两台已登记的 Linux 服务器分别汇总各自目录的 `metrics.csv`。从侧栏「任务」或对话回执打开计划，可查看 DOI、每台机器的原始统计、作业编号和退出码。关闭桌面后再次打开，可以用原编号继续查询。[桌面版快速开始](apps/desktop/WINDOWS.md)

窗口顶部提供侧栏开关、后退和前进，以及「文件、编辑、视图、帮助」菜单。按 `F10` 聚焦菜单栏，用方向键选择命令。按 `Alt + ←` 或 `Alt + →` 切换已访问的项目页面和工作台。

选择模型后，可在对话框发送 `科研计划：比较两组图分类实验；文献：graph classification benchmarks；指标：accuracy；node-a /srv/exp-a；node-b /srv/exp-b`。模型分轮选择步骤、询问实验口径，并根据已收到的证据申请结束。在「研究计划」里可以回答问题、为该任务换模型、补充要求、暂停、恢复或取消。点击报告中的指标可回查绑定目录、原始回执、核验项及关键日志。取消时节点掉线会显示待确认，重开桌面后沿用原任务继续核对。[科研决策与回放](architecture/agent/loop/replay.md)

两台服务器都把划分写成 `test` 时，0.6.0 可以进一步核对这个划分包含哪些样本。在各节点的 `metrics.csv` 旁准备 `split.csv` 和第 2 版 `experiment.json`。节点就地计算样本集合摘要，工作台展示两边的集合是否一致，以及各自的观测数、均值和范围。发送 `导出研究报告` 可将本会话在当前项目创建的最近计划保存为 Markdown，指定计划可用 `导出研究报告 <任务编号>`。对话返回项目 `reports/` 下的文件路径和 SHA-256。部分结果也可先保存一版。[双节点示例与导出说明](apps/desktop/WINDOWS.md#比较两台服务器的实验指标)

如果需要检查每个指标是否覆盖约定的样本，0.7.0 支持第 3 版清单。在逐样本的 `metrics.csv` 中加入 `sample_id` 列，工作台会将每个指标有数值的样本集合与该节点的划分核对。即使两台服务器声明了同样的测试集，也能发现指标文件少记或换掉样本的情况。[逐样本指标示例](apps/desktop/WINDOWS.md#核对每个指标覆盖的样本)

0.8.0 可以进一步检查分类预测是否支持上报的准确率。在第 4 版清单中登记 `predictions.csv` 的摘要，节点会按样本编号核对真实标签、预测标签与逐样本 `accuracy`。即使两处记录错误恰好抵消，任务面板和报告仍能列出该节点的不符数。[原始预测示例](apps/desktop/WINDOWS.md#用原始预测复核分类准确率)

启动后，独立的项目首页占满窗口。选择「新建项目」并填写名称和父文件夹，或用「打开文件夹」加入已有资料，即可进入科研工作台。在工作台点击「整理此项目文献」会把目录填入对话草稿，发送后由本机盘点文献。左侧「返回项目首页」可回到最近项目，草稿和服务器监测持续保留。远端任务使用需求中指定的 Linux 工作目录。

工作台左侧的「会话」可新建、切换科研对话或跳到当前会话的某条消息。已保存的会话在重启后可继续，各项目共用会话列表与服务器任务回执。

0.10.0 默认向 Agent 提供「论文精读」「方法审读」和「论文对读」。选好模型后，在对话中说明阅读目的并粘贴原文，Agent 会使用相应技能。在「设置 → 技能」可逐项关闭或重新启用。PubMed 有独立的「设置 → 连接」开关，默认开启。发送 `PubMed检索：forecasting accuracy` 或 `PubMed摘要：33241247` 即可联网检索，无需配置模型。[Windows 操作示例](apps/desktop/WINDOWS.md#通过-pubmed-找论文并审读)

在侧栏 Skills 选择「论文筛选」，用独占一行的 `---` 分隔筛选标准和一篇论文的摘要或原文。工作台给出纳入、排除或待核实的建议，并核对引文出现在所给论文材料中。[筛选示例](apps/desktop/WINDOWS.md#通过-pubmed-找论文并审读)

选好模型后，可在普通对话中直接请求查论文、预印本、数据集或技术报告。默认启用 13 项只读科研 MCP，可在「设置 → 连接」单独开关。项目挂载的 WispStudy 和已启用的科研 Skill 也可由模型选用。回执列出实际取得的来源。[科研 MCP 目录](apps/desktop/WINDOWS.md#默认科研-mcp) · [挂载 WispStudy](apps/desktop/WINDOWS.md#挂载-wispstudy-文献库)

0.11.1 的自动文献调研会接着已确认的游标翻页。例如「只用 PubMed 调研 12 篇肝癌相关文献」会按 5、5、2 条取题录。展开对话中的执行记录可以核对各批结果，发送「继续检索」可沿原检索式接着查。点名两库时，书目还会标出每条文献来自哪些数据库。[桌面调研示例](apps/desktop/WINDOWS.md#通过-pubmed-找论文并审读)

MCP 设置页展示当前项目 `.mcp.json` 的服务名。0.11.0 在 Skills 设置页和侧栏清单中展示项目技能的名称、用途、相对路径和配置问题。修改 `SKILL.md` 的用途说明后，手动刷新或等待自动检查即可看到更新。内置服务和技能的启用状态保存于本机，对各项目生效。「设置 → 模型」可重新读取已配置服务的模型目录。[项目技能示例](apps/desktop/WINDOWS.md#查看项目技能)

「设置 → 软件更新」可查看当前版本。已接入发布通道的构建支持检查新版、查看更新说明、下载验签并手动安装。源码构建会显示发布通道的实际配置状态。[桌面发布与签名更新](apps/desktop/UPDATES.md)

在项目首页或工作台左下角打开「设置」，在工作台也可以按 `Ctrl + ,`。可以调整发送快捷键、主题、对话与终端字号，也可以管理模型服务、接入 SSH 服务器、查看项目扩展。「模型与服务」内置 OpenAI、Anthropic、Gemini、DeepSeek、通义千问、Kimi、智谱 GLM 和 OpenRouter，并支持远端 Ollama 或其他 OpenAI Chat Completions 兼容服务。选服务商、输入密钥和模型 ID，点击「保存并使用模型」后即可回到对话。输入框右下角也可搜索和切换模型。Windows 凭据管理器保存密钥，SQLite 保存模型选择。[模型配置与兼容范围](agent.md#多模型接入)

在「设置 → 常规 → 界面语言」选择简体中文或 English，工作台和项目首页会立即切换，下次启动会沿用此选择。项目名称、对话内容和终端输出保留原文。

设置中可搜索「年份」「Markdown」等关键词。「文献检索」控制下一次 Crossref 查询的数量、年份、排序和文献类型。「项目记忆」按主机和工作目录查看偏好与命名记忆，也可撤回一条命名记忆。这些入口的设计依据见[十个开源科研项目的设置对照](architecture/agent/settings/README.md)。

「报告与导出」会把当前会话**已保存的全部轮次**写入当前项目的新文件，包括已归档的早期对话。可选择是否包含提问和采样依据。模型的近期对话上下文和远程共享视图最多各取最近 16 轮。分享导出文件前，请检查早期内容是否适合公开。

「设置 → 会话」可调整最大决策轮数（初始 10）、书目检索页数和每轮模型可见的书目条数。打开项目后，将「设置范围」切到「当前项目」即可保存该项目的三项预算，或恢复沿用应用设置。选择模型并发送 `调研文献：图神经网络的过平滑问题` 时，还可以只调整这一次的决策轮数。回执和导出报告使用任务当时的预算。[预算生效规则](architecture/agent/settings/iterations.md)

发送消息后，对话会在答复上方显示执行记录和用时。点击步骤可展开或收起模型请求、文献检索或本机操作的输出。重新打开会话后仍可查看已保存的记录。

工作台默认展开对话区。点击顶部「终端」可展开 Windows 本机命令行和各台服务器的 tmux 终端。打开项目后，本机终端会显示 PowerShell 查询到的实际目录，点击「列文件」可查看文件名。对话触发的模型请求和文献工具也会在同一栏显示操作和结果。远端栏直接展示当前作业的命令、目录和输出，可用作业下拉框回看最近的退出码和输出末尾。已有服务器需同步更新本仓库的 `remote/` 辅助程序以启用已结束作业回看。

## 代码放在哪里

在「研究 → 运行项目实验」登记服务器上的 Python 或 R 脚本后，可以在对话中让 Agent 选择输入与参数并实际计算。站点示例生成数值指标，订单示例将 CSV 加工成 TSV。服务器在 SSH 断开后继续运行，重开会话可用原编号查看输出文件、摘要和日志。[实验登记与站点示例](apps/desktop/WINDOWS.md#在-linux-服务器上运行已登记的实验) · [Python 和 R 数据集示例](apps/desktop/WINDOWS.md#用-python-或-r-在服务器处理数据集)

如果同一现象有多种解释，可以让 Agent 提出两个竞争假设，列出各自的依据和可观测预测，再从项目已登记的实验里选择能区分它们的计算。缺少关键观测时，方案会列出需要补充的数据。[竞争假设与区分实验](apps/desktop/WINDOWS.md#竞争假设与区分实验)

| 要修改的内容 | 入口 |
|---|---|
| 科研需求如何解析、任务如何规划、项目记忆和执行合同 | [共享 Agent](crates/kagent-core/src/agent/) |
| 科研任务如何循环推进、与服务器交互并验收证据 | [循环架构](architecture/agent/loop/README.md) · [服务器协议](architecture/agent/loop/servers.md) |
| Skills、MCP、记忆与上下文的现状、设计及验收 | [Agent 专题设计](architecture/agent/) |
| 会话上下文、选机、资源采样和输出协议 | [核心库](crates/kagent-core/src/) |
| 对话如何调用模型、工具、调度器和任务回执 | [桌面 Agent](apps/desktop/src/agent/) |
| 供应商协议和模型选择 | [模型适配器](apps/desktop/src/models/) |
| 桌面设置、外观偏好与模型凭据 | [设置界面](apps/desktop/ui/features/settings/) · [Windows 凭据存储](apps/desktop/src/model_credentials.rs) |
| 本机文献目录、Crossref 检索和 DOI | [科研工具](apps/desktop/src/research/) |
| 项目首页、创建本机文件夹、恢复最近项目 | [独立首页](apps/desktop/ui/projects.html) · [页面交互](apps/desktop/ui/features/projects/) · [项目登记](apps/desktop/src/projects/) |
| 主机采样、SSH 和远端 tmux 通信 | [桌面主机适配器](apps/desktop/src/servers/) |
| 会话、任务、关键输出和 SQLite 脚本 | [桌面存储](apps/desktop/src/storage/) |
| 科研数据库的表、文件布局、报告溯源和迁移 | [表设计](architecture/agent/storage/README.md) · [候选 SQLite DDL](architecture/agent/storage/schema.sql) |
| 常驻科研对话、模型选择器、结果和回执的展示 | [对话界面](apps/desktop/ui/features/chat/) |
| 工作台侧栏、会话切换和项目扩展清单 | [侧栏界面](apps/desktop/ui/features/sidebar/) · [会话存储](apps/desktop/src/storage/sessions.rs) · [扩展发现](apps/desktop/src/projects/extensions.rs) |
| 本机状态、多服务器分栏和终端展示 | [主机界面](apps/desktop/ui/features/fleet/) |
| 窗口结构、全局布局和主题 | [页面入口](apps/desktop/ui/index.html) · [工作台样式](apps/desktop/ui/styles/) |
| 部署到 Linux 的辅助脚本 | [远端执行程序](remote/) |

共享核心定义任务规则和执行接口，桌面 Agent 接入 SQLite、模型供应商和操作系统。将来新增 CLI 时可直接依赖 `kagent-core`。UI 由 Tauri 从 `apps/desktop/ui/` 打包，修改对话或主机功能时，在各自目录中一起维护脚本和样式。

## 验证入口

Windows 上的界面回归使用独立的 Chrome Headless Shell。首次运行时，从 [Chrome for Testing](https://googlechromelabs.github.io/chrome-for-testing/#stable) 下载 Stable 的 `chrome-headless-shell`（win64），将 ZIP 解压到仓库根目录下的 `target/test-browser/`。默认可执行文件为 `target/test-browser/chrome-headless-shell-win64/chrome-headless-shell.exe`。已有独立测试浏览器时，可用 `CHROMIUM` 指定其路径。

| 验证范围 | 从仓库根目录运行 |
|---|---|
| 核心规则及协议 | `cargo test --locked` |
| 核心与桌面 Rust | `cargo test --workspace --locked` |
| 桌面多窗口尺寸与交互 | `node --test apps/desktop/tests/terminal-ui.test.cjs` |
| Linux 上的 tmux 生命周期与输出 | `python3 tests/test_tmux_job.py -v` |
| Windows 本机 PDF、证据定位和科研工具交互（需 Node.js 22+、WebView2 和可用的本机调试端口） | `node apps/desktop/tests/intervention-smoke/desktop.mjs <解压后的 OmicFlow.exe> --pdf --research` |
| Windows 桌面、两台隔离 Linux 测试节点与报告落盘 | `node apps/desktop/tests/intervention-smoke/desktop.mjs <解压后的 OmicFlow.exe> --comparison` |
| 同名划分的样本核验、报告和重启回放 | `node apps/desktop/tests/intervention-smoke/desktop.mjs <解压后的 OmicFlow.exe> --split` |
| 逐指标样本覆盖、报告和重启回放 | `node apps/desktop/tests/intervention-smoke/desktop.mjs <解压后的 OmicFlow.exe> --observations` |
| 原始分类预测复核、报告和重启回放 | `node apps/desktop/tests/intervention-smoke/desktop.mjs <解压后的 OmicFlow.exe> --predictions` |

Rust 集成用例随所属 crate 维护，远端辅助程序的黑盒测试在根目录的 [tests/](tests/) 下。运行 Windows、WSL 和 tmux 联调的完整命令见[项目指南的验证说明](agent.md#git-提交约定)。

## 开源布局参考

Goose 将 Agent、模型供应商和会话作为独立模块。OmicFlow 借鉴这一分工，并把科研工具单列，便于继续增加文献来源。[Goose 核心目录](https://github.com/aaif-goose/goose/tree/03a343f9fe309a2c2cfe63a5561cbfe9ab38762e/crates/goose/src)

GitButler 把桌面应用和可复用的 Rust crates 分开。OmicFlow 相应地将桌面入口放在 `apps/desktop/`，将共享核心放在 `crates/kagent-core/`。[GitButler 桌面目录](https://github.com/gitbutlerapp/gitbutler/tree/082d06d0431e150667a53f5a12d8b8a5892b6770/apps/desktop/src) · [GitButler Rust crates](https://github.com/gitbutlerapp/gitbutler/tree/082d06d0431e150667a53f5a12d8b8a5892b6770/crates)

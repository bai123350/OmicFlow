# MCP 科研服务接入设计

桌面端通过 Streamable HTTP 连接 Anthropic 托管的 PubMed MCP。用户发送检索或摘要指令后，客户端执行 `initialize` 握手并按协商版本调用工具。检索使用 `search_articles`，按 PMID 获取记录使用 `get_article_metadata`。对话保留题名、PMID 和 PubMed 记录链接。仓库的 `.mcp.json` 提供同一服务的客户端配置。[PubMed 连接器](https://claude.com/marketplace/connectors/pubmed) · [客户端实现](../../../apps/desktop/src/research/pubmed.rs) · [MCP 配置](../../../.mcp.json)

PubMed 默认启用。模型按用户问题选择来源和技能。自动查题录时，宿主固定检索词，首批默认取 5 篇。若用户只需少量文献，模型可以缩小批量。只要还有结果且预算允许，模型就会看到已经取得的题名、全局编号、累计收录篇数和上游匹配数，再决定是否继续。下一批使用实际返回的 PMID 数推进 `retstart`，仅为新 PMID 取元数据。回答引用本轮可见的来源，完整书目随对话保存。单独发送 `PubMed检索：肝癌` 仍可快速预览首批题录。[对话选择](../../../apps/desktop/src/agent/service/automatic.rs) · [取下一批的条件](../../../apps/desktop/src/agent/service/automatic/retrieval.rs)

Wisp Science 将每次工具结果按调用 ID 写回模型上下文。它的 PubMed 适配器用 NCBI ESearch 提供总命中数、PMID 和下次起始位置。OmicFlow 借鉴这两点，由 Rust 管理游标和去重，模型在可用预算内判断是否还需要更多证据。每批的新增篇数与累计数量显示在可展开的执行记录里。后续检索失败时，答复保留已经取得的题录及原因。[Wisp Science 的工具反馈](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/crates/wisp-core/src/agent.rs#L857-L869) · [Wisp Science 的 PubMed 分页](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/crates/wisp-bio/src/pubmed.rs#L330-L360)

项目 `.mcp.json` 可直接挂载 `wisp-study`，指定库 ID。本机环境变量 `OMICFLOW_WISP_STUDY` 选择已安装的 CLI。模型选中且配置仍匹配时，宿主按需启动固定的 `mcp --read-only`，通过 stdio 核对库 ID，先查询全文后按需查询题录。论文 ID 和页码由宿主生成回执。设置与侧栏显示挂载就绪状态。Crossref 书目检索和 SSH/tmux 实验沿用各自的适配器。[WispStudy 实现](../../../apps/desktop/src/research/wisp_study.rs) · [配置示例](../../../apps/desktop/WINDOWS.md#挂载-wispstudy-文献库)

### 核对回答中的引文

需要比较研究方法或结果时，模型可在 PubMed 检索中启用摘要阅读，并选择本次已取得的来源编号。宿主把编号映射回 PMID，优先使用检索回执中的摘要，缺少字段时再补取。来源从题录升级为摘要后沿用原编号，整理答复的记录显示模型实际读到的编号范围。Wisp Science 也按 PMID 将书目与摘要关联。[Wisp Science PubMed 元数据实现](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/crates/wisp-bio/src/pubmed.rs#L85-L125)

点击正文中的 `[3]` 会定位到同一条回答的第 3 条书目。可在书目里打开来源，也可选择“返回引用处”回到刚才那句话。每条回答各自解析编号，历史会话使用相同的规则。Wisp Science 的研究历程支持从摘要定位到对应的研究记录，OmicFlow 将这个设计用于文献综述与书目之间的核对。[Wisp Science 研究历程](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/ui/src/research_journey.rs#L646-L653) · [回答与书目视图](../../../apps/desktop/ui/features/chat/answer-view.js)

Wisp Science 的文献综述 Skill 建议从关键词结果中选出有关论文，追查它引用的研究和后续引用它的研究。OmicFlow 的模型用当前书目的来源编号选择起点与方向，每个方向最多返回五条候选。每条收录的关系与书目一起保存，来源旁的发现途径可以定位到起始论文。OpenAlex 的引用关系来自书目索引，研究结论还需查阅相应的摘要或原文。[Wisp Science 文献综述](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/skills/literature-review/SKILL.md#L69-L82) · [OpenAlex 引文覆盖与匹配](https://help.openalex.org/data/works/citations/)

追引时，若两端的出版年与引用方向冲突，或一个作品合并了同刊多个已出版 DOI 和多个 PMID，桌面端把有疑问的条目留在可展开的执行记录中，摘要统计和正式书目中只收录通过检查的关系。例如一篇 2023 年的肝癌综述引用的是 Sung 等人的 2021 年全球癌症统计。实测时，OpenAlex 把另一版 2026 年论文的 DOI 放在同一作品记录中。执行记录保留该作品链接，研究者可对照出版方原文核对版本。[原文参考文献](https://www.frontiersin.org/journals/cellular-and-infection-microbiology/articles/10.3389/fcimb.2023.1140126/full) · [2021 年论文](https://pubmed.ncbi.nlm.nih.gov/33538338/) · [2026 年论文](https://pubmed.ncbi.nlm.nih.gov/42417444/)

## 内置科研 MCP 目录

wisp-science 将可用来源登记成连接器，并让宿主决定何时启动、暴露哪些工具。OmicFlow 采用同类目录。PubMed 使用上游提供的 Streamable HTTP，另外 12 个服务由 OmicFlow 自身托管，通过标准输入输出提供真正的 MCP `initialize`、`tools/list` 和 `tools/call`。每个服务提供只读的 `search`，OpenAlex 还提供 `expand_citations`。各工具连接所选来源的公开 API。桌面在进程内调用已启用来源的只读实现，外部客户端可逐个启动对应的 stdio 服务。WispStudy 仍从项目挂载。[wisp-science 的 MCP 目录](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/docs/mcp.html) · [MCP stdio 规范](https://modelcontextprotocol.io/specification/2025-06-18/basic/transports#stdio) · [本机 MCP 宿主](../../../apps/desktop/src/research/sources/stdio.rs)

| 服务 ID | 用途与上游 |
|---|---|
| `pubmed` | 生命科学和医学题录、摘要。[连接器](https://claude.com/marketplace/connectors/pubmed) |
| `crossref` | 跨学科 DOI 出版题录。[Crossref REST](https://www.crossref.org/documentation/retrieve-metadata/rest-api/) |
| `open-library` | 学术图书、专著与版本题录。[Open Library 搜索 API](https://openlibrary.org/dev/docs/api/search) |
| `arxiv` | 数学、物理、统计和计算机等方向的预印本。调用按上游要求串行限速。[arXiv API](https://info.arxiv.org/help/api/user-manual.html) · [速率条款](https://info.arxiv.org/help/api/tou.html#rate-limits) |
| `openalex` | 搜索跨学科作品，从一篇论文查找它引用的论文和引用它的研究。[OpenAlex 引文数据](https://help.openalex.org/data/works/citations/) · [匿名访问](https://help.openalex.org/api/authentication/) |
| `doaj` | 开放获取期刊的文章题录。[DOAJ API](https://doaj.org/docs/api/) |
| `datacite` | 带 DOI 的数据集、软件和研究产物。[DataCite REST](https://support.datacite.org/docs/rest-api) |
| `zenodo` | 开放研究仓储中的数据、软件和提交记录。[Zenodo Records](https://developers.zenodo.org/#records) |
| `figshare` | 已公开的科研数据与图表记录。[Figshare API](https://docs.figshare.com/v2/) |
| `dryad` | 专门的数据集仓储。[Dryad 搜索](https://github.com/datadryad/dryad-app/blob/main/documentation/apis/search.md) |
| `geo` | NCBI GEO 的 GSE 系列。先用 [ESearch 和 ESummary](https://www.ncbi.nlm.nih.gov/geo/info/geo_paccess.html) 核对目录记录，再按[引用规范](https://www.ncbi.nlm.nih.gov/geo/info/linking.html)生成系列页链接。 |
| `nasa-ntrs` | NASA 公开技术报告和科研会议文献。[NASA NTRS OpenAPI](https://ntrs.nasa.gov/api/openapi/) |
| `loc-archives` | 美国国会图书馆的历史地图、照片和手稿目录。[Library of Congress API](https://www.loc.gov/apis/json-and-yaml/requests/parameters/) |

启动对话时只提供启用服务的名称和用途。模型选择 `source_search` 后，宿主核对所选服务和检索词，再调用该来源的只读检索入口。Crossref、Open Library、arXiv、OpenAlex、DOAJ、NASA NTRS 支持逐页检索，模型每次最多取得五条新记录。外部 MCP 客户端可通过 `OmicFlow.exe --mcp-source arxiv` 挂载服务，使用从 0 开始的 `page_index` 读取指定页面。省略该参数时读取首页。数据集和档案服务返回单批目录记录。[目录代码](../../../apps/desktop/src/research/sources.rs) · [MCP 调用合同](../../../apps/desktop/src/research/sources/stdio.rs)

## 后续通用宿主的调用路径

Kagent 桌面端充当 MCP 宿主，按稳定服务标识发现和调用各文献服务。当前 PubMed 与 WispStudy 使用固定的科研工具合同。后续可按以下约定扩展逐服务授权、目录发现和资源读取。Windows 本机承担调研，Linux 计算步骤沿用现有作业流程。[接入选型](../research-tooling.md#mcp-选型) · [桌面 Agent 服务入口](../../../apps/desktop/src/agent/service.rs)

1. **发现。** WispStudy 试点用 `initialize` 协商兼容版本。支持 `2026-07-28` 的服务可使用 `server/discover`，从服务声明选择支持的版本和能力，并在请求中携带协议规定的元数据。客户端按服务声明分页读取 `tools/list` 或 `resources/list`，按服务标识区分同名条目。没有兼容版本时给出诊断。[WispStudy 握手](https://github.com/xuzhougeng/WispStudy/blob/9c53597e8541bb7628104900aa37f331732205d0/crates/core/src/mcp.rs#L9-L54) · [服务发现](https://modelcontextprotocol.io/specification/2026-07-28/server/discover)
2. **检索。** 用户选用某个索引后，宿主将当前调研步骤绑定到服务和工具。Rust 检查工具是否属于该步骤允许的只读操作，并依照 `inputSchema` 校验查询参数，再调用 `tools/call`。如果服务支持资源读取，用户选择该服务列出的资料时，客户端向同一来源发送 `resources/read` 并传入条目 URI。工具目录和资料内容都带来源标记。[工具协议](https://modelcontextprotocol.io/specification/2026-07-28/server/tools) · [资源协议](https://modelcontextprotocol.io/specification/2026-07-28/server/resources)
3. **返回证据。** 对话显示服务名、题名、标识符（有 DOI 时显示 DOI）和读取时间。任务记录关联服务标识、工具名或资源 URI、任务步骤及调用结果。交给模型的是当前步骤需要的引文或摘要。后续查询“任务结果”读取已保存的来源记录。[上下文设计](../context/) · [记忆设计](../memory/)
4. **中断与恢复。** 只读检索可在限定次数内重试，重新连接后刷新能力目录。服务返回工具执行错误时，保存错误类别和所属步骤。将来接入有副作用的操作时，发送后失去响应会使该步骤进入待核对状态，由操作编号或外部回执确认执行结果。[现有操作引用与回执](../../../crates/kagent-core/src/agent/execution.rs)

## 首个增量的验收

用本机模拟服务提供一个书目检索工具和一条可读资源。输入示例关键词，核对工具的业务参数只有检索词、对话引用能定位到同一条记录、远端作业数为零。再让服务仅声明资源能力，验证工具调用次数为零。断开只读请求后恢复连接，确认重试有界且只产生一份最终书目。最后重开桌面，在模拟服务离线时调出已保存的结果。

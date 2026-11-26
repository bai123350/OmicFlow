# MCP 科研服务接入设计

桌面端通过 Streamable HTTP 连接 Anthropic 托管的 PubMed MCP。用户发送检索或摘要指令后，客户端执行 `initialize` 握手并按协商版本调用工具。检索使用 `search_articles`，按 PMID 获取记录使用 `get_article_metadata`。对话保留题名、PMID 和 PubMed 记录链接。仓库的 `.mcp.json` 提供同一服务的客户端配置。[PubMed 连接器](https://claude.com/marketplace/connectors/pubmed) · [客户端实现](../../../apps/desktop/src/research/pubmed.rs) · [MCP 配置](../../../.mcp.json)

PubMed 默认启用。「设置 → MCP」提供独立开关，并列出当前项目 `.mcp.json` 声明的服务名。关闭 PubMed 后，新的科研请求会在连接前检查设置。下面的通用宿主设计用于后续接入任意项目服务。Crossref 书目检索和 SSH/tmux 实验继续使用各自的适配器。[项目清单读取](../../../apps/desktop/src/projects/extensions.rs) · [Crossref](../../../apps/desktop/src/research/crossref.rs)

## 通用宿主的角色与调用路径

Kagent 桌面端充当 MCP 宿主，每个已启用的文献服务有自己的客户端和稳定的服务标识。首版拟先用标准输入输出接入本机的只读文献索引。Windows 本机承担调研，Linux 计算步骤沿用现有按主机、目录和操作 ID 绑定的作业流程。[MCP 架构](https://modelcontextprotocol.io/docs/2026-07-28/learn/architecture) · [桌面 Agent 服务入口](../../../apps/desktop/src/agent/service.rs)

1. **发现。** 首版协议目标为 `2026-07-28`。客户端主动调用 `server/discover`，从服务声明中选择支持的版本和能力，每次请求携带协议规定的元数据。服务仅支持其他版本时，在对话里标出该索引不兼容。客户端按声明分页读取 `tools/list` 或 `resources/list`，按服务标识区分同名条目。[版本兼容](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning) · [服务发现](https://modelcontextprotocol.io/specification/2026-07-28/server/discover)
2. **检索。** 用户选用某个索引后，宿主将当前调研步骤绑定到服务和工具。Rust 检查工具是否属于该步骤允许的只读操作，并依照 `inputSchema` 校验查询参数，再调用 `tools/call`。如果服务支持资源读取，用户选择该服务列出的资料时，客户端向同一来源发送 `resources/read` 并传入条目 URI。工具目录和资料内容都带来源标记。[工具协议](https://modelcontextprotocol.io/specification/2026-07-28/server/tools) · [资源协议](https://modelcontextprotocol.io/specification/2026-07-28/server/resources)
3. **返回证据。** 对话显示服务名、题名、标识符（有 DOI 时显示 DOI）和读取时间。任务记录关联服务标识、工具名或资源 URI、任务步骤及调用结果。交给模型的是当前步骤需要的引文或摘要。后续查询“任务结果”读取已保存的来源记录。[上下文设计](../context/) · [记忆设计](../memory/)
4. **中断与恢复。** 只读检索可在限定次数内重试，重新连接后刷新能力目录。服务返回工具执行错误时，保存错误类别和所属步骤。将来接入有副作用的操作时，发送后失去响应会使该步骤进入待核对状态，由操作编号或外部回执确认执行结果。[现有操作引用与回执](../../../crates/kagent-core/src/agent/execution.rs)

## 首个增量的验收

用本机模拟服务提供一个书目检索工具和一条可读资源。输入示例关键词，核对工具的业务参数只有检索词、对话引用能定位到同一条记录、远端作业数为零。再让服务仅声明资源能力，验证工具调用次数为零。断开只读请求后恢复连接，确认重试有界且只产生一份最终书目。最后重开桌面，在模拟服务离线时调出已保存的结果。

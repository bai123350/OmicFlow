# 科研 Agent 与工具选型

调研以 OmicFlow `dev` 上的桌面 Agent 为基线。WispStudy 提供本地文献库与页级证据，wisp-science 提供通用科研工作台的工具发现、会话和运行记录。OmicFlow 已经用 Rust 校验研究动作、书目引用和远端作业回执，可在这些入口接入新的文献工具和科研 Skill。[现有科研循环](loop/README.md) · [书目决策和引用校验](../../crates/kagent-core/src/agent/research_loop.rs) · [桌面动作路由](../../apps/desktop/src/agent/service.rs)

## Agent 设计

[完整 Agent loop](loop/design-reference.md)沿源码比较提案、执行、上下文、干预、恢复与完成条件，并提供真实入口的整轮回归。

| 项目 | 源码中可核对的设计 | OmicFlow 采用方式 |
|---|---|---|
| WispStudy | 桌面助手、CLI 和 MCP 共享工具目录与调用入口。问答先从已选文献取上下文，需要时再搜全文并按页核对。筛选建议包含理由和逐字引文，读者确认收录。 | 已把筛选建议接入内置「论文筛选」。下一次接入本地全文时，文献 ID、附件 ID、页码和短引组成可回查的证据。桌面入口与未来 CLI 可共用同一工具合同。[工具目录](https://github.com/xuzhougeng/WispStudy/blob/9c53597e8541bb7628104900aa37f331732205d0/crates/core/src/tools.rs#L1-L7) · [文献证据和筛选](https://github.com/xuzhougeng/WispStudy/blob/9c53597e8541bb7628104900aa37f331732205d0/crates/core/src/mcp.rs#L9-L19) |
| wisp-science | MCP 连接由宿主维护，停止对话与外部操作状态各自有记录。出版物的结论、图表和产物版本或 Run 建立显式关系。 | 延续 OmicFlow 的原操作 ID 与待核对回执。接入新证据类型时，引用保存当时的产物版本和取证位置，回放直接读取当时的记录。[MCP 生命周期](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/docs/mcp-connection-lifecycle.md#L13-L47) · [出版证据](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/docs/publication-evidence.md#L27-L65) |
| GPT Researcher | 模型按简短工具摘要选有限数量的 MCP 工具。工具选择有去重和确定性回退。 | 当已启用的 MCP 服务增加时，先由宿主按项目与任务权限筛选，再按名称和用途排序并按需加载少量 schema。首个服务用固定工具列表即可。[选择器](https://github.com/assafelovic/gpt-researcher/blob/38bfe6814ef48dd9b8787b5f851a3c18236848ef/gpt_researcher/mcp/tool_selector.py#L37-L135) |

## MCP 选型

**已接入 WispStudy 的只读 stdio 服务。** 宿主复用本机安装的 `wisp mcp --read-only`，核对项目绑定的文献库，再调用 `search_fulltext` 或回退到 `list_papers`。模型只看到一个项目文献检索能力。全文读取可能生成本机索引缓存。[OmicFlow 挂载设计](mcp/README.md) · [WispStudy CLI 与 MCP](https://github.com/xuzhougeng/WispStudy/blob/9c53597e8541bb7628104900aa37f331732205d0/docs/CLI.md#L79-L119)

**通用 Rust 客户端候选为官方 `rmcp`。** Context7 核对的 SDK 同时提供 `initialize` 与 `server/discover`。当前 WispStudy 适配器使用固定的 `2025-06-18` 握手，并用 stdin/stdout 夹具验证限定的工具请求和结构化结果。接入更多协议版本或资源能力时，可以复用 SDK 的生命周期和传输。[WispStudy 握手](https://github.com/xuzhougeng/WispStudy/blob/9c53597e8541bb7628104900aa37f331732205d0/crates/core/src/mcp.rs#L9-L54) · [Rust SDK 生命周期](https://github.com/modelcontextprotocol/rust-sdk#client-lifecycle-modes)

PubMed 查公开题录和摘要，Crossref 查通用 DOI 书目，本地文献库查已收存的原文。用统一回执保存服务、工具、文献标识、读取时间和证据层级，原文证据补充附件 ID、页码与短引。一个试点应能从原文搜索命中打开同一页，工具失败可在回执中辨认，工作台重开后仍可查看已保存证据。可采用 Paper2Agent 的独立验证器结构，检查工具目录、schema 和真实工具调用。[PubMed 适配器](../../apps/desktop/src/research/pubmed.rs) · [Crossref 适配器](../../apps/desktop/src/research/crossref.rs) · [Paper2Agent 验证器](https://github.com/jmiao24/Paper2Agent/blob/8c2d059165ef8cdcb70dbea76655b9c2b55b38e6/skills/paper2agent/paper2mcp/scripts/verify_mcp_server.py#L102-L156)

## Skills 选型与复用

- **包格式采用 Agent Skills 规范。** OmicFlow 的项目清单已读取 `name` 和 `description`。下一步按已选技能加载正文，引用材料放 `references/` 并按需读取。工具的权限仍由 Rust 核对。wisp-science 的目录检索和 `use_skill` 是可核对的同类实现。[规范](https://agentskills.io/specification) · [项目元数据读取](../../apps/desktop/src/projects/extensions/skill_metadata.rs) · [wisp-science Skill 工具](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/crates/wisp-skills/src/tool.rs#L1-L30)
- **文献检索和引文核验优先复用现有工具。** K-Dense 的 `paper-lookup` 可借鉴查询范围、来源和返回值检查。`citation-management` 的 BibTeX 格式化脚本适合在有书目导出需求时按需引入。wisp-science 的 `literature-review` 技能给出了检索、引文核验、证据综合的顺序，接入 OmicFlow 时需重新绑定现有检索工具与证据合同。[paper-lookup](https://github.com/K-Dense-AI/scientific-agent-skills/blob/4c84072e38c381581b8217a314211d24cc20a4d3/skills/paper-lookup/SKILL.md#L23-L37) · [BibTeX 脚本](https://github.com/K-Dense-AI/scientific-agent-skills/blob/4c84072e38c381581b8217a314211d24cc20a4d3/skills/citation-management/scripts/format_bibtex.py) · [wisp-science 文献综述](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/skills/literature-review/SKILL.md)

WispStudy、Paper2Agent、K-Dense 的仓库许可证为 MIT，GPT Researcher 为 Apache-2.0。wisp-science 工作区为 AGPL-3.0-only，`literature-review/SKILL.md` 单独标注 Apache-2.0。本次实现借鉴交互和验证方法，筛选提示和 Rust 接入在本仓库编写。将来复制具体文件时按该文件许可保留版权及归属信息。[WispStudy](https://github.com/xuzhougeng/WispStudy/blob/9c53597e8541bb7628104900aa37f331732205d0/LICENSE) · [Paper2Agent](https://github.com/jmiao24/Paper2Agent/blob/8c2d059165ef8cdcb70dbea76655b9c2b55b38e6/LICENSE) · [K-Dense](https://github.com/K-Dense-AI/scientific-agent-skills/blob/4c84072e38c381581b8217a314211d24cc20a4d3/LICENSE.md) · [GPT Researcher](https://github.com/assafelovic/gpt-researcher/blob/38bfe6814ef48dd9b8787b5f851a3c18236848ef/LICENSE) · [wisp-science](https://github.com/xuzhougeng/wisp-science/blob/69c4b006f010d856cab021dbd9dee2a739267c3c/Cargo.toml#L35-L40)

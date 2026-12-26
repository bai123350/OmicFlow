# OmicFlow 科研工作台与开源社区对照

本次以 `82d4354` 为基线，采集日期为 2026 年 12 月 26 日。重点查看已有开源社区持续参与、能找到实际采用信号、可以对照到 OmicFlow 具体代码的项目。排除了上一轮已详细比较的项目。

**最值得先看的是 AIPOCH Open-Science、EvoScientist 和 ASReview。** 第一个展示研究材料交给同事后如何检查，第二个把工作经验整理成待审技能，第三个让研究者优先阅读更可能相关的论文。它们分别对应 OmicFlow 的项目移交、技能管理和批量筛选。

## 筛选依据

Star 严格大于 1,000。为了把“社区活跃、使用广泛、Issue 和 PR 多”变成可复核的条件，本轮另取以下门槛。

- 公开仓库仍在维护，至少 200 个 Fork，GitHub Discussions 中有实际讨论。表内项目名链接到仓库，社区链接可查看具体话题。
- 累计 Issue 和 PR 各至少 200 条，自 2026 年 9 月 27 日至采集时至少合并 10 个 PR。按 [GitHub 搜索条件](https://docs.github.com/en/search-github/searching-on-github/searching-issues-and-pull-requests)分别查询 `is:issue` 与 `is:pr`，包含打开和关闭的条目。近期合并另加 `is:merged merged:>=2026-09-27`，未排除自动化提交。
- 至少有一项可核对的下载指标达到 1,000 次。下载会包含升级、重复安装和自动化构建，不能推算独立用户数。发布物和统计时段各异，不能按下载次数跨项目排名。

## 社区与采用情况

| 项目 | Star | Fork | 累计 Issue | 累计 PR | 近期合并 | 下载信号 | 社区 |
| --- | ---: | ---: | ---: | ---: | ---: | --- | --- |
| [AIPOCH Open-Science](https://github.com/aipoch/open-science) | 4,004 | 511 | [667](https://github.com/aipoch/open-science/issues?q=is%3Aissue) | [4,567](https://github.com/aipoch/open-science/pulls?q=is%3Apr) | [1,609](https://github.com/aipoch/open-science/pulls?q=is%3Apr+is%3Amerged+merged%3A%3E%3D2026-09-27) | [桌面安装包 2,618](https://github.com/aipoch/open-science/releases) | [讨论区](https://github.com/aipoch/open-science/discussions) |
| [EvoScientist](https://github.com/EvoScientist/EvoScientist) | 5,077 | 401 | [368](https://github.com/EvoScientist/EvoScientist/issues?q=is%3Aissue) | [706](https://github.com/EvoScientist/EvoScientist/pulls?q=is%3Apr) | [269](https://github.com/EvoScientist/EvoScientist/pulls?q=is%3Apr+is%3Amerged+merged%3A%3E%3D2026-09-27) | [PyPI 2,823](https://pypistats.org/api/packages/evoscientist/recent) | [讨论区](https://github.com/EvoScientist/EvoScientist/discussions) |
| [Jupyter AI](https://github.com/jupyterlab/jupyter-ai) | 4,469 | 543 | [840](https://github.com/jupyterlab/jupyter-ai/issues?q=is%3Aissue) | [847](https://github.com/jupyterlab/jupyter-ai/pulls?q=is%3Apr) | [16](https://github.com/jupyterlab/jupyter-ai/pulls?q=is%3Apr+is%3Amerged+merged%3A%3E%3D2026-09-27) | [PyPI 56,707](https://pypistats.org/api/packages/jupyter-ai/recent) | [讨论区](https://github.com/jupyterlab/jupyter-ai/discussions) |
| [DeepTutor](https://github.com/HKUDS/DeepTutor) | 69,285 | 8,401 | [1,192](https://github.com/HKUDS/DeepTutor/issues?q=is%3Aissue) | [2,547](https://github.com/HKUDS/DeepTutor/pulls?q=is%3Apr) | [1,101](https://github.com/HKUDS/DeepTutor/pulls?q=is%3Apr+is%3Amerged+merged%3A%3E%3D2026-09-27) | [Windows 12,183](https://github.com/HKUDS/DeepTutor/releases/tag/v1.7.7) | [讨论区](https://github.com/HKUDS/DeepTutor/discussions) |
| [ASReview](https://github.com/asreview/asreview) | 1,110 | 207 | [530](https://github.com/asreview/asreview/issues?q=is%3Aissue) | [1,614](https://github.com/asreview/asreview/pulls?q=is%3Apr) | [25](https://github.com/asreview/asreview/pulls?q=is%3Apr+is%3Amerged+merged%3A%3E%3D2026-09-27) | [PyPI 10,397](https://pypistats.org/api/packages/asreview/recent) | [讨论区](https://github.com/asreview/asreview/discussions) |
| [MinerU](https://github.com/opendatalab/MinerU) | 85,811 | 7,040 | [2,480](https://github.com/opendatalab/MinerU/issues?q=is%3Aissue) | [2,088](https://github.com/opendatalab/MinerU/pulls?q=is%3Apr) | [156](https://github.com/opendatalab/MinerU/pulls?q=is%3Apr+is%3Amerged+merged%3A%3E%3D2026-09-27) | [PyPI 125,287](https://pypistats.org/api/packages/mineru/recent) | [讨论区](https://github.com/opendatalab/MinerU/discussions) |
| [Docling](https://github.com/docling-project/docling) | 72,455 | 5,776 | [2,713](https://github.com/docling-project/docling/issues?q=is%3Aissue) | [2,966](https://github.com/docling-project/docling/pulls?q=is%3Apr) | [601](https://github.com/docling-project/docling/pulls?q=is%3Apr+is%3Amerged+merged%3A%3E%3D2026-09-27) | [PyPI 4,678,546](https://pypistats.org/api/packages/docling/recent) | [讨论区](https://github.com/docling-project/docling/discussions) |
| [LightRAG](https://github.com/HKUDS/LightRAG) | 41,332 | 5,988 | [1,927](https://github.com/HKUDS/LightRAG/issues?q=is%3Aissue) | [3,436](https://github.com/HKUDS/LightRAG/pulls?q=is%3Apr) | [914](https://github.com/HKUDS/LightRAG/pulls?q=is%3Apr+is%3Amerged+merged%3A%3E%3D2026-09-27) | [PyPI 222,165](https://pypistats.org/api/packages/lightrag-hku/recent) | [讨论区](https://github.com/HKUDS/LightRAG/discussions) |
| [marimo](https://github.com/marimo-team/marimo) | 24,060 | 1,492 | [3,348](https://github.com/marimo-team/marimo/issues?q=is%3Aissue) | [8,625](https://github.com/marimo-team/marimo/pulls?q=is%3Apr) | [981](https://github.com/marimo-team/marimo/pulls?q=is%3Apr+is%3Amerged+merged%3A%3E%3D2026-09-27) | [PyPI 2,797,061](https://pypistats.org/api/packages/marimo/recent) | [讨论区](https://github.com/marimo-team/marimo/discussions) |
| [Better BibTeX for Zotero](https://github.com/retorquere/zotero-better-bibtex) | 7,390 | 404 | [2,610](https://github.com/retorquere/zotero-better-bibtex/issues?q=is%3Aissue) | [680](https://github.com/retorquere/zotero-better-bibtex/pulls?q=is%3Apr) | [21](https://github.com/retorquere/zotero-better-bibtex/pulls?q=is%3Apr+is%3Amerged+merged%3A%3E%3D2026-09-27) | [扩展包 210,904](https://github.com/retorquere/zotero-better-bibtex/releases/tag/v9.0.81) | [讨论区](https://github.com/retorquere/zotero-better-bibtex/discussions) |

Star 和 Fork 取自 GitHub 仓库统计。Issue 与 PR 的数字取自 GitHub Search API 的 `total_count`，链接为对应的实时检索，后续可能增长。Python 软件包使用 [PyPI Stats](https://pypistats.org/api/) 的 `last_month` 字段。另三项取自 GitHub Release 附件的 `download_count`。

- AIPOCH 使用 v1.4.0 至 v1.4.7 的 EXE、DMG、AppImage 下载量，依版本分别为 314、240、444、466、384、293、198、279。未计入增量补丁和命令行工具。
- DeepTutor 仅统计 v1.7.7 的 `Open-DeepTutor-Windows-Setup.exe`，没有叠加同版带版本号的安装程序。
- Better BibTeX 仅统计 v9.0.81 的 `zotero-better-bibtex-9.0.81.xpi`。

## 对照源码和产品设计

下列外部链接固定到核对时的提交。前四项是科研工作台、研究智能体或与智能体协作的界面，后六项覆盖专业科研流程和基础工具。右栏是给 OmicFlow 的设计建议与验收场景。

### 科研工作台和智能体

| 项目与依据 | 对方设计 | OmicFlow 接入点与验收 |
| --- | --- | --- |
| [AIPOCH Open-Science](https://github.com/aipoch/open-science/blob/8498a0b2dcfb61e82138cc2eece51e51d3d8744b/src/main/session-package/content-verification.test.ts#L72-L109) | 研究包核验覆盖同大小文件替换和读取期间的变化。 | [项目移交](../../../apps/desktop/src/storage/studies/transfer.rs#L41)已有整体摘要和只读导入。建议增加按产物列出的原始路径标识、版本、指纹和可用状态。移交后只替换一张等长图片，应能定位到这张图及受影响的章节，未附带的原文件显示“无法复核”。 |
| [EvoScientist](https://github.com/EvoScientist/EvoScientist/blob/44229a91b1ee090cca0921491b074620050f9607/EvoScientist/memory/autoskills/proposals.py#L1833-L1878) | 经验先形成技能草稿，审批流程核对所审版本。 | [技能管理](../../../apps/desktop/WINDOWS.md#L56)支持预览导入。可从用户选中的成功工作流生成项目技能草稿，附输入要求和失败案例。草稿修改后原批准失效，未批准时不出现在可用技能中。 |
| [Jupyter AI](https://github.com/jupyterlab/jupyter-ai/blob/ee4888d784db0a1e154e2239710b91532086c4e1/README.md#L7-L15) | 将笔记单元或文件拖入对话，结合 ACP 和工具调用授权。 | [外部智能体适配器](../../../apps/desktop/src/agent/acp/protocol.rs#L198)已有会话和消息入口。允许把指定单元的代码与输出分别勾选为上下文，发送前预览和固定版本，只选代码时不发送运行输出。 |
| [DeepTutor](https://github.com/HKUDS/DeepTutor/blob/37d9d984683e014a17c01751baf391dbe2933eec/deeptutor/agents/research/pipeline.py#L665-L695) | Deep Research 将未完成的分题传递给调用方，保留其余分题的成果。 | [分题检索](../../../apps/desktop/src/agent/service/automatic/subquestions.rs#L448)已区分未检出和未完成。可在稿件和移交包保留同一份分题完成清单。模拟三题中一题超时，导出时仍标注缺项，补检只处理失败项。 |

### 综述、证据与计算工具

| 项目与依据 | 对方设计 | OmicFlow 接入点与验收 |
| --- | --- | --- |
| [ASReview](https://github.com/asreview/asreview/blob/18ccb07f8e4e437345d5837eba80cefe21d7fed0/asreview/learner.py#L149-L199) | 根据已审标签训练和排序，另有[离线模拟](https://github.com/asreview/asreview/blob/18ccb07f8e4e437345d5837eba80cefe21d7fed0/asreview/simulation/simulate.py)。 | [批筛](../../../apps/desktop/src/storage/studies/screening/candidates.rs#L284)已有关键词建议、人工决定和变更历史。新增“优先看哪些”排序，只重排未审论文。以历史结果回放，逐步揭示已审标签，比较两种顺序读完前 50 篇时各找到多少最终纳入的论文。低分不能自动排除。 |
| [MinerU](https://github.com/opendatalab/MinerU/blob/fbf5f21a14ecf328239016a24c4d764c626b4967/mineru/render/_internal/content_list/v2.py#L49-L97) | 逐页输出内容块，区分表题和脚注。 | [本地文献盘点](../../../apps/desktop/src/research/local.rs#L76)可接入离线解析预览。测试跨页表格时保留两页页码、列单位和脚注，遇到重复表头不新增观测行。 |
| [Docling](https://github.com/docling-project/docling/blob/97a0c7a8d44d70c7a57103433ed3e74f0e2aa81a/docling/backend/pdf_backend.py#L21-L57) | 以页码和矩形范围取文字，访问文字单元。 | [证据表导出](../../../apps/desktop/src/storage/studies/matrix/export.rs#L55)可补充文件指纹、页码与区域坐标。点击数据单元格定位原始表格，文件变更后提示重核。可与 MinerU 在相同样本上对测，再选一个解析器。 |
| [LightRAG](https://github.com/HKUDS/LightRAG/blob/df498b73c5f8717f5ec8dcc4adbc1c680a918d17/lightrag/query_doc_scope.py#L1-L33) | 依据指定文档集合限定检索范围，再构造相关子图。 | [课题图谱](../../../apps/desktop/src/storage/studies/graph.rs#L79)已按课题核对归档版本。建议允许选择某轮纳入的论文作为检索范围。两组论文有同名实体时，未选论文不得经共用实体进入证据列表。 |
| [marimo](https://github.com/marimo-team/marimo/blob/ac497c139e89cf8eb579cba346959c21897da8f4/marimo/_runtime/dataflow/graph.py#L300-L316) | 沿依赖关系传播单元过期状态。 | [科研笔记](../../../apps/desktop/NOTEBOOK.md#L14)目前修改早期单元会清除后续输出。若 A 只影响 C，修改 A 时仅将 C 标为待重算，保留独立的 B。动态依赖无法确认时保留保守行为，不自动远程执行。 |
| [Better BibTeX for Zotero](https://github.com/retorquere/zotero-better-bibtex/blob/524bc9effb2c3df65843d432adfd02e5ec0f3742/content/key-manager.ts#L513-L552) | 检查引文键冲突，可标记重复键。 | [BibTeX 导出](../../../apps/desktop/src/storage/studies/screening/export.rs#L35)已有稳定内部键。增加可选的 Zotero 引文键映射，同键异文先提示冲突，用户确认后另存映射，不改变已有稿件编号。 |

## 社区反馈怎样影响设计

- [Docling 合并的 PR #6187](https://github.com/docling-project/docling/pull/6187)处理了 LaTeX 中的计量单位保留问题。解析器验收样例应同时对照数值、正负号和单位。
- [LightRAG 合并的 PR #5482](https://github.com/HKUDS/LightRAG/pull/5482)调整了默认关系导出中的向量数据。图谱导出可采用字段白名单，默认只共享已选关系和可核查的出处。
- [DeepTutor 合并的 PR #3479](https://github.com/HKUDS/DeepTutor/pull/3479)处理了 Windows Python 兼容性和便携版知识库发现。OmicFlow 的桌面验收可覆盖移动解压目录后重新发现资源的情形。

## 建议的第一批验证

1. **明确区分全文摘录和整篇审阅。** [WispStudy 适配器](../../../apps/desktop/src/research/wisp_study.rs#L183)取最多 700 字的片段，[筛选材料](../../../apps/desktop/src/storage/studies/screening/candidates.rs#L164)将其映射成 `full_text`，[批筛](../../../apps/desktop/ui/features/professional/screening.js#L10)和[证据表](../../../apps/desktop/ui/features/professional/matrix.js#L10)英文均显示 “Full text”。先统一为“全文摘录”，另记整篇审阅状态，再评估 PDF 区域定位。
2. **在历史批次上评估优先排序。** 先用 ASReview 的思路比较固定工作量下的纳入文献发现数，保留原顺序作为基线。若没有收益，可以继续使用现有关键词方案。
3. **把反复使用的分析流程做成待审技能。** 在同一项目中复用成功流程时，同时带上数据要求、例外条件和原回执。首次使用新草稿时必须重新确认授权范围。

另有一项值得在接入新版解析器前复测。自动综述已[检查数字边界](../../../apps/desktop/src/models/mod.rs#L816)，但[假设引文核对](../../../apps/desktop/src/agent/experiments/hypotheses/validate.rs#L68)和[计划关联原文](../../../apps/desktop/src/storage/studies/validation/plans.rs#L285)仍按子串查找。原文为“12 °C”时，“2 °C”也能命中子串。建议对这两个入口分别加入截短数值、漏掉负号、完整原句三组对照。这是静态检查发现的风险，尚未在完整流程复现。

以上为源码与公开社区资料的静态对照。本次未安装或运行上游项目，未验证它们与 OmicFlow 的互操作性，也未改动应用逻辑。

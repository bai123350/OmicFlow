# 九项科研功能的实现与验收

基线为 `c8eabe0`。选项来自[十个社区项目的源码对照与验收场景](../82d4354/README.md)。本轮在 OmicFlow 内复用课题档案、人工决定、项目技能和研究回执。PDF 解析引入随应用分发的 [PDF.js 6.5.438](../../../apps/desktop/ui/vendor/pdfjs/README.md)。其余功能由本项目实现，无需安装对照项目。

## P0

| 参考设计 | 原有能力 | 新入口与可核对的行为 |
| --- | --- | --- |
| MinerU、Docling | 本地盘点、论文摘录与页码 | [PDF 精读与证据表](../../../apps/desktop/PDF.md)按文字位置提取候选表格。跨页保留单位、表题、脚注和每个单元格的位置。重复表头单列。重新选择文件时核对指纹和区域，变更后停止使用旧定位。 |
| EvoScientist | 已有工作流执行和技能包导入 | [设置 → 工作流](../../agent/workflow-skill.md)从成功回执生成草稿。预览后修改草稿需重新确认，审批只对当前项目和版本生效。 |
| AIPOCH Open-Science | 稿件历史、资料摘要与整包校验 | [项目移交](../../../apps/desktop/HANDOFF.md)可附带清单匹配的分析原件。替换等长图像能指出文件和引用章节。未附文件显示无法复核，再导出时需要重新选择原件。 |

## P1

| 参考设计 | 原有能力 | 新入口与可核对的行为 |
| --- | --- | --- |
| ASReview | 纳排标准和人工决定 | [文献批筛](../../agent/screening-priority.md)可按主动学习优先查看未审论文。历史回放逐篇揭示标签，对照原顺序前 50 篇的纳入数。排序不会代替人工排除。 |
| marimo | 修改早期代码后清除后续输出 | [交互分析](../../../apps/desktop/NOTEBOOK.md)追踪简单 Python 和 R 表达式。修改 A 时，仅依赖 A 的 C 需要重算，独立 B 保留。动态调用回退为保守失效，用户决定何时执行。 |
| LightRAG | 按课题浏览归档节点 | [知识图谱 → 图谱问答](../../agent/graph-questions.md)仅查指定轮次已纳入且可引用的来源。共用实体不能引入其他论文。答案取自本机归档原文，支持回查。 |
| Better BibTeX | 固定内部引文键 | [文献批筛 → Zotero 引文键](../../agent/zotero.md)按 DOI 或 PMID 对齐，冲突时终止写入。显式确认后保存本轮映射，支持离线 JSON 往返，保留原稿编号。 |

## P2

| 参考设计 | 原有能力 | 新入口与可核对的行为 |
| --- | --- | --- |
| Jupyter AI | 会话和助手适配器 | [笔记助手](../../../apps/desktop/NOTEBOOK.md)按单元独立勾选代码或文本输出。发送前预览保存版本，确认后可将助手建议作为草稿。运行仍需用户操作。 |
| DeepTutor | 分题检索、已命中来源和续查游标 | [论文写作与项目移交](../../agent/search-checklist.md)保留引用档案的分题清单。命中与部分库失败可以同时出现。三题两库用例中，补查请求由三次降为一次，之后仍可继续翻页。 |

## 复验方法

在仓库根目录执行以下回归。WebView2 用例使用单独的项目、临时数据目录和合成 PDF，无需模型或外部检索服务。

```powershell
cargo fmt --all -- --check
cargo test --locked -p kagent-desktop
node --test apps/desktop/tests/*.test.cjs
node apps/desktop/tests/intervention-smoke/desktop.mjs ./target/OmicFlow-0.11.1-windows-x64-c87df20/OmicFlow.exe --pdf
```

测试覆盖跨页表格、截断数字、独立单元保留、审批版本冲突、同名实体隔离、等长文件篡改和缺项补查。主动学习的收益应在真实课题上通过回放评估。PDF 仅处理文字层，表格候选仍需对照原件。导入的原件和清单只作复核，不授权执行。

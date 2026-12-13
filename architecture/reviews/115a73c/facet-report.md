# 分题检索的命中编号会让归档丢失有效综述

**P2 · `115a73c` · 在临时 SQLite 库中复现。** 当检索命中的文献多于模型可见的来源时，聊天里通过引用核验的回答可能在保存后只剩书目。用户重开总结时无法看到原结论。

## 复现与结果

沿用[分题检索测试](../../../apps/desktop/src/models/tests/automatic_pagination/continuation/index_comparison/subquestions.rs#L338)，设置 `max_context_sources=1`、`max_search_pages=2`。检索三个子问题后继续检索，得到两条来源，只有编号 1 进入模型上下文。将最终回执交给 [`capture`](../../../apps/desktop/src/projects/literature_summary.rs#L317) 并读取 `literature_summaries.markdown`。

- 聊天正文包含“本次对照取得的书目见 [1]。”，自动附注包含“external validation · [1] [2]”。
- 保存的“调研总结”改为“本次检索收录 2 条可追溯记录”，只列出了两个标题，正文消失。

## 原因与修复验收

[分题汇总](../../../apps/desktop/src/agent/service/automatic/subquestions.rs#L447)列出各子问题全部命中编号。[回答生成](../../../apps/desktop/src/agent/service/automatic.rs#L847)先校验模型正文，[随后追加附注](../../../apps/desktop/src/agent/service/automatic.rs#L876)。[归档渲染](../../../apps/desktop/src/projects/literature_summary/render.rs#L89)将两段一起对照模型可见集，导致编号 2 被当作越界引用。

建议分别保存模型正文和系统附注。正文只允许引用模型可见来源，命中列表按完整书目核验。回归应检查 Markdown 和离线证据页的正文与聊天一致，并另测模型自己引用不可见的 [2] 时仍被拒绝。

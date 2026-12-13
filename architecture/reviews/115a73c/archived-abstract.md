# 归档书目上的“读摘要”仍可点击，但找不到原文献

**P2 · `115a73c` · 本地回环 PubMed 用例复现。** 书目离开最近 16 轮后，历史界面能展示旧文献，显式按原回执读摘要却提示切换项目或重新检索。

## 复现与结果

在[旧书目测试](../../../apps/desktop/src/models/tests/automatic_pagination/continuation/numbered_abstracts.rs#L279)中，用 `review.page(0, 5, 10)` 和请求编号 `FIRST` 保存一页 PubMed 结果。保持会话和项目不变，再用 `record_job_report` 写入 16 轮无关问答，每轮调用 `store.save`，随后重新打开记录。

- `active_transcript(None)` 中的 `pubmed_bibliography(FIRST).pmid(4)` 仍为 `104`。
- `review.read_from(FOURTH, LAST, None, FIRST)` 返回“当前项目和会话没有这项文献书目，请重新检索或切回原项目。”

## 原因与修复验收

[历史接口](../../../apps/desktop/src/main.rs#L110)读取包含归档的完整会话，[摘要按钮](../../../apps/desktop/ui/features/chat/chat.js#L585)传入原请求编号。`try_read` [只加载当前快照](../../../apps/desktop/src/agent/service/numbered.rs#L65)，[按原编号查找](../../../apps/desktop/src/agent/service/numbered.rs#L92)时只能访问[近期对话和连续阅读缓存](../../../crates/kagent-core/src/chat.rs#L403)。

建议只在显式指定 `readFrom` 且近期快照未命中时，按会话、项目和原编号从归档核对 PMID。向当前快照追加新回复，避免把归档整段写回。回归应确认重开后可读旧文献、不会串用新书目的续检位置，其他项目或会话仍不能借用该编号。

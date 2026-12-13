# 停止后继续调研，已完成的回答仍显示停止状态且无法归档

**P2 · `115a73c` · 使用本地回环服务和临时 SQLite 库复现。** 用户停止综合后选择继续，聊天可以给出完整回答，但这次回答没有对应的文献总结。

## 复现与结果

沿用[停止后重试的用例](../../../apps/desktop/src/models/tests/automatic_pagination/continuation/synthesis_transport.rs#L168)。先取得两篇题录，在模型综合第一次失败后、自动重试前停止。再用新编号发送“继续检索”，让模型基于旧证据正常返回带引用的答案。

对新回执调用 [`literature_summary::capture`](../../../apps/desktop/src/projects/literature_summary.rs#L317)。实测决策结束原因为 `Completed`，工具调用次数为 0，回答包含有效引用 `[1]`，但工具状态仍为 `Stopped`，表 `literature_summaries` 中记录数为 0。

## 原因与修复验收

[停止分支](../../../apps/desktop/src/agent/service/automatic.rs#L1534)把停止状态写入检索结果，[游标](../../../apps/desktop/src/agent/service/automatic.rs#L1597)保存了这个状态。恢复交付时[复用已有材料](../../../apps/desktop/src/agent/service/automatic.rs#L1223)，[跳过检索](../../../apps/desktop/src/agent/service/automatic.rs#L1256)，因此也跳过了[工具状态重置](../../../apps/desktop/src/agent/service/automatic/retrieval.rs#L416)。[文献解析](../../../apps/desktop/src/projects/literature_summary/sources.rs#L94)拒绝停止状态。

建议将停止标记限定在原回执，续检时从已确认的检索结果恢复状态。测试应同时断言旧回执仍为停止、新回执可归档、重开后能读到原文，且没有重复查询数据库。

# 刷新会话列表后可能清空另一个会话

**P1 · `115a73c` · 有误删风险。** 两个桌面实例共享数据目录时，一个窗口可能还显示会话 A 的正文，清空请求却已经指向 B。

## 复现与结果

在 [桌面测试的模拟传输层](../../../apps/desktop/tests/terminal-ui.test.cjs#L229) 中准备两段内容不同的会话，记录 `chat_clear` 的入参。使用独立 Chrome Headless Shell 运行以下步骤。

1. 打开会话 1，等正文显示“已保存的讨论”。
2. 模拟另一实例已切到会话 2，使下一次 `chat_sessions` 返回 2 为活动会话，`chat_history` 返回“另一个会话的记录”。
3. 打开侧栏“会话”列表，等待刷新后关闭，不选择任何条目。点击清空并确认。

浏览器仍显示 1 的内容，未显示 2 的内容，发出的 `chat_clear.sessionId` 却为 2。清空调用由模拟层接收，未操作用户数据。真实双实例行为通过代码路径核对。

## 原因与修复验收

[侧栏刷新](../../../apps/desktop/ui/features/sidebar/sidebar.js#L106) 发布活动编号后，[事件处理器](../../../apps/desktop/ui/features/chat/chat.js#L835) 直接覆盖 `activeSession`，漏掉了[显式切换](../../../apps/desktop/ui/features/chat/chat.js#L891)时的草稿隔离和正文、模型重载。[清空按钮](../../../apps/desktop/ui/features/chat/chat.js#L811) 使用这个新编号。[后端校验](../../../apps/desktop/src/main.rs#L125) 会接受确实处于活动状态的 2，随后[数据库清理](../../../apps/desktop/src/storage/chat.rs#L244)会删除其历史及关联记录。

建议把屏幕内容和会话编号一起更新。发现其他实例已切换时，撤销旧确认框，隔离旧草稿，重新载入目标会话。载入成功前禁用发送和清空。清空事务内也要核对预期编号，防止另一进程在校验与写入之间切换。回归时让 B 的历史加载延迟或失败，断言显示 A 时绝不会发出清空 B 的请求。

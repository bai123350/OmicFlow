# 发送期间插入文件路径会阻止原稿恢复

**P2 · `115a73c` · Chrome Headless Shell 复现。** 发送失败后，编辑框只剩等待期间插入的文件路径，用户无法直接重试原稿。原稿暂存在内存中，同一会话再次提交会删除这份备份。

## 复现与结果

在[草稿恢复测试](../../../apps/desktop/tests/composer-draft.cjs#L83)中，把独立文件栏插入文件的时机移到发送后、收到回复前。

1. 发送“待恢复的原文”，保持 `chat_send` 未完成，确认输入框的 `readOnly` 为真。
2. 从工作台的独立文件栏预览 `inline.md`，点“插入对话”。编辑框立即变成“文件路径（本机）”和文件绝对路径。
3. 让模拟传输返回错误，等编辑框恢复可写。实测框中仍只有文件路径，原文没有恢复。

## 原因与修复验收

[文件面板](../../../apps/desktop/ui/features/files/files.js#L402)通过 `setRangeText` 直接改写只读输入框。[失败恢复](../../../apps/desktop/ui/features/chat/chat.js#L1305)发现框内已有文本，将原稿和重试编号放入 `interruptedDrafts`。[下次提交](../../../apps/desktop/ui/features/chat/chat.js#L1298)又会删除同一会话的备份。[侧栏命令](../../../apps/desktop/ui/features/sidebar/sidebar.js#L197)也会直接写输入框，需一起检查。

建议统一判断是否允许程序修改草稿，发送期间禁用插入操作并提示用户。回归应分别模拟失败和主动停止，核对正文、选区、附件和工作流绑定完整恢复。失败后的同一请求还应沿用原编号。

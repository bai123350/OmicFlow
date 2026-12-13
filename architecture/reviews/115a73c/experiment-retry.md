# 丢失聊天回执后切换模型，重试会重复启动实验

**P1 · `115a73c` · 浏览器和 Linux 辅助程序分别复现。** 在同一项目、同一会话内，原实验已登记且聊天记录保存成功，如果界面没收到响应，用户切换模型后重发自动恢复的原稿，会获得新运行编号。即使计算参数完全相同，也可能消耗第二份计算预算。

## 复现与结果

1. 用[界面测试的回执丢失场景](../../../apps/desktop/tests/terminal-ui.test.cjs#L3061)发送一条已登记的计算指令，例如 `数据集计算：{"name":"orders","input":"daily","params":{},"timeout_seconds":60}`。使用能匹配该请求的配方。
2. 将对应的 `request_id`、`action="research"`、`mode="registered_experiment"` 写入模拟历史，再让第一次 `chat_send` 报连接中断。
3. 保持项目、会话和文本不变，从 DeepSeek 切换至 Anthropic 并重发。独立 Chrome 测得两次请求的 `requestId` 不同。此处只模拟模型选择，不需要真实密钥。
4. 在 WSL 的[临时实验用例](../../../tests/test_registered_experiment.py#L47)中用同一份输入和参数重复 `start`。沿用原编号返回同一回执，只换编号则生成第二个目录和新的 `metrics.csv`。

## 原因与修复验收

[重试分支](../../../apps/desktop/ui/features/chat/chat.js#L1328) 把所有 `research` 回执都按阅读请求处理。[已登记实验](../../../crates/kagent-core/src/chat.rs#L613)也使用[这个动作类型](../../../crates/kagent-core/src/chat.rs#L643)。[桌面端](../../../apps/desktop/src/agent/experiments/dialogue.rs#L274)与[远端](../../../remote/kagent_experiment.py#L410)都按编号识别旧运行。单纯 SSH 超时且尚无聊天回执时，不会命中上述历史判断。

建议依据已保存的运行类型和原绑定处理重试。同一项目和会话中的原实验应优先按原编号查询，只有明确发起新计算才分配新编号。覆盖单次运行与[整组种子](../../../apps/desktop/src/agent/experiments/dialogue.rs#L245)，断言每个运行只执行一次，同时保留阅读请求换模型后的新编号行为。

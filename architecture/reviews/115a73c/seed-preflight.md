# 大输入的种子复核可能在登记前反复超时

**P2 · `115a73c` · 静态调用链确认，未实测慢盘。** 首次启动一组种子复核时，桌面要等服务器算完整个输入文件的 SHA-256。只要这次调用超过 12 秒，整组就无法登记。增加脚本的运行时限也无法延长这次等待。

## 触发条件

[首次启动](../../../apps/desktop/src/agent/experiments/replication.rs#L233)在 `reserve` 之前执行 `inspect`。[远端检查](../../../remote/kagent_experiment.py#L487)调用 [`snapshot`](../../../remote/kagent_experiment.py#L140) 分块读取全部字节。[生产传输](../../../apps/desktop/src/agent/experiments/transport.rs#L66)使用[固定 12 秒超时](../../../apps/desktop/src/servers/ssh.rs#L112)，同时等待 SSH 进程退出和输出流结束。

若输入为 2 GiB、实际读取吞吐为 100 MiB/s，仅顺序读取就需要 20.48 秒。这是估算。此时桌面会返回“SSH 读取超时”，组记录尚未创建，同一编号再次尝试仍需从头计算摘要。

## 修复验收

建议将耗时的输入核验作为可按编号查询进度的准备步骤，或单独为检查请求配置合理时限。保留每个种子运行时的输入摘要核验，避免放宽其他 SSH 操作的超时。

现有 [WSL 测试分支](../../../apps/desktop/src/agent/experiments/transport.rs#L52)绕过了生产 SSH 超时。建议让本地测试替身在 `inspect` 时延迟 13 秒，并经实际传输等待逻辑调用。应能完成登记或恢复进度，重试后每个种子只运行一次，所有运行仍绑定同一摘要。

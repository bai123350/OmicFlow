# Linux 接受的附属文件名会让桌面端拒收整份成功回执

**P2 · `115a73c` · WSL 实验和 Rust 校验分段复现。** 在 Linux 上，文件名可以包含字面反斜杠。跨平台脚本如果把 Windows 路径当作相对文件名使用，主结果已计算成功，桌面端却无法保存终态。

## 复现与结果

1. 使用[实验测试装置](../../../tests/test_registered_experiment.py#L47)，在原 `PROGRAM` 末尾加入 `Path(r'plots\curve.csv').write_text('a,b')`。保留正常的 `metrics.csv`。
2. 在 WSL 执行 `start` 并轮询。实际状态为 `succeeded`，清单含 `metrics.csv`、`plots\curve.csv`、`plots/chart.svg`。原编号再次调用 `start` 和 `status` 返回相同回执。
3. 在 [Rust 成功回执用例](../../../apps/desktop/src/agent/experiments/tests.rs#L20)中只将第二项产物名改为相同字面文件名。`validated_receipt` 返回“实验产物清单或数值指标无效。”

## 原因与修复验收

[远端枚举文件](../../../remote/kagent_experiment.py#L261)只检查扩展名、长度和控制字符等条件。[桌面端](../../../apps/desktop/src/agent/experiments/transport.rs#L108)遇到反斜杠就拒绝整份回执，[终态写入](../../../apps/desktop/src/agent/experiments.rs#L156)因此无法执行。按原编号刷新仍会遇到同一份无效数据。

建议两端统一产物路径约束，远端在固化回执前校验清单，异常时给出桌面可解析的明确失败原因。不能直接把反斜杠替换为斜杠，这会指向另一个文件。回归需覆盖合法子目录、含反斜杠的附属产物、刷新和重启后回放，确保状态可收敛且脚本只运行一次。

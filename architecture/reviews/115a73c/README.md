# Kagent 代码审查 · 2026-12-13

审查版本为本地 `dev` 的 `115a73c`。本次按用户操作路径检查桌面会话、文献检索与证据归档、远程实验和任务恢复，结合代码跟踪、回归测试与临时复现。分支只提交审查记录，未修改业务逻辑。

**建议优先修复 3 项 P1。** 它们分别影响用户数据、计算成本和科研证据的可信度。另有 6 项 P2 和 1 项文档偏差。每份记录包含触发条件、相关源码及回归验收建议。

| 优先级 | 影响 | 核验方式 |
| --- | --- | --- |
| P1 | [刷新会话列表后可能清空另一会话](session-clear.md) | 浏览器模拟切换，截获清空参数 |
| P1 | [切换模型后重发原稿可能重复执行实验](experiment-retry.md) | 浏览器重试与 WSL 执行分段验证 |
| P1 | [标识冲突会把别篇摘要当作反证](claim-check.md) | 合成题录经 Rust 合并、引文核验和判定 |
| P2 | [发送期间插入文件导致原稿无法直接恢复](draft-recovery.md) | 浏览器模拟发送失败 |
| P2 | [超过 16 轮后无法从旧书目读取摘要](archived-abstract.md) | 本地回环和会话归档 |
| P2 | [停止后续检成功却没有生成总结](resume-synthesis.md) | 本地回环和 SQLite 归档 |
| P2 | [系统附注令分题综述归档丢失正文](facet-report.md) | 对照聊天与已保存的 Markdown |
| P2 | [附属文件名令整份成功回执无法入库](experiment-receipts.md) | WSL 产物清单和 Rust 校验分段验证 |
| P2 | [大输入的种子复核可能在登记前超时](seed-preflight.md) | 静态核对调用链和超时，未实测慢盘 |
| P3 | 会话导出的实际范围大于文档声明 | 下文列出测试与实现 |

## P3 · 导出包含完整会话

[项目首页](../../../README.md#L41)称导出最多 16 轮，[项目指南](../../../agent.md#L120)也将 16 轮描述为会话保留上限。实际上，[桌面导出](../../../apps/desktop/src/projects/report.rs#L289)会写入[完整归档与当前快照](../../../apps/desktop/src/storage/sessions.rs#L121)。只查看文档的用户可能低估文件包含的历史内容。

[现有长会话测试](../../../apps/desktop/src/storage/sessions.rs#L329)用 20 轮记录验证了共享视图为 16 轮，重开后的导出数据仍是 20 轮。建议将两份文档中的模型上下文、共享视图和完整历史分别说明，和[导出界面的提示](../../../apps/desktop/ui/index.html#L683)保持一致。

## 验证结果

Windows 和本机 WSL Ubuntu 22.04 共通过 **825 项**仓库测试。上表的临时复现单独执行，未计入通过数，临时测试代码已移除。

| 入口 | 通过数 |
| --- | ---: |
| `cargo test --workspace --locked --quiet` | 707 |
| Rust 默认跳过的 tmux、procfs、登记实验回放和种子组恢复联调 | 4 |
| `node --test --test-reporter=spec apps/desktop/tests/terminal-ui.test.cjs` | 69 |
| WSL 中的 `python3 -B -m unittest discover -s tests -v` | 42 |
| WSL 中的 `python3 -B tests/loopback_dataset_ssh.py -v` | 3 |

Rust 默认跳过 16 项，另跑上述 4 项后仍有 12 项未运行。目录联接和独立浏览器在沙箱内启动受限，改在本机正常权限下复跑通过。未使用真实模型账户、在线文献服务或生产 SSH 节点，未做打包桌面应用的双实例联调。

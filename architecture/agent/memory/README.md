# 项目记忆

科研对话中，用户可以为某台主机的一个工作目录保存偏好。例如，同样是 `/srv/project`，文献项目可能要求保留 DOI，另一台主机的实验项目可能要求保留随机种子。每次读写都使用当前消息明确给出的主机和绝对目录匹配项目。[作用域和指令解析](../../../crates/kagent-core/src/agent/memory.rs)

## 当前可以使用的项目偏好

在桌面对话中逐条发送下面的消息。前三条展示保存、查询和撤回，第四条可以确认撤回结果。这个流程由本机 SQLite 完成，无需模型密钥和 SSH 连接。

```text
记住 node-a 的 /srv/project 的偏好：文献清单保留 DOI
查看 node-a 的 /srv/project 的偏好
忘记 node-a 的 /srv/project 的偏好
查看 node-a 的 /srv/project 的偏好
```

每个“主机、目录”组合保存一条偏好，单行最多 1024 个 UTF-8 字节。再次“记住”会覆盖该项目的旧值并更新版本。记录随本机应用数据目录中的 `conversation.sqlite3` 跨重启保存。清空对话后仍可查询偏好，单独发送“忘记”即可撤回。[SQLite 表](../../../apps/desktop/src/storage/sql/agent_memory.sql) · [桌面存取与回归用例](../../../apps/desktop/src/agent/memory.rs)

保存后、撤回前，若使用模型讨论，可发送 `关于 node-a 的 /srv/project，文献清单应保留哪些字段？`。桌面按指定作用域读取偏好，附上用户来源、版本和更新时间。更新或撤回偏好与更新会话版本在同一事务内提交，基于旧版本生成的迟到回复无法写回。工具调用权限仍由 Rust 驱动校验。[本轮上下文](../context/README.md) · [共享驱动](../../../crates/kagent-core/src/agent/runtime.rs)

## 项目里的多条命名记忆

一次研究可以同时保存基线版本、数据划分和复现说明。每条记忆写入独立的 `agent_memories` 表，以主机、绝对工作目录、名称共同定位。下列操作都能直接在桌面对话中完成。[建表 SQL](../../../apps/desktop/src/storage/sql/named_memories.sql)

```text
记住 node-a 的 /srv/project 的记忆「基线」：采用 baseline-v2
记住 node-a 的 /srv/project 的记忆「数据划分」：验证集采用 split-2024
查看 node-a 的 /srv/project 的记忆「基线」
关于 node-a 的 /srv/project，这次实验采用了哪个基线？
忘记 node-a 的 /srv/project 的记忆「基线」
```

同一名称再次保存时更新该条记录。名称最多 128 个 UTF-8 字节，正文为一行，最多 1024 个字节。本机查询可按名称找回任意一条。向模型讨论时按最近更新顺序读取最多 8 条，在 16 KiB 的上下文预算内装入。清空对话后记忆仍然可用。撤回后，后续模型请求会排除该条记忆，其他名称和项目偏好可继续使用。已显示的聊天消息按原有会话历史管理。

## 下一步设计与验收

下一类记忆考虑已验收的科研结果。例如，保存一次指标汇总时，记录所属项目、简要结论、原作业编号和验收时间。检索先匹配项目，再按任务主题选取，并允许从结论回查原回执。资源余量随时间变化，选机时继续读取主机的最新有效样本。[作业存储](../../../apps/desktop/src/storage/jobs.rs) · [核心选机逻辑](../../../crates/kagent-core/src/dispatch.rs)

当前回归用两台主机上的同名目录检查隔离，并验证重开、撤回及迟到回复。可从仓库根目录运行 `cargo test --locked -p kagent-desktop agent::memory::tests`。未来加入科研结果记忆时，再用同一个实验名分别在两台主机产出结果。只应召回目标项目的记录，引用的作业编号应能定位到同一主机的已验收回执。

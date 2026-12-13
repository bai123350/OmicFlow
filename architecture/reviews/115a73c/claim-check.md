# 结论补查会把另一篇论文的摘要当作反证

**P1 · 在 `115a73c` 上用合成题录复现。** 两条记录的 DOI 一致、PMID 不同时，补查可能将第二篇的原文引到第一篇名下，并据此给出“反驳”判定。冲突数据的出现频率未知。

## 复现与结果

在 [补查测试](../../../apps/desktop/src/research/claim_check/tests.rs#L55) 中，创建空的 `CheckResult`，依次追加两条查询审计记录并调用 `merge_rows`。只启用 PubMed，保证两次查询使用同一来源。各次返回一条合成记录。

| 检索 | 标题 | PMID | DOI | 摘要 |
| --- | --- | --- | --- | --- |
| 中性 | A | 101 | 10.1234/shared | 缺失 |
| 反证 | B | 202 | 10.1234/shared | 测试常量 `CONTRARY` |

向 `apply_judgment` 传入 `quote(1, "contradicts", CONTRARY)`，再调用 `summarize`。实际只剩一条记录，标题为 A，PMID 为 101，摘要和引文均来自 B，最终 `verdict` 为 `contradicted`。此复现使用本地测试数据，未请求真实论文或模型。

## 原因与修复验收

[合并逻辑](../../../apps/desktop/src/research/claim_check.rs#L493) 只要链接或 DOI 任一匹配就合并。补入缺失摘要时保留了旧的 PubMed 链接、标题和 PMID。[引文核验](../../../apps/desktop/src/research/claim_check.rs#L616) 对照的是合并后的摘要，因此原句可以通过核验。

建议复用[常规检索的标识冲突检查](../../../apps/desktop/src/agent/service/automatic/citations.rs#L141)，保留冲突信息供复核，排除归属不明的材料。回归应覆盖同 DOI 不同 PMID、同 PMID 不同 DOI 和两者一致三种情况。前两种不得把 B 的引文记在 A 名下，标识一致时仍应允许补足缺失摘要。

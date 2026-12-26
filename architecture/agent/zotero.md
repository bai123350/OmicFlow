# Zotero 引文键的离线交换

在「文献批筛」打开「Zotero 引文键」，选择一份本地 JSON 文件。预览显示每条记录的外部键、标识、匹配到的本轮标题及冲突原因。勾选要保留的条目，再按「确认所选映射」。预览不写入课题，也不改变论文的纳入、排除状态。

## 文件格式

最多 2,000 条、8 MiB。支持以下两种格式的标识字段子集。

- [CSL JSON](https://github.com/citation-style-language/schema/blob/master/schemas/input/csl-data.json) 顶层为数组，条目显式提供 `citation-key` 和 `DOI` 或 `PMID`。
- [Better BibTeX for Zotero](https://github.com/retorquere/zotero-better-bibtex) JSON 顶层为对象，`items` 数组的条目显式提供 `citationKey` 和 `DOI` 或 `PMID`。

例如，以下 CSL JSON 可以匹配本轮已有同一 DOI 的论文。

```json
[
  {"type": "article", "id": "example", "citation-key": "Chen2026", "DOI": "10.1234/example"}
]
```

字段均为字符串。DOI 支持原文及 `https://doi.org/` 前缀，PMID 使用纯数字字符串。没有显式引文键时跳过该条，不猜测普通 `id` 的语义。键以字母或数字开头，可含字母、数字和 `.:_+-`，最多 128 个 UTF-8 字节。内部键格式保留。

## 冲突与更新

只按 DOI 或 PMID 匹配，禁止标题模糊匹配。两种标识都提供时，不能分别指向不同论文或和本地已知标识矛盾。文件中同键多条、同文多键、外部键已占用、论文已绑定其他键、来源失效或标识冲突时均禁止写入。检查重复键时忽略大小写。

保存时重新检查课题、轮次、修订、标识与来源有效性。任何选中项无法保存时整批取消。改键须点击「解绑」并确认，再重新导入。映射仅对该轮有效，补筛沿用。暂停或历史轮次可查看和导出，不能编辑。新一轮可重用此前导出的 CSL JSON，经复核后再绑定。

## 导出范围

- 「导出映射 CSL JSON」在课题项目的报告目录生成 `OmicFlow-screening-*.csl.json`。仅包含来源有效的映射，`id` 保留内部引文键，`citation-key` 保存外部键，另含标题、通用类型和可用的 DOI 或 PMID。输出是便于复核与重新匹配的简要题录。
- 批筛 CSV、证据表 CSV 保留 `citation_key`，末尾追加 `zotero_key`。证据表的 .bib 保留内部主键，外部键写入 BibLaTeX 的 `ids` 别名字段。传统 BibTeX 工具可能忽略此字段。
- 来源失效时不导出外部键。证据表所选字段存在过期单元格时，该论文的所有导出行和 .bib 均省略外部键。

整个过程使用本地文件，不访问 Zotero 账户、在线库或数据库。只把提取出的引文键、DOI 与 PMID 传给本地应用，附件路径、笔记等其他导入字段不进入课题。输出不会自动更新外部文献库。

## 验证

```powershell
cargo test --locked -p kagent-desktop -- storage::studies::screening:: storage::studies::matrix::
node --test --test-name-pattern="professional screening" apps/desktop/tests/terminal-ui.test.cjs
```

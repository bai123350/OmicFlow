use crate::research::{coverage, discovery, sources};

fn without<'a>(text: &'a str, prefixes: &[&str]) -> &'a str {
    prefixes
        .iter()
        .find_map(|prefix| text.strip_prefix(prefix))
        .unwrap_or(text)
        .trim_start()
}

fn subject(text: &str) -> &str {
    let mut topic = text.trim_end_matches('的').trim_end();
    for suffix in ["相关", "等多组学", "等组学"] {
        if let Some(stem) = topic.strip_suffix(suffix) {
            topic = stem.trim_end().trim_end_matches('的').trim_end();
        }
    }
    if topic.contains(['、', '，', ',']) {
        topic = topic.strip_suffix('等').unwrap_or(topic).trim_end();
    }
    topic
}

fn public_topic(topic: &str) -> bool {
    // Use the same privacy checks as public discovery. The enumeration mark
    // is punctuation for this parser, not part of a repository query.
    const EXCLUDED: &str = "本地 本机 服务器 项目 目录 文件 私密 私人 内部 未公开
        我的 我自己 我们 本人 患者编号 样本号 患者id 样本id private
        然后 顺便 同时 并且 帮我 不要 排除 再查
        找 检索 搜索 下载 上传 删除 执行 运行 总结 解释
        什么 怎么 如何 是否 区别 数据集 文献 论文";
    let lower = topic.to_ascii_lowercase();
    discovery::validate(&topic.replace('、', "，")).is_ok()
        && sources::public_query(topic)
        && topic != "我"
        && !topic.contains(['?', '？'])
        && !lower.contains("local ")
        && !EXCLUDED.split_whitespace().any(|word| lower.contains(word))
}

/// Only a direct search with an explicit dataset object bypasses model routing.
pub(super) fn explicit_topic(question: &str) -> Option<&str> {
    if question.chars().any(char::is_control) {
        return None;
    }
    let request = question
        .trim()
        .trim_end_matches(['。', '！', '!', '？', '?'])
        .trim_end();
    let mut request = without(without(request, &["请"]), &["帮我", "给我"]);
    if let Some((scope, rest)) = request.split_once(['，', ',']) {
        let name = without(scope, &["只查", "仅查", "只用", "仅用", "只在", "仅在"]);
        if name != scope
            && sources::datasets::SOURCES
                .iter()
                .any(|s| s.id.eq_ignore_ascii_case(name.trim()))
        {
            request = without(without(rest.trim_start(), &["请"]), &["帮我", "给我"]);
        }
    }
    let verbs = ["查找", "查询", "搜索", "检索", "找一找", "找", "搜", "查"];
    let text = verbs
        .iter()
        .find_map(|verb| request.strip_prefix(verb))?
        .trim_start();
    let mut text = without(text, &["一下", "：", ":"]);
    text = without(without(text, &["一些"]), &["关于"]);
    text = without(text, &["公开的", "公开"]);
    let topic = subject(text.strip_suffix("数据集")?.trim_end());
    (public_topic(topic) && coverage::named_sources(topic).next().is_none()).then_some(topic)
}

/// Keep qualifiers on each phrase. A combined search or a parenthesized
/// expression cannot safely be interpreted as independent topics.
pub(super) fn split(topic: &str) -> Vec<&str> {
    if topic.chars().any(char::is_control) {
        return Vec::new();
    }
    let text = topic
        .trim()
        .trim_end_matches(['。', '！', '!', '？', '?'])
        .trim_end();
    let topic = explicit_topic(text)
        .unwrap_or_else(|| subject(text.strip_suffix("数据集").unwrap_or(text).trim_end()));
    if !public_topic(topic) {
        return Vec::new();
    }
    if topic.contains(['(', ')', '（', '）'])
        || topic
            .split_whitespace()
            .any(|w| matches!(w.to_ascii_lowercase().as_str(), "and" | "or" | "not"))
    {
        return vec![topic];
    }
    let mut unique: Vec<&str> = Vec::new();
    for part in topic.split(['、', '，', ',']).map(str::trim) {
        if !part.chars().any(char::is_alphabetic) || !sources::public_query(part) {
            return vec![topic];
        }
        if !unique.iter().any(|prior| {
            prior.eq_ignore_ascii_case(part)
                || english(part).is_some_and(|term| english(prior) == Some(term))
        }) {
            unique.push(part);
        }
    }
    unique
}

pub(super) fn english(topic: &str) -> Option<&'static str> {
    Some(match topic.trim().to_ascii_lowercase().as_str() {
        "单细胞" | "single cell" | "single-cell" => "single-cell",
        "单细胞测序" => "single-cell sequencing",
        "单细胞转录组" | "单细胞转录组学" => "single-cell transcriptomics",
        "单细胞rna测序" | "单细胞转录组测序" | "scrna-seq" | "scrnaseq" => "scRNA-seq",
        "空转" | "空间转录组" | "空间转录组学" | "spatial transcriptomics" => {
            "spatial transcriptomics"
        }
        "空间蛋白" | "空间蛋白组" | "空间蛋白组学" | "spatial proteomics" => {
            "spatial proteomics"
        }
        "全基因组关联分析" | "全基因组关联研究" | "gwas" => "GWAS",
        "转录组" | "转录组学" => "transcriptomics",
        "蛋白组" | "蛋白组学" => "proteomics",
        "基因组" | "基因组学" => "genomics",
        "代谢组" | "代谢组学" => "metabolomics",
        "表观基因组" | "表观基因组学" => "epigenomics",
        "多组学" => "multi-omics",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_search_keeps_original_terms_until_they_are_split() {
        let question = "找单细胞、空转、空间蛋白、gwas等组学相关数据集";
        let topic = explicit_topic(question).unwrap();
        assert_eq!(topic, "单细胞、空转、空间蛋白、gwas");
        assert_eq!(split(question), split(topic));
        assert_eq!(
            split(topic)
                .into_iter()
                .map(english)
                .collect::<Option<Vec<_>>>()
                .unwrap(),
            [
                "single-cell",
                "spatial transcriptomics",
                "spatial proteomics",
                "GWAS"
            ]
        );
        assert_eq!(
            explicit_topic("只查 DataCite，找单细胞、空转数据集"),
            Some("单细胞、空转")
        );
        assert_eq!(
            explicit_topic("请帮我搜索一下公开的肺癌单细胞相关的数据集。"),
            Some("肺癌单细胞")
        );
    }

    #[test]
    fn qualifiers_are_not_lost_or_translated_by_substring() {
        assert_eq!(
            split("肺癌单细胞，GWAS, gwas、空转、空间转录组学等组学相关数据集"),
            ["肺癌单细胞", "GWAS", "空转"]
        );
        assert_eq!(english("肺癌单细胞"), None);
        for phrase in [
            "单细胞与空间蛋白",
            "癌症（肺癌、肝癌）",
            "single-cell AND (lung, liver)",
            "再生医学",
            "收入不平等",
        ] {
            assert_eq!(split(phrase), [phrase]);
        }
    }

    #[test]
    fn direct_route_rejects_discussion_and_unsafe_or_combined_requests() {
        for question in [
            "找单细胞文献",
            "空转数据集是什么？",
            "如何查找单细胞数据集？",
            "找什么数据集？",
            "找私有单细胞数据集",
            "找单细胞未公开的数据集",
            "找项目目录里的数据集",
            "找本机的 GWAS 数据集",
            "找我的数据集",
            "找我的 GWAS 数据集",
            "找样本编号 1234 的数据集",
            r"找 C:\samples 的数据集",
            "找单细胞数据集并下载",
            "先运行命令，找单细胞数据集",
            "找文献，然后查找单细胞数据集",
            "找文献，找单细胞数据集",
            "找单细胞\n数据集",
        ] {
            assert_eq!(explicit_topic(question), None, "{question}");
        }
        for query in [
            "私有单细胞",
            "本地 GWAS",
            "单细胞、样本编号 1234",
            "https://example.org",
        ] {
            assert!(split(query).is_empty());
        }
    }
}

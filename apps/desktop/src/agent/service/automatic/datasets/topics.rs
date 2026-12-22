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
        什么 怎么 如何 是否 区别 数据集 文献 论文 链接 网址 地址";
    let lower = topic.to_ascii_lowercase();
    !contains_reference(topic)
        && discovery::validate(&topic.replace('、', "，")).is_ok()
        && sources::public_query(topic)
        && topic != "我"
        && !topic.contains(['?', '？'])
        && !lower.contains("local ")
        && !EXCLUDED.split_whitespace().any(|word| lower.contains(word))
}

pub(super) fn direction(text: &str) -> Option<usize> {
    let stem = reference_stem(text).strip_prefix('第')?;
    let number = stem
        .strip_suffix("研究方向")
        .or_else(|| stem.strip_suffix("方向"))
        .or_else(|| stem.strip_suffix("主题"))?
        .trim_end();
    crate::research::numbers::source_number(number.trim_end_matches('个').trim())
}

// Normalize only while resolving a reference. A real scientific phrase
// containing digits must reach the public topic validator unchanged.
fn reference_stem(text: &str) -> &str {
    let mut stem = without(text.trim(), &["和", "与", "跟"]);
    if let Some((start, end, _)) = crate::research::numbers::counts(stem).last().copied() {
        if matches!(stem[end..].trim(), "个" | "份" | "条" | "套") {
            stem = subject(stem[..start].trim_end());
        }
    }
    let rest = without(stem, &["上文", "上面", "刚才", "之前", "前面"]);
    if rest != stem {
        let tail = without(rest, &["所讨论", "讨论", "提到", "说", "提及"]);
        if tail != rest {
            return tail.trim_start_matches('的').trim();
        }
    }
    stem
}

fn refers_to_context(topic: &str) -> bool {
    let stem = reference_stem(topic);
    if direction(topic).is_some()
        || matches!(stem, "" | "相关" | "它" | "它们" | "相同" | "类似" | "对应")
    {
        return true;
    }
    let rest = without(
        stem,
        &[
            "刚才说的",
            "刚才提到的",
            "刚刚",
            "刚才",
            "上面",
            "上文",
            "上述",
            "前面",
            "之前",
            "这几个",
            "这几",
            "这个",
            "那个",
            "这些",
            "那些",
            "该",
            "这",
            "那",
        ],
    );
    rest != stem
        && matches!(
            rest.trim_start_matches('的'),
            "" | "方向"
                | "研究方向"
                | "主题"
                | "研究主题"
                | "课题"
                | "领域"
                | "方面"
                | "类"
                | "种"
                | "疾病"
                | "病"
                | "研究"
        )
}

fn contains_reference(text: &str) -> bool {
    text.split(['、', '，', ','])
        .any(|part| refers_to_context(subject(part.trim())))
}

// NCBI also hosts PubMed. Interpret this shorthand only in a dataset request.
pub(super) fn named_repository(question: &str) -> Option<&'static str> {
    coverage::named_sources(question).next().or_else(|| {
        question
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|word| word.eq_ignore_ascii_case("ncbi"))
            .then_some("geo")
    })
}

fn repository_prefix(text: &str) -> Option<&str> {
    let lower = text.to_ascii_lowercase();
    let name = ["ncbi geo", "ncbi"]
        .into_iter()
        .chain(sources::datasets::SOURCES.iter().map(|s| s.id))
        .find(|name| {
            lower.starts_with(name)
                && !lower[name.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        })?;
    Some(text[name.len()..].trim_start())
}

fn asks_for_record_page(tail: &str) -> bool {
    let text = tail.trim_start_matches(['，', ',', ' ']);
    let text = without(
        without(text, &["并", "请"]),
        &["给我", "给出", "提供", "附上", "列出"],
    );
    let text = without(text, &["类似于", "类似", "像", "的"]);
    let text = repository_prefix(text).unwrap_or(text);
    let text = without(text, &["这样的", "那样的", "的"]);
    matches!(text, "链接" | "网址" | "官方链接" | "记录页")
}

/// A syntactically complete request may still have an unresolved subject.
fn search_subject(question: &str) -> Option<&str> {
    if question.chars().any(char::is_control) {
        return None;
    }
    let request = question
        .trim()
        .trim_end_matches(['。', '！', '!', '？', '?'])
        .trim_end();
    let mut request = without(without(request, &["请"]), &["帮我", "给我"]);
    for suffix in ["链接", "网址", "记录页"] {
        if let Some(stem) = request.strip_suffix(suffix) {
            let id = stem.trim_end().trim_end_matches('的').trim_end();
            if sources::datasets::geo::requested_series(id).is_some() && public_topic(id) {
                return Some(id);
            }
        }
    }
    let scope = without(
        request,
        &[
            "只查", "仅查", "只用", "仅用", "只在", "仅在", "在", "从", "用",
        ],
    );
    if scope != request {
        let rest = without(repository_prefix(scope)?, &["上", "里", "中"]);
        let rest = rest.trim_start_matches(['，', ',', ' ']);
        request = without(without(rest, &["请"]), &["帮我", "给我"]);
    }
    let verbs = ["查找", "查询", "搜索", "检索", "找一找", "找", "搜", "查"];
    let text = verbs
        .iter()
        .find_map(|verb| request.strip_prefix(verb))?
        .trim_start();
    let mut text = without(text, &["一下", "：", ":"]);
    if let Some(rest) = repository_prefix(text) {
        text = without(rest, &["上的", "里的", "中的", "的"]);
    }
    text = without(without(text, &["一些"]), &["关于"]);
    text = without(text, &["公开的", "公开"]);
    let (topic, tail) = text.split_once("数据集")?;
    if !tail.is_empty() && !asks_for_record_page(tail) {
        return None;
    }
    Some(subject(topic.trim_end()))
}

pub(super) fn explicit_topic(question: &str) -> Option<&str> {
    search_subject(question)
        .filter(|topic| public_topic(topic) && named_repository(topic).is_none())
}

pub(super) fn related_subject(question: &str) -> Option<&str> {
    // Bare "找数据集" does not by itself refer back. Link-only projections
    // have already been handled locally before considering a new search.
    let topic = search_subject(question)?;
    (refers_to_context(topic) && (!topic.is_empty() || question.contains("相关"))).then_some(topic)
}

pub(in crate::agent::service) fn needs_topic(question: &str) -> bool {
    search_subject(question).is_some_and(contains_reference)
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
    fn a_reference_is_not_a_public_dataset_keyword() {
        for question in [
            "帮我找这个方向的数据集",
            "查找这方面相关的数据集",
            "在 NCBI GEO 上找一些上述主题的数据集",
            "找第二个方向的数据集",
            "找和它相关的数据集",
            "找这些数据集的链接",
        ] {
            assert_eq!(explicit_topic(question), None, "{question}");
        }
        for label in ["这方面", "上述主题", "第二个方向", "这些", "相关"] {
            assert!(split(label).is_empty(), "{label}");
        }
    }

    #[test]
    fn a_mixed_topic_cannot_send_a_reference_or_ignore_a_direction() {
        let request = "找和第二个方向相关的数据集";
        assert_eq!(related_subject(request).and_then(direction), Some(2));
        for mixed in ["这个方向、GWAS", "单细胞，第二个方向", "空转,这方面"] {
            assert!(split(mixed).is_empty(), "{mixed}");
            assert!(explicit_topic(&format!("找{mixed}数据集")).is_none());
        }
    }

    #[test]
    fn quantity_and_discussion_modifiers_are_not_topics() {
        for request in [
            "在 GEO 上找这个方向的3个数据集",
            "找3个相关数据集",
            "找刚才讨论的数据集",
            "帮我找和上文提到的这个方向相关的数据集",
        ] {
            assert!(explicit_topic(request).is_none(), "{request}");
        }
    }

    #[test]
    fn geo_scope_is_not_a_public_search_term() {
        for question in [
            "只查 NCBI GEO，找单细胞数据集",
            "在 NCBI 上找单细胞数据集",
            "请帮我从 GEO 里搜索单细胞数据集",
            "找 NCBI 的单细胞数据集",
            "找单细胞数据集，给我类似于 NCBI 的链接",
            "帮我查一下单细胞数据集的 GEO 链接",
        ] {
            assert_eq!(explicit_topic(question), Some("单细胞"), "{question}");
        }
        for question in [
            "从 GEO 下载单细胞数据集",
            "找本地的单细胞数据集，给我 NCBI 链接",
            "不要查 NCBI，找单细胞数据集",
            "找单细胞数据集，给我 NCBI 链接并下载",
            "给我上面的数据集的 GEO 链接",
        ] {
            assert_eq!(explicit_topic(question), None, "{question}");
        }
    }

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

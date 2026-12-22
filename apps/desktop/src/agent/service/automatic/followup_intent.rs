use kagent_core::agent::research::{natural_paper_command, PaperCommand};

/// Only an unfilled natural-language comparison can refer to a saved pair.
/// Explicit skill invocations and supplied material belong to the paper reader.
pub(super) fn compare_pair(question: &str) -> bool {
    matches!(
        natural_paper_command(question),
        Some(PaperCommand::Read {
            command: "论文对读",
            material: "",
        })
    ) && !new_material_or_search(question)
}

fn new_material_or_search(text: &str) -> bool {
    text.contains(['\n', '\r', '：', ':', '“', '”', '"', '「', '」'])
        || [
            "不要总结",
            "不用总结",
            "不需要总结",
            "别总结",
            "不要写",
            "重新检索",
            "重新搜索",
            "再检索",
            "再搜索",
            "另外检索",
            "另外搜索",
            "检索更多",
            "检索最新",
            "搜索更多",
            "搜索最新",
            "do not ",
            "don't ",
            "instead of ",
            "search again",
            "another search",
            "search for more",
            "find more",
        ]
        .iter()
        .any(|term| text.contains(term))
}

/// A reference to an existing bibliography must be explicit. Pasted paper
/// material and requests to search additional sources keep their own routes.
pub(super) fn requested(question: &str) -> bool {
    let text = question.trim().to_ascii_lowercase();
    if new_material_or_search(&text) {
        return false;
    }
    let chinese_reference = [
        "上述", "上面", "以上", "前面", "刚才", "刚刚", "这些", "这批",
    ]
    .iter()
    .any(|anchor| {
        text.match_indices(anchor).any(|(offset, _)| {
            let tail = &text[offset + anchor.len()..];
            let tail = tail.strip_prefix('的').unwrap_or(tail);
            let tail = [
                "检索到的",
                "检索出的",
                "检索的",
                "找到的",
                "查到的",
                "搜索到的",
                "搜索的",
                "列出的",
                "给出的",
                "这批",
                "这些",
                "几篇",
            ]
            .iter()
            .find_map(|prefix| tail.strip_prefix(prefix))
            .unwrap_or(tail);
            [
                "文献",
                "论文",
                "文章",
                "题录",
                "书目",
                "检索结果",
                "搜索结果",
            ]
            .iter()
            .any(|noun| tail.starts_with(noun))
        })
    });
    if chinese_reference {
        let text = text.trim_start_matches(['请', '把', '将']);
        let text = text.strip_prefix("帮我").unwrap_or(text);
        return ![
            "如何",
            "怎么",
            "什么是",
            "解释",
            "为什么",
            "不要",
            "别",
            "不用",
        ]
        .iter()
        .any(|prefix| text.starts_with(prefix))
            && (text.starts_with("综述")
                || ["总结", "小结", "归纳", "汇总", "概括", "梳理"]
                    .iter()
                    .any(|term| text.contains(term))
                || (text.contains("报告") || text.contains("综述"))
                    && [
                        "写",
                        "生成",
                        "形成",
                        "给我",
                        "做",
                        "出一份",
                        "整理",
                        "提供",
                        "编制",
                        "需要",
                        "输出",
                    ]
                    .iter()
                    .any(|verb| text.contains(verb)));
    }
    let words = text
        .split(|ch: char| !ch.is_ascii_alphabetic())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let words = format!(" {words} ");
    let request = [
        "summarize",
        "summarise",
        "synthesize",
        "synthesise",
        "review",
    ]
    .iter()
    .any(|word| words.contains(&format!(" {word} ")))
        || [
            " a summary ",
            " a report ",
            " the summary ",
            " the report ",
            " summary of ",
            " report on ",
        ]
        .iter()
        .any(|phrase| words.contains(phrase));
    request
        && ![" how to ", " how do i ", " explain how "]
            .iter()
            .any(|lead| words.starts_with(lead))
        && [
            "papers",
            "articles",
            "studies",
            "references",
            "sources",
            "search results",
            "literature",
        ]
        .iter()
        .any(|noun| {
            [
                "these",
                "those",
                "above",
                "previous",
                "preceding",
                "aforementioned",
            ]
            .iter()
            .any(|before| words.contains(&format!(" {before} {noun} ")))
                || [
                    "above",
                    "listed above",
                    "mentioned above",
                    "you found",
                    "you just found",
                    "we found",
                    "from the previous search",
                ]
                .iter()
                .any(|after| words.contains(&format!(" {noun} {after} ")))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_requests_to_summarize_only_an_explicitly_referenced_bibliography() {
        for question in [
            "请总结上述文献",
            "把上面的论文写成一份报告。",
            "梳理刚才检索到的文献",
            "基于这些文献写一份报告并引用来源",
            "给我一份以上检索结果的综述",
            "Please summarize the papers above.",
            "Summarise these articles",
            "Write a report about the previous search results.",
            "Review the studies you found.",
        ] {
            assert!(requested(question), "{question}");
        }
        for question in [
            "如何总结上述文献？",
            "请总结这些实验记录",
            "如何写文献报告",
            "检索上述文献的引用",
            "这些文献是报告还是论文？",
            "请总结上述文献：这次提供的新材料",
            "不要总结这些文献，重新搜索图算法",
            "How to summarize these papers?",
            "Summarize the papers below",
            "Search for graph models",
            "Do these papers report improvements?",
        ] {
            assert!(!requested(question), "{question}");
        }
    }

    #[test]
    fn pair_comparison_never_intercepts_pasted_papers_or_explicit_skill_calls() {
        for request in [
            "比较这两篇论文的方法",
            "帮我对比这两篇文章的设计",
            "比较刚才检索到的这两篇论文",
        ] {
            assert!(compare_pair(request), "{request}");
        }
        for request in [
            "论文对读：材料甲\n---\n材料乙",
            "比较这两篇论文的方法：材料甲\n---\n材料乙",
            "请比较下面两篇论文\n材料甲\n---\n材料乙",
            "怎么比较这两篇论文的方法？",
            "只解释这两篇论文",
            "比较这两篇论文并重新检索最新文献",
        ] {
            assert!(!compare_pair(request), "{request}");
        }
    }
}

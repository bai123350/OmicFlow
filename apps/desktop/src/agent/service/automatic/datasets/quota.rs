//! A quantity can refine an existing dataset search without naming any
//! topics. Never use the refinement itself as a public repository query.
use super::topics;
use crate::research::numbers::counts;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::agent::service) struct Quota<'a> {
    pub(in crate::agent::service) count: usize,
    /// False leaves the scope unspecified, so a correction can inherit it.
    pub(in crate::agent::service) per_topic: bool,
    pub(in crate::agent::service) search: Option<&'a str>,
}

fn consume<'a>(text: &'a str, words: &str) -> Option<&'a str> {
    words
        .split_whitespace()
        .filter_map(|word| text.strip_prefix(word))
        .min_by_key(|tail| tail.len())
        .map(str::trim_start)
}

fn constraint(clause: &str) -> Option<(usize, bool)> {
    // Take the last numeral so 每一个 and 每一类 can precede the count.
    // All other characters must also match, including both sides of it.
    let (start, end, count) = counts(clause).last().copied()?;
    if count == 0 {
        return None;
    }
    let mut prefix = clause[..start].trim();
    let mut per_topic = false;
    let mut minimum = false;
    while !prefix.is_empty() {
        if let Some(rest) = consume(prefix, "每一个 每个 每种 每一 每 各个 各自 各")
        {
            per_topic = true;
            prefix = consume(rest, "研究方向 组学方向 方向 主题 领域 类别 类型 类 种 组")
                .unwrap_or(rest);
        } else if let Some(rest) = consume(prefix, "分别 都") {
            per_topic = true;
            prefix = rest;
        } else if let Some(rest) = consume(prefix, "至少 最少 不少于 不低于 ≥ >=") {
            minimum = true;
            prefix = rest;
        } else {
            prefix = consume(
                prefix,
                "请 帮我 给我 麻烦 再确认 继续 再 按 要 需要 保证 确保 达到
                 查找 查询 查 搜索 搜 找到 找 检索 补齐 补足 补到 补充 补全 ， ,",
            )?;
        }
    }
    let tail = clause[end..].trim_start();
    let tail = consume(tail, "个 份 条 套 项 组").unwrap_or(tail);
    let dataset = tail.strip_prefix("数据集");
    let rest = dataset.unwrap_or(tail).trim();
    if !rest.is_empty() {
        if !matches!(rest, "以上" | "或更多" | "以上的数据集") {
            return None;
        }
        minimum = true;
    }
    (per_topic || minimum || dataset.is_some()).then_some((count, per_topic))
}

pub(in crate::agent::service) fn parse(question: &str) -> Option<Quota<'_>> {
    let lower = question.to_ascii_lowercase();
    if question.chars().any(char::is_control)
        || [
            "离线",
            "联网",
            "本地",
            "未公开",
            "offline",
            "do not go online",
        ]
        .iter()
        .any(|term| lower.contains(term))
    {
        return None;
    }
    let text = question
        .trim()
        .trim_end_matches(['。', '！', '!'])
        .trim_end();
    let (count, per_topic, search) = if let Some((count, per_topic)) = constraint(text) {
        (count, per_topic, None)
    } else {
        // Keep the original search intact, including source restrictions
        // and punctuation between topics. Validate it as a fresh request.
        let (_, tail) = text.split_once("数据集")?;
        let search = &text[..text.len() - tail.len()];
        topics::explicit_topic(search)?;
        let suffix = tail
            .trim_start()
            .trim_start_matches(['，', ',', '；', ';', '。'])
            .trim_start();
        let (count, per_topic) = constraint(suffix)?;
        (count, per_topic, Some(search))
    };
    Some(Quota {
        count,
        per_topic,
        search,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_per_topic_targets_from_short_corrections() {
        for text in [
            "每个方向至少找3个",
            "每个方向至少找三个数据集",
            "每类不少于３个",
            "各找三份",
            "再确认每个方向3个",
            "每一个研究方向都要至少 3 个数据集。",
            "请按每个主题分别补齐三条",
            "每个方向，找 3 份以上的数据集",
        ] {
            assert_eq!(
                parse(text),
                Some(Quota {
                    count: 3,
                    per_topic: true,
                    search: None
                }),
                "{text}"
            );
        }
        for text in ["至少 3 个数据集", "至少三个", "3个数据集"] {
            assert_eq!(
                parse(text),
                Some(Quota {
                    count: 3,
                    per_topic: false,
                    search: None
                }),
                "{text}"
            );
        }
    }

    #[test]
    fn fresh_search_keeps_scope_and_topics_but_excludes_the_constraint() {
        let search = "只查 DataCite，找单细胞、空转数据集";
        let question = format!("{search}，每个方向至少十二个数据集。");
        assert_eq!(
            parse(&question),
            Some(Quota {
                count: 12,
                per_topic: true,
                search: Some(search)
            })
        );
        assert_eq!(
            parse("找单细胞、空转数据集，每个方向至少3个")
                .unwrap()
                .search,
            Some("找单细胞、空转数据集")
        );
    }

    #[test]
    fn rejects_ambiguous_numbers_and_unrelated_or_private_requests() {
        for text in [
            "3",
            "第3个数据集",
            "每个方向最多3个",
            "每个方向3到5个",
            "每类至少0个",
            "每个方向至少3篇文献",
            "每个方向至少找3个是什么意思？",
            "不要每个方向找3个",
            "每个方向至少找3个，别联网",
            "不要联网，至少 3 个数据集",
            "一共3个数据集",
            "找未公开数据集，每个方向至少3个",
            "找私有数据集，每类至少3个",
            "找 offline only 数据集，每类至少3个",
            "找 private 数据集，每类至少3个",
            "找离线肺癌数据集，每类至少3个",
            "找单细胞数据集，每类3个并下载",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }
}

//! A quantity refinement changes an existing task, never its public queries.
use super::topics;
use crate::research::numbers::counts;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Quantity {
    AtLeast(usize),
    Additional(usize),
    Continue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scope {
    Inherit,
    Total,
    PerTopic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Quota<'a> {
    pub quantity: Quantity,
    pub scope: Scope,
    pub search: Option<&'a str>,
}

fn consume<'a>(text: &'a str, words: &str) -> Option<&'a str> {
    words
        .split_whitespace()
        .filter_map(|word| text.strip_prefix(word))
        .min_by_key(|tail| tail.len())
        .map(str::trim_start)
}

fn constraint(clause: &str) -> Option<Quota<'_>> {
    // Take the last numeral so 每一个 and 每一类 can precede the count.
    // All other characters must also match, including both sides of it.
    let (start, end, count) = counts(clause).last().copied()?;
    if count == 0 {
        return None;
    }
    let mut prefix = clause[..start].trim();
    let mut scope = Scope::Inherit;
    let mut minimum = false;
    let mut additional = false;
    let mut action = false;
    while !prefix.is_empty() {
        if let Some(rest) = consume(prefix, "每一个 每个 每种 每一 每 各个 各自 各 分别 都") {
            if scope == Scope::Total {
                return None;
            }
            scope = Scope::PerTopic;
            prefix = consume(rest, "研究方向 组学方向 方向 主题 领域 类别 类型 类 种 组")
                .unwrap_or(rest);
        } else if let Some(rest) = consume(prefix, "合计 总共 一共 总计 总数") {
            if scope == Scope::PerTopic {
                return None;
            }
            scope = Scope::Total;
            prefix = rest;
        } else if let Some(rest) = consume(prefix, "至少 最少 不少于 不低于 ≥ >= 补齐 补足 补到 补全 达到 再确认 继续补齐 继续补到 继续补足 继续补全") {
            minimum = true;
            prefix = rest;
        } else if let Some(rest) = consume(prefix, "再 多 另外 新增 增加 追加 补充 继续") {
            additional = true;
            prefix = rest;
        } else if let Some(rest) = consume(prefix, "查找 查询 查 搜索 搜 找到 找 检索") {
            action = true;
            prefix = rest;
        } else {
            prefix = consume(prefix, "请 帮我 给我 麻烦 按 要 需要 保证 确保 ， ,")?;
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
    if !additional
        && !minimum
        && !action
        && scope != Scope::PerTopic
        && (scope == Scope::Total || dataset.is_none())
    {
        return None;
    }
    Some(Quota {
        quantity: if additional {
            Quantity::Additional(count)
        } else {
            Quantity::AtLeast(count)
        },
        scope,
        search: None,
    })
}

pub(super) fn parse(question: &str) -> Option<Quota<'_>> {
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
        .trim_end_matches(['。', '！', '!', '？', '?'])
        .trim_end();
    let text = ["可以吗", "行吗", "好吗", "吧", "呗"]
        .iter()
        .find_map(|suffix| text.strip_suffix(suffix))
        .map(|s| s.trim_end().trim_end_matches(['，', ',']).trim_end())
        .unwrap_or(text);
    let short = text.strip_prefix('请').unwrap_or(text).trim_start();
    let short = short.strip_prefix("帮我").unwrap_or(short).trim_start();
    if matches!(
        short,
        "继续"
            | "继续检索"
            | "继续搜索"
            | "继续找"
            | "继续查"
            | "继续找数据集"
            | "继续检索数据集"
            | "再找一些数据集"
    ) {
        return Some(Quota {
            quantity: Quantity::Continue,
            scope: Scope::Inherit,
            search: None,
        });
    }
    if let Some(q) = constraint(text) {
        return Some(q);
    }
    // Keep the original search intact, including source restrictions
    // and punctuation between topics. Validate it as a fresh request.
    let (_, tail) = text.split_once("数据集")?;
    let search = &text[..text.len() - tail.len()];
    topics::explicit_topic(search)?;
    let suffix = tail
        .trim_start()
        .trim_start_matches(['，', ',', '；', ';', '。'])
        .trim_start();
    Some(Quota {
        search: Some(search),
        ..constraint(suffix)?
    })
}

/// The model may interpret a paraphrase, never supply a query or invent the
/// count. Reject conflicting scopes, read-only questions and negated actions.
pub(super) fn validated(
    question: &str,
    goal: crate::models::DatasetGoal,
) -> Option<Quota<'static>> {
    let text = question.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
    let numbers = counts(&text);
    if goal.count == 0
        || numbers.len() != 1
        || numbers[0].2 != goal.count
        || !has(&[
            "找", "检索", "搜", "补", "收集", "追加", "增加", "凑", "find ", "search ", "collect ",
            "add ",
        ])
        || has(&[
            "不要",
            "不用",
            "不需要",
            "不必",
            "不许",
            "不联网",
            "别找",
            "别搜",
            "别补",
            "别联网",
            "别再",
            "不再",
            "无需",
            "无需联网",
            "停止",
            "取消",
            "禁止",
            "离线",
            "本地",
            "最多",
            "是什么意思",
            "怎么",
            "如何",
            "第",
            "论文",
            "文献",
            "下载",
            "只看",
            "仅看",
            "已有多少",
            "offline",
            "don't",
            "do not",
            "without ",
            "no more",
            "only show",
        ])
        || has(&["合计", "总共", "一共", "in total"]) && goal.per_topic
        || has(&["补齐", "补够", "补到", "凑到", "凑够", "达到"]) && goal.additional
        || has(&["再找", "额外", "新增", "追加", " more ", "additional"]) && !goal.additional
    {
        return None;
    }
    let each = has(&["每", "各", "分别", "逐个", "each ", "per "]);
    if goal.per_topic != each {
        return None;
    }
    Some(Quota {
        quantity: if goal.additional {
            Quantity::Additional(goal.count)
        } else {
            Quantity::AtLeast(goal.count)
        },
        scope: if each { Scope::PerTopic } else { Scope::Total },
        search: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_per_topic_targets_from_short_corrections() {
        for text in [
            "每个方向至少找3个",
            "每个方向至少找三个吧",
            "每个方向至少找三个，可以吗？",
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
                    quantity: Quantity::AtLeast(3),
                    scope: Scope::PerTopic,
                    search: None
                }),
                "{text}"
            );
        }
        for text in ["至少 3 个数据集", "至少三个", "3个数据集"] {
            assert_eq!(
                parse(text),
                Some(Quota {
                    quantity: Quantity::AtLeast(3),
                    scope: Scope::Inherit,
                    search: None
                }),
                "{text}"
            );
        }
    }

    #[test]
    fn binds_relative_counts_total_overrides_and_resumes_without_a_topic_query() {
        for (text, scope, quantity) in [
            ("再找3个数据集", Scope::Inherit, Quantity::Additional(3)),
            ("再帮我找三个吧", Scope::Inherit, Quantity::Additional(3)),
            ("每个方向再找2个", Scope::PerTopic, Quantity::Additional(2)),
            ("每个方向补到2个", Scope::PerTopic, Quantity::AtLeast(2)),
            ("合计至少3个", Scope::Total, Quantity::AtLeast(3)),
            ("请继续检索吧", Scope::Inherit, Quantity::Continue),
        ] {
            assert_eq!(
                parse(text),
                Some(Quota {
                    scope,
                    quantity,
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
                quantity: Quantity::AtLeast(12),
                scope: Scope::PerTopic,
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
            "再找3个，别联网",
            "继续检索，不要联网",
            "继续检索论文",
            "合计每个方向3个",
            "再找3篇论文",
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

//! Resolve only explicit source ordinals and bracketed citations. Counts and
//! dates in ordinary prose never select a row. Keep original receipt IDs.
use super::{source_number, SummarySource};

pub(super) const RANGE: &[char] = &['至', '到', '-', '–', '—', '~', '～'];
const LIST: &[char] = &['、', '，', ',', '和', '与', '及', ';', '；'];
const UNIT: &[char] = &['个', '条', '篇', '项', '份'];
// Bound expansion even for a malformed or adversarial model citation.
const MAX_IDS: usize = 1024;

#[derive(Default, Debug, PartialEq)]
pub(super) struct Selection {
    pub include: Vec<usize>,
    pub exclude: Vec<usize>,
}

// Each component must have an explicit marker and an end delimiter. This
// also lets the local link grammar consume exactly the same spans as parse().
pub(super) fn group(text: &str) -> Option<(&str, &str)> {
    let (body, tail) = if let Some(rest) = text.strip_prefix('第') {
        let (_, mut tail) = rest.split_once(UNIT)?;
        // The noun after 第一个和第三个 applies to both ordinals. Don't
        // select the first row when the user is talking about directions.
        loop {
            let next = tail.trim_start();
            let Some(rest) = next
                .strip_prefix("以及")
                .or_else(|| next.strip_prefix(LIST))
                .or_else(|| next.strip_prefix(RANGE))
            else {
                break;
            };
            let Some((_, after)) = rest
                .trim_start()
                .strip_prefix('第')
                .and_then(|s| s.split_once(UNIT))
            else {
                break;
            };
            tail = after;
        }
        if [
            "方向",
            "研究方向",
            "主题",
            "问题",
            "步骤",
            "任务",
            "组",
            "类别",
            "领域",
            "阶段",
            "月",
            "季度",
            "版本",
        ]
        .iter()
        .any(|noun| tail.trim_start().starts_with(noun))
        {
            return None;
        }
        (rest[..rest.len() - tail.len()].trim_end_matches(UNIT), tail)
    } else if let Some(rest) = text.strip_prefix('[') {
        rest.split_once(']')?
    } else {
        text.strip_prefix('【')?.split_once('】')?
    };
    // Ignore prose such as 第一定律 and non-numeric Markdown labels.
    let body = body.trim();
    if !body.chars().all(|c| {
        c.is_whitespace()
            || c.is_ascii_digit()
            || ('０'..='９').contains(&c)
            || "零一二三四五六七八九十百千两第以".contains(c)
            || UNIT.contains(&c)
            || RANGE.contains(&c)
            || LIST.contains(&c)
    }) && source_number(body).is_none()
    {
        return None;
    }
    (!body.is_empty()).then_some((body, tail))
}

fn number(text: &str) -> Option<usize> {
    source_number(
        text.trim()
            .trim_start_matches('第')
            .trim_end_matches(UNIT)
            .trim(),
    )
}

fn append(ids: &mut Vec<usize>, start: usize, end: usize) -> Option<()> {
    if end.checked_sub(start)? >= MAX_IDS {
        return None;
    }
    for id in start..=end {
        if !ids.contains(&id) {
            if ids.len() == MAX_IDS {
                return None;
            }
            ids.push(id);
        }
    }
    Some(())
}

impl Selection {
    /// None indicates a malformed numeric reference, never an implicit "all".
    pub fn parse(text: &str) -> Option<Self> {
        let mut result = Self::default();
        let mut rest = text;
        let mut previous = None;
        let mut negative = false;
        while let Some(i) = rest.find(['第', '[', '【']) {
            let (prefix, marked) = rest.split_at(i);
            let Some((body, tail)) = group(marked) else {
                rest = &marked[marked.chars().next()?.len_utf8()..];
                previous = None;
                continue;
            };
            let join = prefix.trim();
            let range = previous.is_some() && join.chars().count() == 1 && join.starts_with(RANGE);
            if previous.is_none()
                || !(range || join == "以及" || join.trim_matches(LIST).is_empty())
            {
                negative = [
                    "除",
                    "除了",
                    "除去",
                    "去掉",
                    "排除",
                    "剔除",
                    "不要",
                    "不含",
                    "不包括",
                    "跳过",
                    "except",
                    "excluding",
                ]
                .iter()
                .any(|word| join.ends_with(word));
            }
            negative |= tail.trim_start().starts_with("除外");
            let ids = if negative {
                &mut result.exclude
            } else {
                &mut result.include
            };
            for (index, part) in body.replace("以及", "、").split(LIST).enumerate() {
                let (first, last) = if let Some(id) = number(part) {
                    (id, id)
                } else {
                    let (a, b) = part.split_once(RANGE)?;
                    (number(a)?, number(b)?)
                };
                if index == 0 && range {
                    append(ids, previous?, first)?;
                }
                append(ids, first, last)?;
                previous = Some(last);
            }
            rest = tail;
        }
        Some(result)
    }

    pub fn explicit(&self) -> bool {
        !self.include.is_empty() || !self.exclude.is_empty()
    }

    pub fn original(&self) -> bool {
        !self.include.is_empty()
    }

    pub fn retain(&self, rows: &mut Vec<SummarySource>) {
        rows.retain(|row| {
            (!self.original() || self.include.contains(&row.id)) && !self.exclude.contains(&row.id)
        });
    }

    pub fn missing(&self, rows: &[SummarySource]) -> Vec<String> {
        self.include
            .iter()
            .filter(|id| !self.exclude.contains(id) && !rows.iter().any(|r| r.id == **id))
            .map(usize::to_string)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_ordinals_ranges_and_citations_share_original_ids() {
        for (text, expected) in [
            ("第 1、３ 至第五条和[3]", vec![1, 3, 4, 5]),
            ("第二条到第四条、第六条", vec![2, 3, 4, 6]),
            ("[1, 3–5] 和【7】", vec![1, 3, 4, 5, 7]),
            ("[1]-[3]、[5]", vec![1, 2, 3, 5]),
            ("第 2 个数据集和第4个数据集", vec![2, 4]),
            ("第一、二以及第四份", vec![1, 2, 4]),
        ] {
            let selection = Selection::parse(text).unwrap();
            assert_eq!(selection.include, expected, "{text}");
            assert!(selection.exclude.is_empty());
        }
    }

    #[test]
    fn counts_directions_and_dates_are_not_source_ids() {
        for text in [
            "每个方向至少找 3 个数据集",
            "第二个方向从 2023 到 2026 年至少找３个",
            "第 1、3 个研究方向分别查 5 份",
            "第一个和第三个方向各找3个数据集",
            "第一定律，2025 年第一季度",
            "[资料] 什么意思",
        ] {
            assert_eq!(
                Selection::parse(text).unwrap(),
                Selection::default(),
                "{text}"
            );
        }
        let selection = Selection::parse("除了第2、4条和[5]，其余都要").unwrap();
        assert_eq!(selection.exclude, [2, 4, 5]);
        assert!(selection.include.is_empty());
    }

    #[test]
    fn invalid_ranges_cannot_expand_or_silently_select_an_endpoint() {
        for text in ["第4到第1条", "[0, 1]", "[2-999999999]", "[1]–[99999999]"] {
            assert_eq!(Selection::parse(text), None, "{text}");
        }
    }
}

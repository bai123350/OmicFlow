/// Coverage requested by the user. Budgets and the source's actual supply
/// still bound every run, even when a requested minimum cannot be reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Coverage {
    pub(super) min_sources: usize,
    pub(super) max_sources: Option<usize>,
    pub(super) min_pages: u32,
}

impl Coverage {
    pub(super) fn from_question(question: &str, survey: bool) -> Self {
        let text = question.to_lowercase();
        let mut coverage = Self {
            min_sources: 0,
            max_sources: None,
            min_pages: 1,
        };
        let mut amounts = counts(&text).into_iter().peekable();
        let mut specified = false;
        let mut ordinal_paper = false;
        while let Some((start, end, value)) = amounts.next() {
            let before = text[..start].trim_end();
            let year = (1900..=2100).contains(&value);
            if before.ends_with('第') && paper_unit(&text[end..]).is_some() {
                ordinal_paper = true;
                continue;
            }
            if ends_with(
                before,
                &["第", "几", "pmid", "pmid:", "pmid：", "doi:", "doi："],
            ) || (year
                && ends_with(
                    before,
                    &["from", "since", "in", "after", "before", "to", "–", "-"],
                ))
            {
                continue;
            }
            let unit = paper_unit(&text[end..]);
            if specified && is_subset(before, unit.unwrap_or(&text[end..]).trim_start()) {
                continue;
            }
            if let Some(&(next_start, next_end, upper)) = amounts.peek() {
                let between = &text[end..next_start];
                let separator = paper_unit(between).unwrap_or(between).trim();
                if year
                    && (1900..=2100).contains(&upper)
                    && unit.is_none()
                    && ["-", "–", "—", "至", "到", "to"].contains(&separator)
                {
                    amounts.next();
                    continue;
                }
                if value <= upper
                    && paper_unit(&text[next_end..]).is_some()
                    && (["-", "–", "—", "~", "～", "至", "到", "to"].contains(&separator)
                        || (separator == "and" && before.ends_with("between")))
                {
                    coverage.min_sources = value;
                    coverage.max_sources = Some(upper);
                    specified = true;
                    amounts.next();
                    continue;
                }
            }
            let Some(after) = unit else { continue };
            let after = after.trim_start();
            if ends_with(
                before,
                &[
                    "不少于",
                    "不低于",
                    "至少",
                    "at least",
                    "no fewer than",
                    "a minimum of",
                    ">=",
                    "≥",
                ],
            ) || after.starts_with("以上")
                || after.starts_with("或更多")
                || after.starts_with("or more")
            {
                coverage.min_sources = value;
            } else if ends_with(
                before,
                &[
                    "最多",
                    "至多",
                    "不超过",
                    "不多于",
                    "上限为",
                    "at most",
                    "up to",
                    "no more than",
                    "a maximum of",
                    "<=",
                    "≤",
                ],
            ) || after.starts_with("以内")
                || after.starts_with("以下")
                || after.starts_with("or fewer")
            {
                coverage.max_sources = Some(value);
            } else {
                coverage.min_sources = value;
                coverage.max_sources = Some(value);
            }
            specified = true;
        }
        let broad = [
            "调研",
            "综述",
            "文献回顾",
            "梳理",
            "系统检索",
            "research the literature",
            "literature review",
            "scoping review",
            "systematic review",
            "survey the literature",
            "survey of",
            "review the literature",
            "review of the literature",
            "research overview",
        ];
        let focused = [
            "某篇",
            "这篇",
            "那篇",
            "特定论文",
            "给个例子",
            "举例",
            "示例",
            "几篇即可",
            "随便几篇",
            "只要几篇",
            "只需几篇",
            "几个例子",
            "这份综述",
            "这项综述",
            "this review",
            "this paper",
            "a specific paper",
            "this article",
            "a specific article",
            "a few papers",
            "a few articles",
            "a few studies",
            "a few references",
            "a few examples",
            "an example",
            "first page only",
            "只查一页",
            "只看第一页",
        ];
        let specific_pmid = text.match_indices("pmid").any(|(index, _)| {
            text[index + 4..]
                .trim_start_matches([' ', ':', '：'])
                .starts_with(|c: char| c.is_ascii_digit())
        });
        let specific_doi = text.match_indices("10.").any(|(index, _)| {
            let token = text[index..].split_whitespace().next().unwrap_or_default();
            crate::research::doi::resolver_url(token).is_some()
        });
        if !specified
            && !ordinal_paper
            && !specific_pmid
            && !specific_doi
            && (survey || broad.iter().any(|s| text.contains(s)))
            && !focused.iter().any(|s| text.contains(s))
        {
            coverage.min_pages = 2;
        }
        coverage
    }
}

fn is_subset(before: &str, after: &str) -> bool {
    let sentence = before
        .rsplit(['。', '.', '；', ';'])
        .next()
        .unwrap_or(before);
    let (previous, clause) = sentence.rsplit_once(['，', ',']).unwrap_or(("", sentence));
    if clause.contains("其中") || clause.contains("从中") {
        return true;
    }
    let pronouns = ["of those", "of them"];
    let reads_subset = clause
        .split_whitespace()
        .any(|word| matches!(word, "read" | "compare" | "summarize" | "review" | "select"));
    (reads_subset && ends_with(previous.trim_end(), &pronouns))
        || pronouns.iter().any(|prefix| {
            after
                .strip_prefix(prefix)
                .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_alphabetic()))
        })
}

fn ends_with(text: &str, markers: &[&str]) -> bool {
    markers.iter().any(|marker| {
        text.strip_suffix(marker).is_some_and(|prefix| {
            !marker.starts_with(|c: char| c.is_ascii_alphabetic())
                || !prefix.ends_with(|c: char| c.is_ascii_alphabetic())
        })
    })
}

// Return the unconsumed text so "五篇至十篇" and "5 papers or more"
// can use the same quantity parser as "五至十篇" and "5 papers".
fn paper_unit(s: &str) -> Option<&str> {
    let mut s = s.trim_start();
    for unit in ["篇", "条文献", "条题录"] {
        if let Some(rest) = s.strip_prefix(unit) {
            return Some(rest);
        }
    }
    while let Some((word, rest)) = s.split_once(char::is_whitespace) {
        if ![
            "relevant",
            "recent",
            "related",
            "peer-reviewed",
            "original",
            "research",
            "review",
            "clinical",
            "scientific",
        ]
        .contains(&word)
        {
            break;
        }
        s = rest.trim_start();
    }
    for unit in [
        "papers",
        "paper",
        "articles",
        "article",
        "studies",
        "study",
        "publications",
        "publication",
        "references",
        "sources",
    ] {
        if let Some(rest) = s.strip_prefix(unit) {
            if !rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
                return Some(rest);
            }
        }
    }
    None
}

fn counts(text: &str) -> Vec<(usize, usize, usize)> {
    let mut result: Vec<(usize, usize, usize)> = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, first)) = chars.next() {
        let class: fn(char) -> bool = match first {
            '0'..='9' | '０'..='９' => |c| c.is_ascii_digit() || ('０'..='９').contains(&c),
            'a'..='z' => |c| c.is_ascii_lowercase(),
            c if chinese_digit(c).is_some() || "十百千".contains(c) => {
                |c| chinese_digit(c).is_some() || "十百千".contains(c)
            }
            _ => continue,
        };
        while chars.next_if(|(_, c)| class(*c)).is_some() {}
        let end = chars.peek().map_or(text.len(), |(i, _)| *i);
        let token = &text[start..end];
        let value = if first.is_ascii_lowercase() {
            const SMALL: &str = "one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen";
            const TENS: &str = "twenty thirty forty fifty sixty seventy eighty ninety";
            SMALL
                .split_whitespace()
                .position(|word| word == token)
                .map(|i| i + 1)
                .or_else(|| {
                    TENS.split_whitespace()
                        .position(|word| word == token)
                        .map(|i| 10 * (i + 2))
                })
        } else if first.is_ascii_digit() || ('０'..='９').contains(&first) {
            token.chars().try_fold(0usize, |n, c| {
                let digit = c.to_digit(10).unwrap_or_else(|| c as u32 - '０' as u32);
                n.checked_mul(10)?.checked_add(digit as usize)
            })
        } else {
            chinese_count(token)
        };
        if let Some(value) = value {
            if first.is_ascii_alphabetic() && value < 10 {
                if let Some((previous_start, previous_end, tens)) = result.last_mut() {
                    if text[*previous_start..*previous_end]
                        .starts_with(|c: char| c.is_ascii_alphabetic())
                        && matches!(*tens, 20 | 30 | 40 | 50 | 60 | 70 | 80 | 90)
                        && matches!(text[*previous_end..start].trim(), "" | "-")
                    {
                        *tens += value;
                        *previous_end = end;
                        continue;
                    }
                }
            }
            result.push((start, end, value));
        }
    }
    result
}

fn chinese_digit(c: char) -> Option<usize> {
    if c == '两' {
        Some(2)
    } else {
        "零一二三四五六七八九".chars().position(|d| d == c)
    }
}

fn chinese_count(token: &str) -> Option<usize> {
    let mut total = 0;
    let mut digit = None;
    let mut previous_unit = 10_000;
    for c in token.chars() {
        if let Some(value) = chinese_digit(c) {
            if digit.is_some_and(|n| n != 0) {
                return None;
            }
            digit = Some(value);
        } else {
            let unit = match c {
                '十' => 10,
                '百' => 100,
                '千' => 1000,
                _ => return None,
            };
            if unit >= previous_unit {
                return None;
            }
            total += digit.take().unwrap_or(1) * unit;
            previous_unit = unit;
        }
    }
    Some(total + digit.unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_amounts_keep_their_bounds() {
        for (question, min, max) in [
            ("帮我调研12篇肝癌相关文献", 12, Some(12)),
            ("找二十五篇", 25, Some(25)),
            ("找至少１５篇", 15, None),
            ("最多三篇论文", 0, Some(3)),
            ("请给五篇至八篇", 5, Some(8)),
            ("Review between five and ten papers", 5, Some(10)),
            (
                "Find at least 15 papers and at most 20 papers",
                15,
                Some(20),
            ),
            ("up to two studies", 0, Some(2)),
            ("at least twenty-five references", 25, None),
            (
                "Summarize results from 12 recent clinical studies",
                12,
                Some(12),
            ),
            ("find 15 peer-reviewed papers or more", 15, None),
            ("请调研2024年以后发表的12篇", 12, Some(12)),
            ("请调研12篇肝癌文献，并选读其中2篇摘要", 12, Some(12)),
            ("请调研至少十二篇文献，其中选两篇比较", 12, None),
            (
                "Find twelve papers and compare two of those papers",
                12,
                Some(12),
            ),
            (
                "Find 12 papers. Of those, read two papers in detail.",
                12,
                Some(12),
            ),
            (
                "Find at least 12 papers and read two of them, with at most 20 papers in total",
                12,
                Some(20),
            ),
        ] {
            assert_eq!(
                Coverage::from_question(question, false),
                Coverage {
                    min_sources: min,
                    max_sources: max,
                    min_pages: 1
                },
                "{question}"
            );
        }
    }

    #[test]
    fn scope_uses_the_request_not_its_identifiers() {
        for (question, pages) in [
            ("帮我调研一下肝癌相关文献", 2),
            ("a literature review of studies from 2020 to 2024", 2),
            ("看看第12篇", 1),
            ("Look up PMID: 212154", 1),
            ("调研 PMID：212154 的方法", 1),
            ("Literature review of 2020–2024 papers", 2),
            ("举例介绍这篇综述", 1),
            ("literature review: a few examples", 1),
            ("find 123 paperweights", 1),
        ] {
            assert_eq!(
                Coverage::from_question(question, false),
                Coverage {
                    min_sources: 0,
                    max_sources: None,
                    min_pages: pages
                },
                "{question}"
            );
        }
    }

    #[test]
    fn model_survey_intent_complements_wording_and_respects_explicit_scope() {
        let question = "Faire le point sur les travaux consacrés au sommeil.";
        assert_eq!(Coverage::from_question(question, false).min_pages, 1);
        assert_eq!(Coverage::from_question(question, true).min_pages, 2);

        for question in [
            "调研一下，只需几篇即可",
            "a few studies on sleep",
            "Look up PMID: 212154",
            "Read https://doi.org/10.1234/example",
            "看看第12篇",
            "Summarize this article",
            "Find at least fifteen research papers",
            "最多三篇论文",
        ] {
            assert_eq!(
                Coverage::from_question(question, true),
                Coverage::from_question(question, false),
                "{question}"
            );
        }
    }
}

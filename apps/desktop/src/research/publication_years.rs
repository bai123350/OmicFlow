use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PublicationYears {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) from: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) to: Option<u16>,
}

impl PublicationYears {
    pub(crate) fn is_restricted(&self) -> bool {
        self.from.is_some() || self.to.is_some()
    }

    pub(crate) fn validate(self) -> Result<Self, String> {
        if [self.from, self.to]
            .into_iter()
            .flatten()
            .any(|year| !(1000..=9999).contains(&year))
        {
            return Err("发表年份应使用四位年份。".into());
        }
        if matches!((self.from, self.to), (Some(from), Some(to)) if from > to) {
            return Err("发表年份的起始年应早于或等于截止年。".into());
        }
        Ok(self)
    }

    pub(crate) fn description(self) -> Option<String> {
        match (self.from, self.to) {
            (Some(from), Some(to)) if from == to => Some(format!("{from} 年")),
            (Some(from), Some(to)) => Some(format!("{from}–{to} 年")),
            (Some(from), None) => Some(format!("{from} 年起")),
            (None, Some(to)) => Some(format!("截至 {to} 年")),
            (None, None) => None,
        }
    }

    pub(crate) fn from_question(question: &str) -> Result<Self, String> {
        let text = question.to_ascii_lowercase();
        let tokens: Vec<_> = super::numbers::counts(&text)
            .into_iter()
            .filter(|&(start, end, value)| {
                let token = &text[start..end];
                let before = &text[..start];
                let after = &text[end..];
                (1000..=9999).contains(&value)
                    && token.chars().count() == 4
                    && token
                        .chars()
                        .all(|c| c.is_ascii_digit() || ('０'..='９').contains(&c))
                    && !before.ends_with(|c: char| c.is_ascii_alphanumeric())
                    && !after.starts_with(|c: char| c.is_ascii_alphabetic())
                    && !inside_quote(before)
            })
            .collect();
        let mut scope = Self::default();
        let mut tokens = tokens.into_iter().peekable();
        while let Some((start, end, year)) = tokens.next() {
            let before = text[..start].trim_end();
            if let Some(&(next_start, next_end, last)) = tokens.peek() {
                let between = without_year_unit(&text[end..next_start]).trim_end();
                let after = text[next_end..].trim_start();
                let english_frame = ends_with_word(before, &["from", "between", "published", "in"]);
                let range = matches!(between, "-" | "–" | "—" | "至" | "到")
                    || (between == "to" && english_frame)
                    || (between == "and" && ends_with_word(before, &["between"]))
                    || (between == ":"
                        && (after.starts_with("[dp]") || after.starts_with("[pdat]")));
                if range {
                    scope.intersect(Some(year as u16), Some(last as u16));
                    tokens.next();
                    continue;
                }
            }
            let after = text[end..].trim_start();
            let tail = without_year_unit(after);
            let year = year as u16;
            if (ends_with_word(before, &["after"]) && !ends_with_word(before, &["on or after"]))
                || tail.starts_with("之后")
            {
                scope.intersect(Some(year + 1), None);
            } else if (ends_with_word(before, &["before"])
                && !ends_with_word(before, &["on or before"]))
                || tail.starts_with("之前")
            {
                scope.intersect(None, Some(year - 1));
            } else if ends_with_word(before, &["since", "on or after"])
                || ["自", "始于", "自从"]
                    .iter()
                    .any(|word| before.ends_with(word))
                || ["以来", "起", "及以后", "及之后", "以后"]
                    .iter()
                    .any(|word| tail.starts_with(word))
            {
                scope.intersect(Some(year), None);
            } else if ends_with_word(before, &["through", "until", "up to", "on or before"])
                || ["截至", "最迟到"].iter().any(|word| before.ends_with(word))
                || ["及以前", "及之前", "以前"]
                    .iter()
                    .any(|word| tail.starts_with(word))
            {
                scope.intersect(None, Some(year));
            } else if ends_with_word(before, &["published in", "published during"])
                || (after.starts_with('年')
                    && (["发表", "发布", "出版"]
                        .iter()
                        .any(|word| tail.starts_with(word))
                        || (tail.starts_with('的')
                            && ["论文", "文献", "研究"]
                                .iter()
                                .any(|word| tail.contains(word)))))
                || after.starts_with("[dp]")
                || after.starts_with("[pdat]")
            {
                scope.intersect(Some(year), Some(year));
            }
        }
        scope.validate()
    }

    fn intersect(&mut self, from: Option<u16>, to: Option<u16>) {
        self.from = self.from.max(from);
        if let Some(to) = to {
            self.to = Some(self.to.map_or(to, |old| old.min(to)));
        }
    }
}

fn without_year_unit(text: &str) -> &str {
    let text = text.trim_start();
    text.strip_prefix('年').unwrap_or(text).trim_start()
}

fn ends_with_word(text: &str, words: &[&str]) -> bool {
    words.iter().any(|word| {
        text.strip_suffix(word)
            .is_some_and(|before| !before.ends_with(|c: char| c.is_ascii_alphanumeric()))
    })
}

fn inside_quote(before: &str) -> bool {
    let mut close = None;
    for ch in before.chars() {
        if let Some(expected) = close {
            if ch == expected {
                close = None;
            }
        } else {
            close = match ch {
                '"' => Some('"'),
                '“' => Some('”'),
                '‘' => Some('’'),
                '「' => Some('」'),
                '《' => Some('》'),
                _ => None,
            };
        }
    }
    close.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_ranges_and_publication_anchors_without_treating_counts_as_dates() {
        for (text, from, to) in [
            ("只查2024年至2025年的黑色素瘤研究", Some(2024), Some(2025)),
            ("找 ２０２４–２０２５ 年的论文", Some(2024), Some(2025)),
            (
                "find papers published between 2020 and 2023",
                Some(2020),
                Some(2023),
            ),
            (
                "查2020年以来发表的12篇论文，截至2024年",
                Some(2020),
                Some(2024),
            ),
            ("查2024年发表的肺癌研究", Some(2024), Some(2024)),
            ("search papers published in 2024", Some(2024), Some(2024)),
            ("papers published after 2023", Some(2024), None),
            ("papers published before 2025", None, Some(2024)),
            ("papers published on or after 2023", Some(2023), None),
            ("papers published on or before 2025", None, Some(2025)),
            ("melanoma 2024:2025[dp]", Some(2024), Some(2025)),
            ("查两篇论文并追踪 2024 号病例", None, None),
            ("检索2024篇黑色素瘤论著", None, None),
            ("查找“2024年的诊断进展”一文", None, None),
            ("查询 PMID 2024", None, None),
        ] {
            assert_eq!(
                PublicationYears::from_question(text),
                Ok(PublicationYears { from, to }),
                "{text}"
            );
        }
        assert!(PublicationYears::from_question("查2025年到2024年的论文").is_err());
        assert!(PublicationYears::from_question("查2025年以来的论文，截至2024年").is_err());
    }
}

use chrono::{Datelike, Days, Local, Months, NaiveDate};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PublicationYears {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) from: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) to: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) from_date: Option<NaiveDate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) to_date: Option<NaiveDate>,
}

pub(crate) fn local_today() -> NaiveDate {
    #[cfg(test)]
    if let Ok(today) = TODAY_FIXTURE.try_with(|today| *today) {
        return today;
    }
    Local::now().date_naive()
}

#[cfg(test)]
tokio::task_local! {
    pub(crate) static TODAY_FIXTURE: NaiveDate;
}

impl PublicationYears {
    pub(crate) fn is_restricted(&self) -> bool {
        self.from.is_some() || self.to.is_some() || self.has_precise_dates()
    }

    pub(crate) fn has_precise_dates(&self) -> bool {
        self.from_date.is_some() || self.to_date.is_some()
    }

    pub(crate) fn label(&self) -> &'static str {
        if self.has_precise_dates() {
            "发表日期"
        } else {
            "发表年份"
        }
    }

    pub(crate) fn date_bounds(self) -> (Option<NaiveDate>, Option<NaiveDate>) {
        let first = self
            .from
            .and_then(|year| NaiveDate::from_ymd_opt(i32::from(year), 1, 1));
        let last = self
            .to
            .and_then(|year| NaiveDate::from_ymd_opt(i32::from(year), 12, 31));
        let upper = last.into_iter().chain(self.to_date).min();
        (first.max(self.from_date), upper)
    }

    pub(crate) fn validate(self) -> Result<Self, String> {
        if [self.from, self.to]
            .into_iter()
            .flatten()
            .any(|year| !(1000..=9999).contains(&year))
        {
            return Err("发表年份应使用四位年份。".into());
        }
        if [self.from_date, self.to_date]
            .into_iter()
            .flatten()
            .any(|date| !(1000..=9999).contains(&date.year()))
        {
            return Err("发表日期应在 1000–9999 年之间。".into());
        }
        if matches!(self.date_bounds(), (Some(from), Some(to)) if from > to) {
            let message = if self.has_precise_dates() {
                "发表范围的起始日期应早于或等于截止日期。"
            } else {
                "发表年份的起始年应早于或等于截止年。"
            };
            return Err(message.into());
        }
        Ok(self)
    }

    pub(crate) fn description(self) -> Option<String> {
        if self.has_precise_dates() {
            return match self.date_bounds() {
                (Some(from), Some(to)) if from == to => Some(from.to_string()),
                (Some(from), Some(to)) => Some(format!("{from} 至 {to}")),
                (Some(from), None) => Some(format!("{from} 起")),
                (None, Some(to)) => Some(format!("截至 {to}")),
                (None, None) => None,
            };
        }
        match (self.from, self.to) {
            (Some(from), Some(to)) if from == to => Some(format!("{from} 年")),
            (Some(from), Some(to)) => Some(format!("{from}–{to} 年")),
            (Some(from), None) => Some(format!("{from} 年起")),
            (None, Some(to)) => Some(format!("截至 {to} 年")),
            (None, None) => None,
        }
    }

    pub(crate) fn from_question_on(question: &str, today: NaiveDate) -> Result<Self, String> {
        let text = question.to_ascii_lowercase();
        let numbers = super::numbers::counts(&text);
        let tokens = numbers.iter().copied().filter(|&(start, end, value)| {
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
        });
        let mut scope = Self::default();
        for &(start, end, count) in &numbers {
            if inside_quote(&text[..start]) {
                continue;
            }
            if let Some(period) = relative_period(&text[..start], &text[end..]) {
                let first = period.starting_on(today, count)?;
                scope.from_date = scope.from_date.max(Some(first));
                scope.to_date = Some(today);
            }
        }
        let mut tokens = tokens.peekable();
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

enum RelativePeriod {
    Years,
    Months,
    Days(u64),
}

impl RelativePeriod {
    fn starting_on(self, today: NaiveDate, count: usize) -> Result<NaiveDate, String> {
        let count = u32::try_from(count)
            .ok()
            .filter(|&count| count > 0)
            .ok_or("相对发表日期需要正整数时间范围。")?;
        match self {
            Self::Years => count
                .checked_mul(12)
                .and_then(|months| today.checked_sub_months(Months::new(months))),
            Self::Months => today.checked_sub_months(Months::new(count)),
            Self::Days(unit) => today.checked_sub_days(Days::new(u64::from(count) * unit)),
        }
        .ok_or_else(|| "相对发表日期超出可用范围。".into())
    }
}

fn relative_period(before: &str, after: &str) -> Option<RelativePeriod> {
    let before = before.trim_end();
    let after = after.trim_start();
    if let Some(prefix) = ["最近", "过去", "近"]
        .iter()
        .find_map(|word| before.strip_suffix(word))
    {
        if ["随访", "观察", "术后", "治疗后"]
            .iter()
            .any(|word| prefix.trim_end().ends_with(word))
        {
            return None;
        }
        let (period, rest) = [
            ("年", RelativePeriod::Years),
            ("个月", RelativePeriod::Months),
            ("月", RelativePeriod::Months),
            ("个星期", RelativePeriod::Days(7)),
            ("星期", RelativePeriod::Days(7)),
            ("周", RelativePeriod::Days(7)),
            ("天", RelativePeriod::Days(1)),
            ("日", RelativePeriod::Days(1)),
        ]
        .into_iter()
        .find_map(|(unit, period)| after.strip_prefix(unit).map(|rest| (period, rest)))?;
        let rest = rest.trim_start();
        let rest = rest.strip_prefix('的').unwrap_or(rest).trim_start();
        return (!["随访", "观察", "疗程"]
            .iter()
            .any(|word| rest.starts_with(word)))
        .then_some(period);
    }
    if ends_with_word(before, &["last", "past"]) {
        return match after.split(|c: char| !c.is_ascii_alphabetic()).next()? {
            "year" | "years" => Some(RelativePeriod::Years),
            "month" | "months" => Some(RelativePeriod::Months),
            "week" | "weeks" => Some(RelativePeriod::Days(7)),
            "day" | "days" => Some(RelativePeriod::Days(1)),
            _ => None,
        };
    }
    None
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
        let today = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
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
                PublicationYears::from_question_on(text, today),
                Ok(PublicationYears {
                    from,
                    to,
                    ..PublicationYears::default()
                }),
                "{text}"
            );
        }
        assert!(PublicationYears::from_question_on("查2025年到2024年的论文", today).is_err());
        assert!(
            PublicationYears::from_question_on("查2025年以来的论文，截至2024年", today).is_err()
        );
    }

    #[test]
    fn anchors_relative_periods_to_real_calendar_days_and_intersects_explicit_years() {
        let today = NaiveDate::from_ymd_opt(2024, 2, 29).unwrap();
        for (text, first, last) in [
            ("查近三年的黑色素瘤文献", "2021-02-28", "2024-02-29"),
            ("查过去 2 个月的论文", "2023-12-29", "2024-02-29"),
            ("查近 2 周的文献", "2024-02-15", "2024-02-29"),
            (
                "find melanoma papers from the last seven days",
                "2024-02-22",
                "2024-02-29",
            ),
            ("查最近3年的论文，截至2023年", "2021-02-28", "2023-12-31"),
        ] {
            let scope = PublicationYears::from_question_on(text, today).unwrap();
            let (from, to) = scope.date_bounds();
            assert_eq!(from.unwrap().to_string(), first, "{text}");
            assert_eq!(to.unwrap().to_string(), last, "{text}");
        }
        for text in [
            "查找《过去三年的临床随访》一文",
            "调研随访近三年的黑色素瘤研究",
            "查有近三年随访资料的研究",
        ] {
            assert!(!PublicationYears::from_question_on(text, today)
                .unwrap()
                .is_restricted());
        }
        assert!(PublicationYears::from_question_on("近零年的论文", today).is_err());
        assert!(PublicationYears::from_question_on("近3年的论文，截至2020年", today).is_err());
    }
}

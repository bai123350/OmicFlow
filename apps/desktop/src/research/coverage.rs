use crate::research::numbers::counts;
pub(crate) use kagent_core::agent::research_loop::coverage::Coverage;

pub(super) const FIRST_PAGE_CONTROLS: &[&str] = &[
    "只查一页",
    "只查第一页",
    "只看第一页",
    "只检索一页",
    "仅看第一页",
    "只取第一页",
    "first page only",
    "only the first page",
];
pub(crate) fn first_page_only(question: &str) -> bool {
    let text = question.to_lowercase();
    FIRST_PAGE_CONTROLS.iter().any(|phrase| {
        text.match_indices(phrase)
            .any(|(start, _)| !negates_limit(&text[..start]))
    })
}

fn negates_limit(prefix: &str) -> bool {
    ends_with(
        prefix.trim_end(),
        &[
            "不",
            "不要",
            "别",
            "不能",
            "无需",
            "不必",
            "并非",
            "不限于",
            "not",
            "don't",
            "don’t",
            "cannot",
            "instead of",
            "without",
        ],
    )
}

type Mention = (usize, usize, &'static str);

fn source_mentions(text: &str) -> Vec<Mention> {
    let names = [("pubmed", "PubMed"), ("wisp-study", "WispStudy")]
        .into_iter()
        .chain(super::sources::all().map(|s| (s.id, s.title)));
    let mut mentions = Vec::new();
    for (id, title) in names {
        for name in [id.to_owned(), title.to_ascii_lowercase()] {
            for (start, _) in text.match_indices(&name) {
                let end = start + name.len();
                let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
                if id == "pubmed"
                    && text[end..]
                        .strip_prefix(" central")
                        .is_some_and(|rest| !rest.starts_with(word))
                {
                    continue;
                }
                if !text[..start].ends_with(word) && !text[end..].starts_with(word) {
                    mentions.push((start, end, id));
                }
            }
        }
    }
    mentions.sort_unstable();
    mentions.dedup();
    mentions
}

pub(crate) fn named_sources(question: &str) -> impl Iterator<Item = &'static str> {
    source_mentions(&question.to_ascii_lowercase())
        .into_iter()
        .map(|(_, _, id)| id)
}

pub(crate) fn requested_source_pair(question: &str) -> Option<[&'static str; 2]> {
    search_pair(question).map(|pair| pair.indexes)
}

pub(crate) fn allows_openalex_citations(question: &str) -> bool {
    let lower = question.to_ascii_lowercase();
    let mentions = source_mentions(&lower);
    if source_groups(&lower, &mentions)
        .any(|group| group.iter().any(|m| m.2 == "openalex") && excluded(&lower[..group[0].0]))
    {
        return false;
    }
    if let Some(pair) = search_pair(question) {
        return !pair.exclusive || pair.indexes.contains(&"openalex");
    }
    only_source(question).is_none_or(|source| source == "openalex")
}

struct SearchPair {
    indexes: [&'static str; 2],
    exclusive: bool,
}

/// Match a pair listed together as search sources. Restrict the surrounding
/// clause to affirmative search language so exclusions and alternatives stay
/// with the routing model.
fn search_pair(question: &str) -> Option<SearchPair> {
    let (ids, exclusive) = search_list(question)?;
    Some(SearchPair {
        indexes: ids.try_into().ok()?,
        exclusive,
    })
}

// Keep each list together, including an Oxford comma. A subsequent mention in
// a citation request must not erase the scope of an earlier search instruction.
fn source_groups<'a>(
    text: &'a str,
    mentions: &'a [Mention],
) -> impl Iterator<Item = &'a [Mention]> {
    mentions.chunk_by(move |a, b| {
        text.get(a.1..b.0).is_some_and(|gap| {
            matches!(
                gap.trim(),
                "和" | "与" | "及" | "以及" | "、" | "，" | "," | "and" | ", and" | "&" | "+"
            )
        })
    })
}

fn excluded(prefix: &str) -> bool {
    let prefix = prefix.trim_end();
    if ends_with(
        prefix,
        &[
            "不要排除",
            "不排除",
            "not exclude",
            "don't exclude",
            "not excluding",
        ],
    ) {
        return false;
    }
    let predicate = [
        "使用",
        "检索",
        "搜索",
        "查询",
        "查",
        "用",
        "从",
        "在",
        "use",
        "search",
        "search in",
        "search across",
        "query",
    ]
    .iter()
    .find_map(|verb| prefix.strip_suffix(verb))
    .unwrap_or(prefix)
    .trim_end();
    let instruction = predicate
        .rsplit(['，', ',', '。', '；', ';', '\n'])
        .next()
        .unwrap_or("")
        .trim();
    prefix.ends_with("禁用")
        || matches!(instruction, "别" | "请别" | "也别" | "还是别")
        || ends_with(
            predicate,
            &[
                "不",
                "不要",
                "不能",
                "禁止",
                "排除",
                "不含",
                "不包括",
                "without",
                "exclude",
                "excluding",
                "not",
                "no",
                "don't",
                "don’t",
                "skip",
                "avoid",
            ],
        )
}

/// Combine affirmative lists only. Negative scopes, alternatives and mere
/// comparisons do not add a database to the requested search.
pub(crate) fn search_list(question: &str) -> Option<(Vec<&'static str>, bool)> {
    let text = question.to_ascii_lowercase();
    let mentions = source_mentions(&text);
    let mut excluded_ids = Vec::new();
    let mut ids = Vec::new();
    let mut exclusive = false;
    for group in source_groups(&text, &mentions) {
        if excluded(&text[..group[0].0]) {
            excluded_ids.extend(group.iter().map(|m| m.2));
        } else if group.len() >= 2 {
            if let Some(restricted) = search_clause(&text, group) {
                exclusive |= restricted;
                for &(_, _, id) in group {
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            }
        }
    }
    ids.retain(|id| !excluded_ids.contains(id));
    (ids.len() >= 2).then_some((ids, exclusive))
}

fn search_clause(text: &str, mentions: &[Mention]) -> Option<bool> {
    let start = mentions.first()?.0;
    let end = mentions.last()?.1;
    let mut lead = text[..start]
        .rsplit(['，', ',', '。', '；', ';', '：', ':', '\n'])
        .next()?
        .trim();
    for modifier in ["请", "帮我", "please ", "分别", "同时"] {
        lead = lead.strip_prefix(modifier).unwrap_or(lead).trim_start();
    }
    let restricted = lead
        .strip_prefix(['只', '仅'])
        .or_else(|| lead.strip_prefix("only "));
    let lead = restricted.unwrap_or(lead).trim_start();
    let only = lead.strip_suffix(" only");
    let lead = lead.strip_suffix(" both").or(only).unwrap_or(lead);
    let tail = text[end..]
        .trim_start()
        .split(['，', ',', '。', '；', ';', '\n'])
        .next()
        .unwrap_or_default()
        .trim_end();
    let search = tail.strip_prefix(['中', '上']).unwrap_or(tail).trim_start();
    let search = search.strip_prefix("分别").unwrap_or(search).trim_start();
    let search_follows = ["检索", "查", "搜索", "找", "调研"]
        .iter()
        .any(|verb| search.starts_with(verb));
    let end_of_clause = tail.trim_end_matches(['。', '.', '！', '!']).trim_end();
    let complete = end_of_clause.is_empty() || end_of_clause == "only";
    if ["任选", "任意一个", "其中一个", "either "]
        .iter()
        .any(|s| tail.contains(s))
    {
        return None;
    }
    let positive = match lead {
        "" | "从" | "在" | "用" | "使用" | "限" | "限于" => {
            search_follows || (!lead.is_empty() && complete)
        }
        "查" | "查询" | "检索" | "搜索" | "search" | "search in" | "search across" | "query"
        | "use" => {
            complete
                || search_follows
                || ["for ", "to search ", "to find ", "中的", "的"]
                    .iter()
                    .any(|rest| tail.starts_with(rest))
        }
        _ => false,
    };
    positive.then_some(
        restricted.is_some()
            || only.is_some()
            || end_of_clause == "only"
            || matches!(lead, "限" | "限于"),
    )
}

pub(crate) fn requested_page_cap(question: &str) -> Option<u32> {
    if first_page_only(question) {
        return Some(1);
    }
    let q = question.to_ascii_lowercase();
    counts(&q)
        .into_iter()
        .filter_map(|(start, end, n)| {
            let before = q[..start].trim_end();
            let after = q[end..].trim_start();
            if !(after.starts_with('页') || after.starts_with("page")) {
                return None;
            }
            let prefix = [
                "最多",
                "上限",
                "上限为",
                "不超过",
                "不要超过",
                "只查",
                "只检索",
                "限",
                "至多",
                "预算",
                "预算为",
                "up to",
                "at most",
                "no more than",
                "limit of",
            ]
            .iter()
            .find_map(|cue| before.strip_suffix(cue))?;
            if n == 0 || negates_limit(prefix) || rejects_count_limit(before) {
                return None;
            }
            u32::try_from(n).ok()
        })
        .min()
}

/// Recognise an explicitly exclusive database. A bare database name is a
/// routing hint, and a list of databases is not an exclusive single source.
pub(crate) fn only_source(question: &str) -> Option<&'static str> {
    let text = question.to_ascii_lowercase();
    let mentions = source_mentions(&text);
    let joined = |between: &str| {
        matches!(
            between.trim(),
            "和" | "及"
                | "与"
                | "或"
                | "以及"
                | "、"
                | "，"
                | ","
                | "/"
                | "&"
                | "+"
                | "and"
                | "or"
                | "and/or"
        )
    };
    let mut required = None;
    for (position, &(start, end, id)) in mentions.iter().enumerate() {
        let before = text[..start].trim_end();
        let after = &text[end..];
        let cues = [
            "仅限于",
            "仅限",
            "只限于",
            "只使用",
            "仅使用",
            "只用",
            "仅用",
            "只在",
            "仅在",
            "只查",
            "仅查",
            "只从",
            "仅从",
            "只搜索",
            "仅搜索",
            "只检索",
            "仅检索",
            "只查询",
            "仅查询",
            "only use",
            "only search",
            "only query",
            "only in",
            "only from",
            "search only",
            "use only",
            "using only",
            "search exclusively in",
            "exclusively in",
            "exclusive to",
            "limited to",
            "restricted to",
            "limit the search to",
            "only",
            "exclusively",
        ];
        let prefix = cues
            .iter()
            .find(|cue| ends_with(before, &[cue]))
            .map(|cue| before[..before.len() - cue.len()].trim_end());
        let after_only = after
            .strip_prefix(' ')
            .and_then(|rest| rest.trim_start().strip_prefix("only"))
            .is_some_and(|rest| {
                rest.is_empty() || rest.starts_with(|c: char| !c.is_ascii_alphanumeric())
            });
        let predicate = if let Some(prefix) = prefix {
            prefix
        } else if after_only {
            ["search", "use", "using", "query"]
                .iter()
                .find_map(|verb| before.strip_suffix(verb))
                .unwrap_or(before)
                .trim_end()
        } else {
            continue;
        };
        if ends_with(
            predicate,
            &[
                "不",
                "别",
                "不要",
                "不能",
                "并非",
                "不是",
                "无需",
                "不必",
                "not",
                "don't",
                "don’t",
                "never",
                "without",
                "instead of",
            ],
        ) {
            continue;
        }
        if position > 0
            && text
                .get(mentions[position - 1].1..start)
                .is_some_and(joined)
            || mentions
                .get(position + 1)
                .is_some_and(|next| text.get(end..next.0).is_some_and(joined))
            || required.is_some_and(|previous| previous != id)
        {
            return None;
        }
        required = Some(id);
    }
    required
}

pub(crate) fn from_question(question: &str, survey: bool) -> Coverage {
    let text = question.to_lowercase();
    let mut coverage = Coverage::default();
    let amounts = counts(&text);
    let has_paper_amount = amounts.iter().any(|&(start, end, _)| {
        !text[..start].trim_end().ends_with('第')
            && paper_unit(&text[end..]).is_some()
            && !abstract_unit(&text[end..])
    });
    let mut amounts = amounts.into_iter().peekable();
    let mut specified = false;
    let mut rejected_limit = false;
    let mut ordinal_paper = false;
    while let Some((start, end, value)) = amounts.next() {
        let before = text[..start].trim_end();
        if has_paper_amount && abstract_unit(&text[end..]) {
            continue;
        }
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
        let mut range_end = None;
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
                amounts.next();
                range_end = Some(upper);
            }
        }
        if unit.is_none() && range_end.is_none() {
            continue;
        }
        if rejects_count_limit(before) {
            rejected_limit = true;
            continue;
        }
        let after = unit.unwrap_or("").trim_start();
        if let Some(upper) = range_end {
            coverage.min_sources = value;
            coverage.max_sources = Some(upper);
        } else if ends_with(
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
                "不要超过",
                "别超过",
                "不能超过",
                "不多于",
                "上限为",
                "at most",
                "up to",
                "no more than",
                "do not exceed",
                "don't exceed",
                "don’t exceed",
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
        "研究现状",
        "研究进展",
        "研究概况",
        "最新进展",
        "最新证据",
        "文献调查",
        "有哪些研究",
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
        "state of the research",
        "state of the evidence",
        "research landscape",
        "recent advances",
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
    let topic = text.trim_end_matches(['。', '？', '?', '.', ' ']);
    let related_papers = ["相关文献", "相关论文"]
        .iter()
        .any(|ending| topic.ends_with(ending));
    if !specified
        && !ordinal_paper
        && !specific_pmid
        && !specific_doi
        && !first_page_only(&text)
        && (survey || rejected_limit || broad.iter().any(|s| text.contains(s)) || related_papers)
        && !focused.iter().any(|s| text.contains(s))
    {
        let mut survey = Coverage::survey();
        if let Some(abstracts) = abstract_minimum(&text) {
            survey.min_sources = survey.min_sources.max(abstracts);
        }
        return survey;
    }
    if !specified {
        if let Some(abstracts) = abstract_minimum(&text) {
            coverage.min_sources = abstracts;
        }
    }
    coverage
}

pub(crate) fn abstract_minimum(question: &str) -> Option<usize> {
    let text = question.to_ascii_lowercase();
    const MINIMUM: &[&str] = &[
        "至少",
        "不低于",
        "不少于",
        "at least",
        "no fewer than",
        "a minimum of",
    ];
    counts(&text)
        .into_iter()
        .filter(|&(start, end, count)| {
            let before = text[..start].trim_end();
            let before = ["阅读", "选读", "核对", "读", "read", "inspect"]
                .iter()
                .find_map(|verb| before.strip_suffix(verb))
                .unwrap_or(before)
                .trim_end();
            count > 0 && ends_with(before, MINIMUM) && abstract_unit(&text[end..])
        })
        .map(|(_, _, count)| count)
        .max()
}

fn abstract_unit(text: &str) -> bool {
    let text = text.trim_start();
    if let Some(rest) = text.strip_prefix(['篇', '份', '条']) {
        let rest = rest.trim_start();
        let rest = ["相关", "可读", "完整", "论文的", "研究的", "文献的"]
            .iter()
            .find_map(|prefix| rest.strip_prefix(prefix))
            .unwrap_or(rest)
            .trim_start();
        return rest.starts_with("摘要");
    }
    let mut words = text.split(|c: char| !c.is_ascii_alphabetic());
    let kind = words.find(|word| {
        !matches!(
            *word,
            "" | "relevant" | "readable" | "study" | "paper" | "related"
        )
    });
    matches!(kind, Some("abstract" | "abstracts"))
}

// Match the negation attached to this quantity. A later affirmative count
// in the same request still sets the scope.
fn rejects_count_limit(before: &str) -> bool {
    let prefix = [
        "给我", "给出", "返回", "检索", "列出", "收录", "给", "找", "查", "列", "取", "看",
        "give me", "show me", "return", "list", "find",
    ]
    .iter()
    .find_map(|verb| before.strip_suffix(verb))
    .unwrap_or(before)
    .trim_end();
    let chinese_limit = ["仅仅", "只", "仅", "局限于", "限于", "限制在"]
        .iter()
        .find_map(|restriction| prefix.strip_suffix(restriction));
    if chinese_limit.is_some_and(|text| ends_with(text, &["不", "不要", "别", "不能"]))
        || ends_with(
            prefix,
            &[
                "not just",
                "not only",
                "don't just",
                "don’t just",
                "do not just",
            ],
        )
    {
        return true;
    }
    let Some(limit) = before.strip_suffix(" to") else {
        return false;
    };
    let predicate = [
        " the review",
        " the survey",
        " the search",
        " the results",
        " it",
    ]
    .iter()
    .find_map(|object| limit.strip_suffix(object))
    .unwrap_or(limit);
    ends_with(
        predicate,
        &[
            "don't limit",
            "don’t limit",
            "do not limit",
            "not limited",
            "don't restrict",
            "don’t restrict",
            "do not restrict",
            "not restricted",
        ],
    )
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
pub(super) fn paper_unit(s: &str) -> Option<&str> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_abstract_minimum_is_independent_of_the_requested_bibliography_size() {
        for (text, papers) in [
            (
                "请用 PubMed 检索8篇作物授粉文献。先读至少两篇相关摘要，再总结主要发现。",
                8,
            ),
            ("查 6 篇论文，至少阅读三篇论文的摘要。", 6),
            (
                "Find 7 papers and read at least three relevant abstracts.",
                7,
            ),
        ] {
            assert_eq!(
                from_question(text, true).max_sources,
                Some(papers),
                "{text}"
            );
        }
        assert_eq!(abstract_minimum("先读至少两篇相关摘要"), Some(2));
        assert_eq!(abstract_minimum("至少阅读三篇论文的摘要"), Some(3));
        assert_eq!(
            abstract_minimum("read at least three relevant abstracts"),
            Some(3)
        );
        assert_eq!(abstract_minimum("最多两篇摘要"), None);
        assert_eq!(from_question("请找5篇相关摘要", false).max_sources, Some(5));
        assert_eq!(
            from_question("read at least three relevant abstracts", false).min_sources,
            3
        );
    }

    #[test]
    fn other_database_mentions_include_exclusions_and_lists() {
        for (question, expected) in [
            ("调研肝癌，不用 Crossref", true),
            ("在 PubMed 与 OpenAlex 查肝癌", true),
            ("PubMed 上的肝癌研究进展", false),
            ("调研肝癌", false),
            ("Research the CrossrefAPI", false),
        ] {
            assert_eq!(
                named_sources(question).any(|id| id != "pubmed"),
                expected,
                "{question}"
            );
        }
    }

    #[test]
    fn requested_pages_and_search_lists_distinguish_explicit_limits_from_ordinary_counts() {
        assert_eq!(requested_page_cap("预算为四页，至少 8 篇"), Some(4));
        assert_eq!(requested_page_cap("search at most 3 pages"), Some(3));
        assert_eq!(requested_page_cap("至少 8 页，最多 3 篇"), None);
        assert_eq!(
            search_list("仅从 PubMed、Crossref 和 OpenAlex 检索论文")
                .unwrap()
                .0,
            ["pubmed", "crossref", "openalex"]
        );
        assert_eq!(
            search_list("Search PubMed, Crossref, and OpenAlex for reviews")
                .unwrap()
                .0,
            ["pubmed", "crossref", "openalex"]
        );
        assert_eq!(
            requested_source_pair("从 PubMed 和 Crossref 检索论文，不用 OpenAlex"),
            Some(["pubmed", "crossref"])
        );
        assert!(search_list("不要从 PubMed、Crossref 和 OpenAlex 检索").is_none());
    }

    #[test]
    fn negated_page_caps_do_not_reappear_during_numeric_parsing() {
        for question in [
            "不要只查一页",
            "这轮不限 4 页",
            "不能只检索三页",
            "not at most 4 pages",
            "not only the first page",
        ] {
            assert_eq!(requested_page_cap(question), None, "{question}");
        }
        assert_eq!(requested_page_cap("不要只查一页，最多 5 页"), Some(5));
        assert_eq!(requested_page_cap("不要超过四页"), Some(4));
        assert_eq!(requested_page_cap("不要超过五页，预算为 3 页"), Some(3));
    }

    #[test]
    fn later_mentions_do_not_erase_search_scope_or_override_exclusions() {
        for request in [
            "请检索 PubMed、Crossref 和 OpenAlex 的城市能源论文，最多 4 页",
            "请检索 PubMed、Crossref 和 OpenAlex 中的城市能源论文，再用 OpenAlex 追踪引文",
            "Search PubMed, Crossref, and OpenAlex for studies, then trace citations in OpenAlex",
        ] {
            assert_eq!(
                search_list(request).unwrap().0,
                ["pubmed", "crossref", "openalex"],
                "{request}"
            );
        }
        assert_eq!(
            requested_source_pair("从 PubMed、Crossref 和 OpenAlex 检索论文，排除 OpenAlex"),
            Some(["pubmed", "crossref"])
        );
        assert!(search_list("请检索 PubMed 和 OpenAlex 中的任意一个").is_none());
        assert!(search_list("请排除 PubMed、Crossref 和 OpenAlex，比较两种方法").is_none());
    }

    #[test]
    fn explicitly_requested_search_pair_preserves_the_named_order() {
        for request in [
            "请分别从 PubMed 和 OpenAlex 检索肝癌文献",
            "调研肝癌。只用 PubMed、OpenAlex 查题录",
            "请在 PubMed 和 OpenAlex 中分别检索肝癌论文",
            "请用 PubMed 和 OpenAlex 分别查相关文献",
            "Search both PubMed and OpenAlex for melanoma",
        ] {
            assert_eq!(
                requested_source_pair(request),
                Some(["pubmed", "openalex"]),
                "{request}"
            );
        }
        for request in [
            "请在 OpenAlex 与 PubMed 上查文献",
            "Please search OpenAlex and PubMed only.",
        ] {
            assert_eq!(requested_source_pair(request), Some(["openalex", "pubmed"]));
        }
        for request in [
            "从 PubMed 或 OpenAlex 检索",
            "不要从 PubMed 和 OpenAlex 检索",
            "在 PubMed 和 OpenAlex 中任选一个检索",
            "在 PubMed 检索，不用 OpenAlex",
            "Compare PubMed and OpenAlex",
            "Do not search PubMed and OpenAlex",
            "Use PubMed instead of OpenAlex",
            "Search PubMed, OpenAlex and Crossref for melanoma",
        ] {
            assert_eq!(requested_source_pair(request), None, "{request}");
        }
    }

    #[test]
    fn openalex_citations_respect_exclusive_sources_in_the_original_request() {
        for (question, allowed) in [
            ("只用 PubMed 和 Crossref 调研肝癌", false),
            ("仅限 PubMed 与 Crossref 检索论文", false),
            ("Please only search PubMed and Crossref for melanoma", false),
            (
                "原调研问题：Search PubMed and Crossref only.\n本轮继续。",
                false,
            ),
            ("从 PubMed 和 Crossref 检索肝癌", true),
            (
                "从 PubMed 和 Crossref 检索论文，不用 OpenAlex，比较 A 和 B，追踪引文",
                false,
            ),
            (
                "Search PubMed and Crossref for papers, excluding OpenAlex. Follow citations.",
                false,
            ),
            ("检索论文，不要使用 Crossref、OpenAlex 追踪引文", false),
            ("From PubMed, do not search in OpenAlex", false),
            ("从 PubMed 和 Crossref 检索论文，不要排除 OpenAlex", true),
            ("不要只用 PubMed 和 Crossref 检索肝癌", true),
            ("Do not only search PubMed and Crossref", true),
            ("仅用 OpenAlex 和 PubMed 调研肝癌", true),
            ("只查 PubMed", false),
        ] {
            assert_eq!(allows_openalex_citations(question), allowed, "{question}");
        }
    }

    #[test]
    fn exclusive_source_respects_negation_lists_and_whole_index_names() {
        for (question, expected) in [
            ("帮我调研肝癌，仅查 PubMed", Some("pubmed")),
            ("只用OpenAlex，不要用 PubMed", Some("openalex")),
            ("只在 WispStudy 查我的资料", Some("wisp-study")),
            ("Use PubMed only for these studies", Some("pubmed")),
            ("Search for studies only in PubMed", Some("pubmed")),
            (
                "Search only NASA NTRS for aircraft noise",
                Some("nasa-ntrs"),
            ),
            (
                "Search the topic using only Open Library.",
                Some("open-library"),
            ),
            ("在 PubMed 检索肝癌", None),
            ("不要只用 PubMed，也核对 OpenAlex", None),
            ("不仅查PubMed，也要查Crossref", None),
            ("Do not use only PubMed", None),
            ("Don't search PubMed only", None),
            ("You are not limited to Crossref.", None),
            ("只用PubMed、Crossref查肝癌", None),
            ("Search PubMed and Crossref only", None),
            ("Search only PubMedCentral for the topic", None),
            ("Search only PubMed Central for this topic", None),
        ] {
            assert_eq!(only_source(question), expected, "{question}");
        }
    }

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
                from_question(question, false),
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
    fn rejected_limits_do_not_override_real_targets() {
        for question in [
            "帮我调研肝癌相关文献，不要只给我5篇",
            "别只找五篇，要多翻几页",
            "Don't limit the review to 5 papers.",
            "调研肝癌，不要局限于五到八篇",
        ] {
            assert_eq!(
                from_question(question, false),
                Coverage::survey(),
                "{question}"
            );
        }
        for (question, minimum, maximum) in [
            ("不要只给5篇，要12篇", 12, 12),
            ("要12篇，不要只给5篇", 12, 12),
            ("调研肝癌，不要超过5篇", 0, 5),
            ("Do not exceed five papers", 0, 5),
            ("不要只找5篇，也不要超过12篇", 0, 12),
        ] {
            let coverage = from_question(question, true);
            assert_eq!(
                (coverage.min_sources, coverage.max_sources),
                (minimum, Some(maximum)),
                "{question}"
            );
        }
    }

    #[test]
    fn scope_uses_the_request_not_its_identifiers() {
        for (question, pages) in [
            ("帮我调研一下肝癌相关文献", 2),
            ("肝癌的研究进展如何？", 2),
            ("帮我检索肝癌相关文献", 2),
            ("肝癌的最新证据，只取第一页", 1),
            ("帮我调研肝癌相关文献，不要只看第一页", 2),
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
                from_question(question, false),
                Coverage {
                    min_sources: if pages > 1 {
                        Coverage::survey().min_sources
                    } else {
                        0
                    },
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
        assert_eq!(from_question(question, false).min_pages, 1);
        assert_eq!(from_question(question, true).min_pages, 2);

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
                from_question(question, true),
                from_question(question, false),
                "{question}"
            );
        }
    }
}

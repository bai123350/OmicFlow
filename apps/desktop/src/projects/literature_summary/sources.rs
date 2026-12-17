use crate::research::{pubmed, sources::citation_url};
use kagent_core::{
    agent::research_loop::ResearchToolStatus,
    chat::{Action, ChatTurn, Conversation},
};
use serde_json::Value;

pub(crate) struct SummarySource {
    pub id: usize,
    pub title: String,
    pub urls: Vec<String>,
    pub level: String,
    pub excerpt: Option<String>,
    pub details: String,
}

fn bound(value: &Value, project: Option<&str>, action: Action, nested: bool) -> bool {
    let Some(fields) = value.as_array() else {
        return false;
    };
    let same = |v: &Value| match v {
        Value::String(p) => project == Some(p.as_str()),
        Value::Null => project.is_none(),
        _ => false,
    };
    match fields.as_slice() {
        [base, tag, _] if tag == "continue_from" && !nested => base
            .as_str()
            .and_then(|s| serde_json::from_str(s).ok())
            .is_some_and(|v| bound(&v, project, action, true)),
        [tag, p, _, _] if tag == "automatic-research" => same(p),
        [tag, p, _, _, _] if tag == "literature-summary" => same(p),
        [tag, p] if tag == "pubmed" || tag == "crossref" => same(p),
        [p, _, _] if action == Action::LiteratureSearch => same(p),
        _ => false,
    }
}

pub(crate) fn belongs(chat: &Conversation, turn: &ChatTurn, project: Option<&str>) -> bool {
    let binding = turn
        .request_id
        .as_deref()
        .and_then(|id| chat.review_binding(id));
    if let Some(binding) = binding {
        return serde_json::from_str(binding)
            .ok()
            .is_some_and(|v| bound(&v, project, turn.action, false));
    }
    turn.research_tool
        .as_ref()
        .and_then(|t| t.pubmed_bibliography.as_ref())
        .is_some_and(|b| b.project.as_deref() == project)
}

pub(crate) fn sources_for_turn(
    chat: &Conversation,
    turn: &ChatTurn,
    project: Option<&str>,
) -> Option<Vec<SummarySource>> {
    if !belongs(chat, turn, project) || crate::models::contains_provider_key(&turn.answer) {
        return None;
    }
    parse(turn).map(|(_, rows)| rows)
}

fn wisp_locator(line: &str) -> bool {
    let Some(locator) = line.strip_prefix("WispStudy · ") else {
        return false;
    };
    let id = if let Some((id, page)) = locator.split_once(" · 第 ") {
        let Some(page) = page
            .strip_suffix(" 页")
            .and_then(|page| page.parse::<u32>().ok())
        else {
            return false;
        };
        if page == 0 {
            return false;
        }
        id
    } else {
        locator
    };
    (1..=100).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Repository landing pages can be replayed as links without treating them
/// as scholarly references in the literature summary or evidence package.
pub(crate) fn reference_sources(
    chat: &Conversation,
    turn: &ChatTurn,
    project: Option<&str>,
) -> Option<Vec<SummarySource>> {
    if !belongs(chat, turn, project) || crate::models::contains_provider_key(&turn.answer) {
        return None;
    }
    parse_records(turn).map(|(_, rows)| rows)
}

fn parse_records(turn: &ChatTurn) -> Option<(&str, Vec<SummarySource>)> {
    let tool = turn.research_tool.as_ref()?;
    if !turn.action.is_local_research()
        || turn.mode == "replay"
        || !matches!(
            tool.status,
            ResearchToolStatus::Succeeded | ResearchToolStatus::Failed
        )
        || tool.pubmed_read.is_some()
        || turn.answer.len() > 2 * 1024 * 1024
    {
        return None;
    }
    let numbered = if let Some((intro, records)) = turn.answer.rsplit_once("\n\n来源\n\n") {
        (intro, records, true)
    } else if let Some((intro, records)) = turn.answer.rsplit_once("\n\nCrossref 书目来源\n\n")
    {
        (intro, records, true)
    } else if turn.answer.starts_with("PubMed 文献检索 · ")
        || turn.answer.starts_with("Crossref 书目检索 · ")
    {
        let (intro, records) = turn.answer.split_once("\n\n")?;
        (
            intro,
            records
                .split_once("\n\n检索条件 · ")
                .map_or(records, |(body, _)| body),
            false,
        )
    } else {
        return None;
    };
    let (intro, records, bracketed) = numbered;
    let mut rows = Vec::new();
    for (index, block) in records.trim_end().split("\n\n").enumerate() {
        let id = index + 1;
        let mut lines = block.lines();
        let prefix = if bracketed {
            format!("[{id}] ")
        } else {
            format!("{id}. ")
        };
        let heading = lines.next()?.strip_prefix(&prefix)?;
        let (title, level) = heading
            .rsplit_once(" · ")
            .filter(|(_, level)| {
                turn.action == Action::Research
                    && bracketed
                    && matches!(
                        *level,
                        "摘要" | "全文节选" | "题录" | "题录（未收录摘要）" | "目录元数据"
                    )
            })
            .unwrap_or((heading, "题录"));
        let mut details = Vec::new();
        let mut urls = Vec::new();
        let mut excerpt = None;
        for line in lines {
            if let Some(raw) = line.strip_prefix("原文节选 · ") {
                if matches!(level, "摘要" | "全文节选") {
                    excerpt = Some(raw.to_owned());
                }
                continue;
            }
            let citation = if let Some((id, url)) = line
                .strip_prefix("PMID ")
                .and_then(|rest| rest.split_once(" · "))
            {
                if pubmed::id_from_url(url) != Some(id) {
                    return None;
                }
                Some(url)
            } else {
                None
            };
            let explicit = line
                .strip_prefix("DOI：")
                .or_else(|| line.strip_prefix("来源链接："))
                .or(citation);
            if let Some(url) = explicit {
                if !turn.source_urls.iter().any(|u| u == url)
                    || (line.starts_with("DOI：") && !url.starts_with("https://doi.org/10."))
                    || url.contains(['<', '>'])
                    || url.chars().any(char::is_whitespace)
                    || (pubmed::id_from_url(url).is_none() && citation_url(url).is_none())
                {
                    return None;
                }
                if !urls.iter().any(|u| u == url) {
                    urls.push(url.to_owned());
                }
            } else {
                details.push(line);
            }
        }
        let local_locator = tool
            .source_providers
            .iter()
            .any(|row| row.id == id && row.providers.iter().any(|p| p == "wisp-study"))
            && details.first().is_some_and(|line| wisp_locator(line));
        if (urls.is_empty() && !local_locator) || title.trim().is_empty() {
            return None;
        }
        rows.push(SummarySource {
            id,
            title: title.into(),
            level: level.into(),
            urls,
            details: details.join("\n"),
            excerpt,
        });
    }
    let complete = turn
        .source_urls
        .iter()
        .all(|url| rows.iter().any(|row| row.urls.contains(url)));
    (complete && !rows.is_empty()).then_some((intro, rows))
}

pub(super) fn parse(turn: &ChatTurn) -> Option<(&str, Vec<SummarySource>)> {
    let (intro, rows) = parse_records(turn)?;
    let tool = turn.research_tool.as_ref()?;
    // General dataset or workspace browsing can also produce numbered sources.
    // Only scholarly adapters or shared DOI / PubMed records qualify.
    let literature = tool.pubmed_bibliography.is_some()
        || turn.action == Action::LiteratureSearch
        || tool.source_providers.iter().any(|p| {
            p.providers.iter().any(|id| {
                matches!(
                    id.as_str(),
                    "pubmed"
                        | "crossref"
                        | "arxiv"
                        | "openalex"
                        | "doaj"
                        | "nasa-ntrs"
                        | "open-library"
                        | "wisp-study"
                )
            })
        })
        || rows.iter().all(|s| {
            s.urls
                .iter()
                .any(|u| pubmed::id_from_url(u).is_some() || u.starts_with("https://doi.org/"))
        });
    literature.then_some((intro, rows))
}

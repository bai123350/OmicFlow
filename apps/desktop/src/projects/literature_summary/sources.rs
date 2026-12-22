use crate::research::{
    citation_evidence, doi, pubmed,
    sources::{citation_seed_supported, citation_url, datasets},
};
use kagent_core::{
    agent::research_loop::{
        DatasetRecord, EvidenceLevel, ResearchToolActivity, ResearchToolStatus,
    },
    chat::{Action, ChatTurn, Conversation},
};
use serde_json::Value;
use std::collections::HashSet;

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
    let keys = crate::models::CredentialSnapshot::read();
    if !belongs(chat, turn, project) || keys.contains_key(&turn.answer) {
        return None;
    }
    let tool = reference_tool(turn)?;
    // Old conversations have no record array. A damaged or empty new array
    // must never be repaired by interpreting prose as a second bibliography.
    let Some((task, records)) = tool
        .dataset_search
        .as_ref()
        .and_then(|task| task.records.as_ref().map(|records| (task, records)))
    else {
        return parse_records(turn).map(|(_, rows)| rows);
    };
    if turn.action != Action::Research
        || tool.pubmed_bibliography.is_some()
        || records.is_empty()
        || records.len() != turn.source_urls.len()
        || records.len() != tool.source_providers.len()
    {
        return None;
    }
    let mut assigned = HashSet::new();
    for group in &task.groups {
        let mut unique = HashSet::new();
        for &id in &group.ids {
            if !(1..=records.len()).contains(&id) || !unique.insert(id) {
                return None;
            }
            assigned.insert(id);
        }
    }
    if assigned.len() != records.len() {
        return None;
    }
    // The evidence budget can retain only a prefix. Check every available
    // title against the same bounded projection used when saving the search.
    if let Some(evidence) = &tool.source_evidence {
        if evidence.project.as_deref() != project || evidence.sources.len() > records.len() {
            return None;
        }
        for (source, row) in evidence.sources.iter().zip(records) {
            if *source
                != citation_evidence::observed(
                    row.id,
                    &row.title,
                    EvidenceLevel::Bibliography,
                    None,
                )
            {
                return None;
            }
        }
    }
    let mut seen = HashSet::new();
    let mut result = Vec::with_capacity(records.len());
    for (index, row) in records.iter().enumerate() {
        let origin = &tool.source_providers[index];
        if row.id != index + 1
            || origin.id != row.id
            || turn.source_urls[index] != row.url
            || !seen.insert(&row.url)
            || row.title.trim().is_empty()
            || row.title.chars().count() > 500
            || row.title.chars().any(char::is_control)
            || row.locator.len() > 2200
            || row.locator.chars().any(char::is_control)
            || [&row.title, &row.locator, &row.url]
                .iter()
                .any(|s| keys.contains_key(s))
            || !origin.providers.iter().all(|id| {
                datasets::SOURCES.iter().any(|s| s.id == id)
                    && task.repository.as_ref().is_none_or(|p| p == id)
            })
            || !dataset_address(row, origin.providers.first()?)
        {
            return None;
        }
        result.push(SummarySource {
            id: row.id,
            title: row.title.clone(),
            urls: vec![row.url.clone()],
            level: "目录元数据".into(),
            excerpt: None,
            details: row.locator.clone(),
        });
    }
    Some(result)
}

fn dataset_address(row: &DatasetRecord, provider: &str) -> bool {
    // Use the stored provider ID, not a localized repository display name.
    let Some(id) = row.locator.split_whitespace().next_back() else {
        return false;
    };
    let Some(url) = citation_url(&row.url) else {
        return false;
    };
    if row.url.contains(['<', '>'])
        || row.url.chars().any(char::is_whitespace)
        || url.as_str() != row.url
    {
        return false;
    }
    if provider == "geo" {
        return datasets::geo::accession(&row.url) == Some(id);
    }
    if url.host_str() == Some("doi.org") {
        // A repository may identify its own record by number while the
        // public link is a DOI. Compare IDs only when both identify DOIs.
        return if id.starts_with("10.") {
            doi::resolver_url(id).is_some_and(|doi| doi == url)
        } else {
            citation_seed_supported(&row.url)
        };
    }
    if !id
        .parse::<u64>()
        .is_ok_and(|n| n > 0 && n.to_string() == id)
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    match (provider, url.host_str()) {
        ("zenodo", Some("zenodo.org")) => url.path() == format!("/records/{id}"),
        ("figshare", Some("figshare.com")) => {
            url.path().starts_with("/articles/") && url.path().rsplit('/').next() == Some(id)
        }
        _ => false,
    }
}

fn reference_tool(turn: &ChatTurn) -> Option<&ResearchToolActivity> {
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
    Some(tool)
}

fn parse_records(turn: &ChatTurn) -> Option<(&str, Vec<SummarySource>)> {
    let tool = reference_tool(turn)?;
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

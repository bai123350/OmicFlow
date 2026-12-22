//! One explicit public topic, three bounded kinds of lookup. No model, shell,
//! arbitrary URL, or search words taken from files and chat context.
mod local;
mod records;
#[cfg(test)]
mod tests;

use super::{
    extensions::ExtensionPreferences,
    pubmed,
    sources::{self, datasets, Record},
};
use crate::storage::chat::ChatStore;
use records::{Batch, Index};
use serde::Serialize;
use serde_json::{json, Value};
use std::{path::Path, time::Duration};
use tokio::time::{timeout, Instant};

const DEADLINE: u64 = 65;
const SOURCES: [(&str, &str); 11] = [
    ("primary", "pubmed"),
    ("counter", "crossref"),
    ("dataset", "datacite"),
    ("primary", "openalex"),
    ("counter", "pubmed"),
    ("dataset", "zenodo"),
    ("primary", "crossref"),
    ("counter", "openalex"),
    ("dataset", "figshare"),
    ("dataset", "dryad"),
    ("dataset", "geo"),
];

pub(crate) fn validate(question: &str) -> Result<(), String> {
    let q = question.trim();
    let lower = q.to_ascii_lowercase();
    if !sources::public_query(q)
        || q.chars().count() > 128
        || question.chars().any(char::is_control)
        || !q.chars().any(char::is_alphabetic)
        || !q
            .chars()
            .all(|ch| ch.is_alphanumeric() || " -+(),，'’（）？?".contains(ch))
        || [
            "密码",
            "密钥",
            "病历号",
            "身份号",
            "样本编号",
            "私有",
            "patient id",
            "sample id",
            "subject id",
            "api key",
            "password",
            "token ",
        ]
        .iter()
        .any(|k| lower.contains(k))
        || q.split(|ch: char| !ch.is_ascii_digit())
            .any(|s| s.len() >= 8)
    {
        return Err(
            "请只填写不超过 128 字的公开主题，勿包含文件、凭据、私人编号或多项指令。".into(),
        );
    }
    Ok(())
}

fn timestamp() -> String {
    chrono::Utc::now().to_rfc3339()
}

#[derive(Serialize)]
struct Search {
    lane: &'static str,
    database: &'static str,
    query: String,
    status: &'static str,
    reason: Option<String>,
    started: Option<String>,
    finished: Option<String>,
    page: u8,
    returned: usize,
    excluded_retracted: usize,
    omitted: usize,
    has_more: Option<bool>,
    total: Option<u64>,
}

fn plan(topic: &str, prefs: &ExtensionPreferences, max_pages: usize) -> Vec<Search> {
    let mut slots = max_pages;
    let mut actions = Vec::with_capacity(SOURCES.len());
    for (lane, database) in SOURCES {
        let query = match (lane, database) {
            ("counter", "pubmed") => format!(
                "({topic}) AND (\"no association\" OR \"null results\" OR \"failed to replicate\")"
            ),
            ("counter", "openalex") => format!("{topic} alternative explanation"),
            ("counter", _) => format!("{topic} replication null results"),
            _ => topic.to_owned(),
        };
        let (status, reason) = if !prefs.enabled(database) {
            ("disabled", Some("来源已关闭".to_owned()))
        } else if !sources::public_query(&query) {
            ("blocked", Some("展开后不符合公开查询限制".to_owned()))
        } else {
            ("ready", None)
        };
        actions.push(Search {
            lane,
            database,
            query,
            status,
            reason,
            started: None,
            finished: None,
            page: 1,
            returned: 0,
            excluded_retracted: 0,
            omitted: 0,
            has_more: None,
            total: None,
        });
    }
    // Reserve one page in each available lane first, even when the preferred
    // connector is disabled. Never let one failing index consume all attempts.
    for lane in ["primary", "counter", "dataset", "all"] {
        for action in &mut actions {
            if action.status != "ready" || (lane != "all" && action.lane != lane) {
                continue;
            }
            if slots == 0 {
                action.status = "budget";
                action.reason = Some("本次页数额度已用完，未查询".to_owned());
            } else {
                action.status = "pending";
                slots -= 1;
            }
            if lane != "all" {
                break;
            }
        }
    }
    actions
}

async fn fetch(s: &Search) -> Result<Batch, String> {
    if s.database == "pubmed" {
        let q = pubmed::Query::new(&s.query)?;
        if q.terms() != s.query {
            return Err("检索词与登记的查询不一致".to_owned());
        }
        // Keep only text returned in this metadata page. Do not issue extra
        // abstract requests, infer its stance or exceed the search budget.
        let mut pages = pubmed::SearchPages::new(q);
        pages.capture_abstracts();
        let result = pages.next(pubmed::PAGE_SIZE).await?;
        let abstracts = result
            .articles
            .iter()
            .filter_map(|a| {
                let raw = pages.cached_abstract(&a.id)?;
                if crate::models::contains_provider_key(raw) {
                    return None;
                }
                let text = pubmed::abstract_within_bytes(raw, 1400);
                let truncated = text.len() < raw.len() || text.contains(pubmed::ABSTRACT_GAP);
                Some((
                    a.id.clone(),
                    json!({"pmid":a.id,"text":text,"truncated":truncated}),
                ))
            })
            .collect();
        let records = result
            .articles
            .into_iter()
            .map(|a| {
                (
                    Record {
                        id: a.id,
                        title: a.title,
                        url: a.url,
                        identity_urls: a.doi_url.into_iter().collect(),
                        detail: None,
                    },
                    None,
                )
            })
            .collect();
        return Ok(Batch {
            records,
            abstracts,
            has_more: Some(result.has_more),
            total: Some(result.total),
            ..Default::default()
        });
    }
    if s.lane == "dataset" {
        let page = datasets::discover(s.database, &s.query).await?;
        return Ok(Batch {
            records: page
                .records
                .into_iter()
                .map(|(r, m)| (r, Some(m)))
                .collect(),
            omitted: page.omitted,
            ..Default::default()
        });
    }
    let source = sources::find(s.database).ok_or("未知来源")?;
    let page =
        sources::search_mounted_page_in_years(source, &s.query, 0, Default::default()).await?;
    Ok(Batch {
        records: page.records.into_iter().map(|r| (r, None)).collect(),
        total: page.total,
        has_more: Some(page.has_more),
        excluded_retracted: page.excluded_retracted,
        ..Default::default()
    })
}

async fn lookup(store: &ChatStore, s: &mut Search, until: Instant) -> Option<Batch> {
    if s.status != "pending" {
        return None;
    }
    if !ExtensionPreferences::load(store)
        .await
        .is_ok_and(|p| p.enabled(s.database))
        || !sources::public_query(&s.query)
    {
        s.status = "blocked";
        s.reason = Some("执行前无法确认来源权限或公开查询范围".into());
        return None;
    }
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() {
        s.status = "budget";
        s.reason = Some("已到检索截止时间，未查询".into());
        return None;
    }
    s.started = Some(timestamp());
    let response = timeout(left.min(Duration::from_secs(20)), fetch(s)).await;
    s.finished = Some(timestamp());
    match response {
        Ok(Ok(batch)) => {
            s.returned = batch.records.len();
            s.has_more = batch.has_more;
            s.total = batch.total;
            s.excluded_retracted = batch.excluded_retracted;
            s.omitted = batch.omitted;
            s.status = if s.returned == 0 { "empty" } else { "ok" };
            if s.returned == 0 {
                s.reason = Some("该页未取得可保留的题录".into());
            }
            Some(batch)
        }
        other => {
            s.status = "failed";
            // Do not echo remote errors containing response bodies or URLs.
            s.reason = Some(
                if other.is_err() {
                    "该页超时"
                } else {
                    "查询失败或响应未通过校验"
                }
                .into(),
            );
            None
        }
    }
}

pub(crate) async fn run(store: &ChatStore, project: &str, question: &str) -> Result<Value, String> {
    validate(question)?;
    let started = timestamp();
    let deadline = Instant::now() + Duration::from_secs(DEADLINE);
    let settings = store.agent_settings(Some(project)).await?.0;
    let pages = settings
        .max_search_pages
        .unwrap_or(10)
        .min(settings.max_iterations)
        .min(SOURCES.len() as u32) as usize;
    let prefs = ExtensionPreferences::load(store).await?;
    let q = pubmed::Query::new(question.trim().trim_end_matches(['?', '？']))?;
    let terms = q.terms();
    let mut searches = plan(terms, &prefs, pages);
    let mut index = Index::default();
    for (n, chunk) in searches.chunks_mut(3).enumerate() {
        let batches = match chunk {
            [a, b, c] => {
                let (a, b, c) = tokio::join!(
                    lookup(store, a, deadline),
                    lookup(store, b, deadline),
                    lookup(store, c, deadline)
                );
                vec![a, b, c]
            }
            [a, b] => {
                let (a, b) = tokio::join!(lookup(store, a, deadline), lookup(store, b, deadline));
                vec![a, b]
            }
            [a] => vec![lookup(store, a, deadline).await],
            _ => unreachable!(),
        };
        for (offset, (s, batch)) in chunk.iter().zip(batches).enumerate() {
            if let Some(batch) = batch {
                index.add(n * 3 + offset + 1, s, batch);
            }
        }
    }
    let folder = project.to_owned();
    let local = tauri::async_runtime::spawn_blocking(move || local::collect(Path::new(&folder)))
        .await
        .unwrap_or(Err("本地检查中断"));
    let (local, local_issue) = match local {
        Ok(rows) => (rows, None),
        Err(error) => (Vec::new(), Some(error)),
    };
    let finished = timestamp();
    let used = searches.iter().filter(|s| s.started.is_some()).count();
    let failed = searches.iter().filter(|s| s.status == "failed").count();
    let covered = searches
        .iter()
        .filter(|s| matches!(s.status, "ok" | "empty"))
        .count();
    let (papers, datasets) = index.resolve(local);
    let ready = datasets
        .iter()
        .filter(|d| d["eligibility"] == "exploratory")
        .count();
    let skipped = searches.len() - used;
    let mut summary = format!(
        "本次完成 {covered} 页检索，{failed} 页失败，{skipped} 页未查。\
         得到 {} 条候选文献、{} 条数据记录。{ready} 份本地数据通过两组比较的输入检查。\
         题录与反例检索命中均待核实，尚未形成独立验证。",
        papers.len(),
        datasets.len()
    );
    if let Some(issue) = local_issue {
        summary.push_str(issue);
    }
    Ok(json!({
        "question":question,"summary":summary,"terms":terms,
        "term_origin":if terms==q.original(){"user"}else{"local_dictionary"},
        "started":started,"finished":finished,
        "budget":{"max_pages":pages,"used_pages":used,"timeout_seconds":DEADLINE,"max_records_per_page":5},
        "searches":searches,"papers":papers,"datasets":datasets,"local_issue":local_issue,
        "duplicates":index.duplicates,"exclusions":index.exclusions,
        "status":if covered==0{"unavailable"}else if covered<searches.len() || local_issue.is_some(){"partial"}else{"completed"}
    }))
}

//! Built-in read-only scholarly MCP profiles. A profile only contacts its fixed public API.
mod citations;
pub(crate) mod datasets;
mod literature;
mod specialized;
mod stdio;

use super::publication_years::PublicationYears;
use chrono::{Datelike, Months, NaiveDate};
use kagent_core::agent::research::{self, LocalResearch};
use reqwest::{Client, RequestBuilder, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{borrow::Cow, time::Duration};

#[cfg(test)]
pub(crate) use citations::CITATION_FIXTURE_ENDPOINT;
#[cfg(test)]
tokio::task_local! {
    pub(crate) static SEARCH_PAGE_FIXTURE: fn(&str, &Value) -> Value;
    pub(crate) static ARXIV_FIXTURE_ENDPOINT: String;
}
pub(crate) use citations::{
    citation_seed_supported, CitationBatch, CitationCheckReason, CitationDirection,
    CitationNeighbors,
};
pub(crate) use literature::{claim_arxiv_search, ClaimArticle};
pub(crate) use stdio::{expand_mounted_citations_in_years, search_mounted_page_in_years, serve};

use tokio::{
    sync::{Mutex, MutexGuard},
    time::Instant,
};

async fn wait_for_slot(
    schedule: &'static Mutex<Option<Instant>>,
    interval: Duration,
) -> MutexGuard<'static, Option<Instant>> {
    let mut next = schedule.lock().await;
    if let Some(when) = *next {
        tokio::time::sleep_until(when).await;
    }
    *next = Some(Instant::now() + interval);
    next
}

const LIMIT: usize = 5;
const MAX_REPLY: usize = 1024 * 1024;

#[derive(Debug, Serialize)]
pub(crate) struct Source {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    pub id: String,
    pub title: String,
    pub url: String,
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub identity_urls: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct SearchPage {
    // In-process reading material only. It never crosses the MCP boundary.
    #[serde(skip)]
    pub arxiv_abstracts: std::collections::BTreeMap<String, String>,
    pub records: Vec<Record>,
    pub has_more: bool,
    pub total: Option<u64>,
    #[serde(default, skip_serializing_if = "no_retractions")]
    pub excluded_retracted: usize,
}

fn no_retractions(count: &usize) -> bool {
    *count == 0
}

impl SearchPage {
    fn from_batch(
        records: Vec<Record>,
        page_index: u32,
        raw_count: usize,
        total: Option<u64>,
    ) -> Self {
        let next = (u64::from(page_index) + 1) * LIMIT as u64;
        let has_more = total.map_or(raw_count >= LIMIT, |total| next < total);
        Self {
            arxiv_abstracts: Default::default(),
            records,
            has_more,
            total,
            excluded_retracted: 0,
        }
    }
}

pub(crate) fn all() -> impl Iterator<Item = &'static Source> {
    literature::SOURCES
        .iter()
        .chain(datasets::SOURCES)
        .chain(specialized::SOURCES)
}

pub(crate) fn find(id: &str) -> Option<&'static Source> {
    all().find(|source| source.id == id)
}

pub(crate) fn public_query(query: &str) -> bool {
    matches!(
        research::parse(&format!("检索文献：{query}")),
        Some(LocalResearch::LiteratureSearch(_))
    ) && !crate::models::contains_provider_key(query)
}

pub(crate) fn supports_paging(source: &Source) -> bool {
    literature::SOURCES
        .iter()
        .any(|entry| entry.id == source.id)
        || matches!(source.id, "doaj" | "nasa-ntrs" | "datacite")
}

fn validate_public_query(query: &str) -> Result<(), String> {
    if public_query(query) {
        Ok(())
    } else {
        Err("科研 MCP 只接受最多 256 个字符的公开检索词。".into())
    }
}

pub(crate) fn supports_publication_years(source: &Source) -> bool {
    matches!(source.id, "crossref" | "openalex")
}

fn validate_publication_years(source: &Source, years: PublicationYears) -> Result<(), String> {
    years.validate()?;
    if years.is_restricted() && !supports_publication_years(source) {
        return Err(format!("{} 未提供按发表年份筛选的检索。", source.title));
    }
    Ok(())
}

fn openalex_date_fields(fields: &str, years: PublicationYears) -> Cow<'_, str> {
    if years.has_precise_dates() {
        Cow::Owned(format!(
            "{fields},publication_date,publication_date_precision"
        ))
    } else {
        Cow::Borrowed(fields)
    }
}

fn within_publication_scope(years: PublicationYears, year: Option<u64>, row: &Value) -> bool {
    if !years.is_restricted() {
        return true;
    }
    if !years.has_precise_dates() {
        return year
            .filter(|year| (1000..=9999).contains(year))
            .is_some_and(|year| {
                years.from.is_none_or(|lower| year >= u64::from(lower))
                    && years.to.is_none_or(|upper| year <= u64::from(upper))
            });
    }
    let (lower, upper) = years.date_bounds();
    openalex_date_span(row).is_some_and(|(earliest, latest)| {
        lower.is_none_or(|date| earliest >= date) && upper.is_none_or(|date| latest <= date)
    })
}

fn openalex_date_span(row: &Value) -> Option<(NaiveDate, NaiveDate)> {
    let date = NaiveDate::parse_from_str(row["publication_date"].as_str()?, "%Y-%m-%d").ok()?;
    if !(1000..=9999).contains(&date.year())
        || row["publication_year"]
            .as_i64()
            .is_some_and(|year| year != i64::from(date.year()))
    {
        return None;
    }
    // OpenAlex fills incomplete dates with the first day of the month or year.
    // Include such a result only when its whole possible period is in scope.
    match row["publication_date_precision"].as_str()? {
        "day" => Some((date, date)),
        "month" => {
            let first = date.with_day(1)?;
            Some((first, first.checked_add_months(Months::new(1))?.pred_opt()?))
        }
        "year" => Some((
            NaiveDate::from_ymd_opt(date.year(), 1, 1)?,
            NaiveDate::from_ymd_opt(date.year(), 12, 31)?,
        )),
        _ => None,
    }
}

async fn lookup(
    source: &Source,
    query: &str,
    page_index: u32,
    papers_only: bool,
    years: PublicationYears,
) -> Result<SearchPage, String> {
    validate_publication_years(source, years)?;
    validate_public_query(query)?;
    if page_index > 0 && !supports_paging(source) {
        return Err("该科研来源未提供分页检索。".into());
    }
    let mut page = if literature::SOURCES
        .iter()
        .any(|entry| entry.id == source.id)
    {
        literature::search(source.id, query, page_index, papers_only, years).await?
    } else if datasets::SOURCES.iter().any(|entry| entry.id == source.id) {
        datasets::search(source.id, query, page_index).await?
    } else {
        specialized::search(source.id, query, page_index).await?
    };
    let mut ids = std::collections::HashSet::new();
    page.records.retain(|row| ids.insert(row.id.clone()));
    page.records.truncate(LIMIT);
    Ok(page)
}

pub(crate) fn client() -> Result<Client, String> {
    crate::network::research_client(crate::network::ClientProfile::ScholarlySource, || {
        Client::builder()
            .user_agent(concat!(
                "OmicFlow/",
                env!("CARGO_PKG_VERSION"),
                " (read-only scholarly search)"
            ))
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(20))
    })
}

async fn response(request: RequestBuilder) -> Result<Vec<u8>, String> {
    let preview = request
        .try_clone()
        .ok_or("检索请求无法核对。")?
        .build()
        .map_err(|_| "检索地址无效。")?;
    let ticket = super::cooldown::Ticket::begin(preview.url().as_str())?;
    let mut response = request
        .send()
        .await
        .map_err(|_| "科研数据服务连接失败或超时。")?;
    ticket.check(&response)?;
    if !response.status().is_success() {
        return Err(format!(
            "科研数据服务返回 HTTP {}。",
            response.status().as_u16()
        ));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "科研数据响应读取中断。")?
    {
        if chunk.len() > MAX_REPLY - bytes.len() {
            return Err("科研数据响应超过 1 MiB。".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub(crate) async fn json(request: RequestBuilder) -> Result<Value, String> {
    serde_json::from_slice(&response(request).await?).map_err(|_| "科研数据格式无效。".into())
}

async fn text(request: RequestBuilder) -> Result<String, String> {
    String::from_utf8(response(request).await?).map_err(|_| "科研数据编码无效。".into())
}

fn doi_url(value: &str) -> Option<String> {
    super::doi::resolver_url(value).map(|url| url.to_string())
}

pub(crate) fn citation_url(value: &str) -> Option<Url> {
    if value.len() > 2048 || value.chars().any(char::is_control) {
        return None;
    }
    let url = Url::parse(value).ok()?;
    if datasets::geo::accession(value).is_some() {
        return Some(url);
    }
    (url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && matches!(
            url.host_str(),
            Some(
                "doi.org"
                    | "arxiv.org"
                    | "openalex.org"
                    | "zenodo.org"
                    | "figshare.com"
                    | "doaj.org"
                    | "ntrs.nasa.gov"
                    | "www.loc.gov"
                    | "openlibrary.org"
            )
        )
        && url.path() != "/")
        .then_some(url)
}

fn clean(text: &str, max: usize) -> String {
    let doc = dom_query::Document::fragment(text);
    doc.select("script, style").remove();
    let plain = doc.text();
    plain.split_whitespace().collect::<Vec<_>>().join(" ").chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .take(max)
        .collect()
}

fn record(id: &str, title: &str, url: &str, detail: Option<&str>) -> Option<Record> {
    let url = citation_url(url)?;
    if id.is_empty() || id.len() > 2048 || id.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let title = clean(title, 500);
    if title.is_empty() {
        return None;
    }
    Some(Record {
        identity_urls: Vec::new(),
        id: id.into(),
        title,
        url: url.into(),
        detail: detail
            .map(|value| clean(value, 800))
            .filter(|value| !value.is_empty()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_catalog_has_distinct_mounts_and_rejects_unsafe_provenance() {
        let ids: std::collections::HashSet<_> = all().map(|source| source.id).collect();
        assert_eq!(ids.len(), all().count());
        assert_eq!(ids.len(), 12);
        assert!(all().all(|source| !source.title.is_empty() && !source.description.is_empty()));
        assert!(public_query("graph classification"));
        assert!(!public_query("C:\\private\\experiment"));
        assert!(record("2", "Paper <i>title</i>", "https://arxiv.org/abs/1", None).is_some());
        for url in [
            "https://localhost/a",
            "https://doi.org@localhost/a",
            "http://doi.org/10.1/a",
            "https://user@doi.org/10.1/a",
            "https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE123&redirect=example.org",
            "https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSM123",
            "https://www.ncbi.nlm.nih.gov.other.test/geo/query/acc.cgi?acc=GSE123",
            "file:///C:/private",
        ] {
            assert!(record("1", "Title", url, None).is_none(), "{url}");
        }
    }
}

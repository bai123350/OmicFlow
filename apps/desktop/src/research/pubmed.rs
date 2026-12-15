//! Read-only PubMed search and abstract retrieval through Anthropic's public MCP connector.
mod bibliography;
mod cursor;
mod query;
#[cfg(test)]
mod tests;
pub(crate) mod transport;

use super::publication_years::PublicationYears;
pub(crate) use bibliography::BibliographicMetadata;
pub(crate) use cursor::SearchCursor;
pub(crate) use query::{known_literature_request, valid_search_terms, Query};
use reqwest::Client;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use transport::{RequestError, Session};

pub(crate) const ENDPOINT: &str = "https://pubmed.mcp.claude.com/mcp";
#[cfg(test)]
tokio::task_local! {
    pub(crate) static FIXTURE_ENDPOINT: String;
}
pub(crate) const PAGE_SIZE: usize = 5;
const MAX_EXPLICIT_ABSTRACT: usize = 12_000;
const MAX_EVIDENCE_ABSTRACT: usize = 2_000;
// Normalization removes all source line breaks before we insert this marker.
pub(crate) const ABSTRACT_GAP: &str = "\n…（摘要中段已省略）…\n";

pub(crate) fn abstract_within_bytes(text: &str, max: usize) -> std::borrow::Cow<'_, str> {
    if text.len() <= max || max <= ABSTRACT_GAP.len() {
        return super::byte_prefix(text, max).into();
    }
    // An earlier character limit may already have omitted the middle.
    let (opening, closing) = text.split_once(ABSTRACT_GAP).unwrap_or((text, text));
    let budget = max - ABSTRACT_GAP.len();
    let opening = super::byte_prefix(opening, budget - closing.len().min(budget / 2));
    let mut start = closing.len().saturating_sub(budget - opening.len());
    while !closing.is_char_boundary(start) {
        start += 1;
    }
    format!("{opening}{ABSTRACT_GAP}{}", &closing[start..]).into()
}

pub(crate) fn followup_abstract(header: &str, text: &str) -> String {
    // A PubMed citation is bounded during ingestion. Its PMID and URLs stay intact.
    let available =
        kagent_core::agent::research::MAX_PAPER_MATERIAL_BYTES.saturating_sub(header.len());
    format!("{header}{}", abstract_within_bytes(text, available))
}

#[derive(Debug, Serialize)]
pub(crate) struct Evidence {
    pub id: String,
    pub title: String,
    pub text: Option<String>,
    pub url: String,
    pub doi_url: Option<String>,
    #[serde(skip_serializing_if = "BibliographicMetadata::is_empty")]
    pub bibliography: BibliographicMetadata,
}

impl Evidence {
    fn from_article(id: &str, article: Option<&Value>) -> Self {
        Self {
            id: id.into(),
            title: article
                .and_then(|a| a["title"].as_str())
                .map(|s| plain_text(s, 500))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| match article {
                    Some(_) => "PubMed 未提供题名".into(),
                    None => "PubMed 未能取得题录详情".into(),
                }),
            text: None,
            bibliography: article
                .map(BibliographicMetadata::from_article)
                .unwrap_or_default(),
            url: format!("https://pubmed.ncbi.nlm.nih.gov/{id}/"),
            doi_url: article
                .and_then(|a| a["identifiers"]["doi"].as_str())
                .and_then(super::doi::resolver_url)
                .map(|url| url.to_string()),
        }
    }

    fn display_citation(&self) -> String {
        let mut line = format!("{}\nPMID {} · {}", self.title, self.id, self.url);
        if !self.bibliography.is_empty() {
            line.push('\n');
            line.push_str(&self.bibliography.display());
        }
        if let Some(url) = &self.doi_url {
            line.push_str(&format!("\nDOI：{url}"));
        }
        line
    }

    fn abstract_header(&self, source: Option<usize>) -> String {
        let origin = source.map(|n| format!(" · 来源 [{n}]")).unwrap_or_default();
        format!("PubMed 文献摘要{origin}\n{}\n\n", self.display_citation())
    }

    pub(crate) fn display_abstract(&self, source: Option<usize>) -> String {
        let text = self
            .text
            .as_deref()
            .unwrap_or("PubMed 未收录该文献的摘要。");
        format!("{}{text}", self.abstract_header(source))
    }

    pub(crate) fn followup_material(&self, source: Option<usize>) -> Option<String> {
        self.text
            .as_deref()
            .map(|text| followup_abstract(&self.abstract_header(source), text))
    }

    pub(crate) fn source_urls(&self) -> impl Iterator<Item = String> + '_ {
        std::iter::once(self.url.clone()).chain(self.doi_url.iter().cloned())
    }
}

pub(crate) struct SearchResult {
    pub(crate) total: u64,
    pub(crate) articles: Vec<Evidence>,
    pub(crate) has_more: bool,
}

impl SearchResult {
    pub(crate) fn display(&self, query: &Query<'_>) -> String {
        if self.articles.is_empty() {
            return format!("PubMed 文献检索\n{}", query.empty_message());
        }
        let mut lines = vec![format!(
            "PubMed 文献检索 · 共 {} 条匹配，本次显示 {} 条",
            self.total,
            self.articles.len()
        )];
        for (index, article) in self.articles.iter().enumerate() {
            lines.push(format!("{}. {}", index + 1, article.display_citation()));
        }
        lines.join("\n\n")
    }
}

fn connection() -> Result<(Client, String), String> {
    #[cfg(test)]
    if let Ok(endpoint) = FIXTURE_ENDPOINT.try_with(Clone::clone) {
        let client = transport::client_builder()
            .no_proxy()
            .build()
            .map_err(|_| "无法初始化 PubMed MCP 连接。")?;
        return Ok((client, endpoint));
    }
    let client = crate::network::research_client(crate::network::ClientProfile::Pubmed, || {
        transport::client_builder().https_only(true)
    })?;
    Ok((client, ENDPOINT.into()))
}

pub(super) use kagent_core::agent::research_loop::valid_pmid;

pub(crate) fn id_from_url(url: &str) -> Option<&str> {
    let id = url.strip_prefix("https://pubmed.ncbi.nlm.nih.gov/")?;
    let id = id.strip_suffix('/').unwrap_or(id);
    valid_pmid(id).then_some(id)
}

pub(crate) async fn search(query: &Query<'_>) -> Result<SearchResult, String> {
    SearchPages::new(query.clone()).next(PAGE_SIZE).await
}

pub(crate) async fn abstract_by_pmid(pmid: &str) -> Result<Evidence, String> {
    article(pmid, Some(MAX_EXPLICIT_ABSTRACT)).await
}

pub(crate) async fn abstract_evidence(pmid: &str) -> Result<Evidence, String> {
    article(pmid, Some(MAX_EVIDENCE_ABSTRACT)).await
}

pub(crate) async fn bibliography_evidence(pmid: &str) -> Result<Evidence, String> {
    article(pmid, None).await
}

async fn article(pmid: &str, abstract_limit: Option<usize>) -> Result<Evidence, String> {
    let id = pmid.trim();
    if !valid_pmid(id) {
        return Err("PubMed 摘要需要有效的数字 PMID。".into());
    }
    let (client, endpoint) = connection()?;
    let mut session = Session::open(client, &endpoint).await?;
    let result = article_in(&mut session, id, abstract_limit).await;
    session.close().await;
    result
}

pub(crate) struct SearchPages<'a> {
    query: Query<'a>,
    publication_years: PublicationYears,
    offset: u64,
    seen: HashSet<String>,
    finished: bool,
    // Keep abstracts returned with metadata separate from the bibliography.
    // The review step or synthesis window can select them as evidence.
    abstracts: Option<HashMap<String, Option<String>>>,
    selectable_abstracts: bool,
}

impl<'a> SearchPages<'a> {
    pub(crate) fn new(query: Query<'a>) -> Self {
        Self {
            query,
            publication_years: PublicationYears::default(),
            offset: 0,
            seen: HashSet::new(),
            finished: false,
            abstracts: None,
            selectable_abstracts: false,
        }
    }

    pub(crate) fn query(&self) -> &Query<'a> {
        &self.query
    }

    pub(crate) fn with_publication_years(mut self, years: PublicationYears) -> Self {
        self.publication_years = years;
        self
    }

    pub(crate) fn publication_years(&self) -> PublicationYears {
        self.publication_years
    }

    pub(crate) fn apply_reformulation(&mut self, terms: String) -> Result<(), String> {
        if self.offset != 0 || !self.seen.is_empty() {
            return Err("已取回题录后不能更换 PubMed 检索式。".into());
        }
        if terms.eq_ignore_ascii_case(self.query.terms()) {
            return Err("改写后的 PubMed 检索式与原检索式相同。".into());
        }
        self.query.replace_terms(terms)?;
        // A zero-hit response closed the previous query at offset zero.
        self.finished = false;
        Ok(())
    }

    pub(crate) fn enable_abstracts(&mut self) {
        self.capture_abstracts();
        self.selectable_abstracts = true;
    }

    pub(crate) fn capture_abstracts(&mut self) {
        self.abstracts.get_or_insert_with(HashMap::new);
    }

    pub(crate) fn bibliography_only(&mut self) {
        self.abstracts = None;
        self.selectable_abstracts = false;
    }

    pub(crate) fn can_read_abstracts(&self) -> bool {
        self.selectable_abstracts
    }

    pub(crate) fn can_read_abstract(&self, pmid: &str) -> bool {
        self.can_read_abstracts() && self.has_seen(pmid)
    }

    pub(crate) fn has_seen(&self, pmid: &str) -> bool {
        self.seen.contains(pmid)
    }

    pub(crate) fn cached_abstract(&self, pmid: &str) -> Option<&str> {
        self.abstracts.as_ref()?.get(pmid)?.as_deref()
    }

    pub(crate) fn needs_abstract_lookup(&self, pmid: &str) -> bool {
        self.abstracts
            .as_ref()
            .is_some_and(|cache| !cache.contains_key(pmid))
    }

    pub(crate) async fn read_abstracts(&mut self, ids: &[&str]) -> Result<AbstractBatch, String> {
        let cache = self.abstracts.as_mut().ok_or("此检索未启用摘要阅读。")?;
        if ids.is_empty() || ids.len() > PAGE_SIZE || ids.iter().any(|id| !self.seen.contains(*id))
        {
            return Err("只能读取本次检索已取得的文献摘要。".into());
        }
        let missing: Vec<_> = ids
            .iter()
            .copied()
            .filter(|id| !cache.contains_key(*id))
            .collect();
        let fetched = missing.len();
        let metadata = selected_metadata(&missing).await;
        let records = ids
            .iter()
            .map(|&id| {
                if let Some(text) = cache.get(id) {
                    return Ok(SelectedAbstract {
                        text: text.clone(),
                        bibliography: BibliographicMetadata::default(),
                    });
                }
                let row = metadata
                    .as_ref()
                    .map_err(|error| format!("PMID {id} · {error}"))?
                    .iter()
                    .find(|row| row["identifiers"]["pmid"] == id)
                    .ok_or_else(|| format!("PubMed 未返回 PMID {id} 的文献记录。"))?;
                let text = abstract_text(row, MAX_EVIDENCE_ABSTRACT)
                    .map_err(|error| format!("PMID {id} · {error}"))?;
                cache.insert(id.into(), text.clone());
                Ok(SelectedAbstract {
                    text,
                    bibliography: BibliographicMetadata::from_article(row),
                })
            })
            .collect::<Vec<_>>();
        if records.iter().all(Result::is_err) {
            metadata?;
            let errors = records
                .into_iter()
                .filter_map(Result::err)
                .collect::<Vec<_>>();
            return Err(errors.join("\n"));
        }
        Ok(AbstractBatch {
            records,
            fetched,
            lookup_error: metadata.err(),
        })
    }

    pub(crate) async fn next(&mut self, limit: usize) -> Result<SearchResult, String> {
        self.next_with_retry(limit, |_| {}).await
    }

    pub(crate) async fn next_with_retry(
        &mut self,
        limit: usize,
        report: impl FnOnce(&str),
    ) -> Result<SearchResult, String> {
        if self.finished || limit == 0 {
            return Err("PubMed 当前检索已结束或本批额度为空。".into());
        }
        let query = self.request_query()?;
        let (client, endpoint) = connection()?;
        match self.fetch_page(&client, &endpoint, &query, limit).await {
            Err(error) if self.offset > 0 && error.transient() => {
                report(&format!("{error} 正在重试同一页（偏移 {}）。", self.offset));
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                self.fetch_page(&client, &endpoint, &query, limit)
                    .await
                    .map_err(String::from)
            }
            result => result.map_err(String::from),
        }
    }

    pub(crate) fn request_query(&self) -> Result<String, String> {
        let years = self.publication_years.validate()?;
        let topic = self.query.terms();
        if !years.is_restricted() {
            return Ok(topic.to_owned());
        }
        if !groupable_topic(topic) {
            return Err("PubMed 发表日期筛选需要配对的括号和引号。".into());
        }
        // Preserve year-only searches and use full dates for resolved relative periods.
        let (first, last) = if years.has_precise_dates() {
            let (first, last) = years.date_bounds();
            let format_date = |date: chrono::NaiveDate| date.format("%Y/%m/%d").to_string();
            (
                first.map_or_else(|| "1000/01/01".into(), format_date),
                last.map_or_else(|| "9999/12/31".into(), format_date),
            )
        } else {
            (
                years.from.unwrap_or(1000).to_string(),
                years.to.unwrap_or(9999).to_string(),
            )
        };
        let dates = if first == last {
            first
        } else {
            format!("{first}:{last}")
        };
        Ok(format!("({topic}) AND {dates}[dp]"))
    }

    async fn fetch_page(
        &mut self,
        client: &Client,
        endpoint: &str,
        query: &str,
        limit: usize,
    ) -> Result<SearchResult, RequestError> {
        let mut session = Session::open(client.clone(), endpoint).await?;
        let result = self.search_in(&mut session, query, limit).await;
        session.close().await;
        result
    }

    async fn search_in(
        &mut self,
        session: &mut Session<'_>,
        query: &str,
        limit: usize,
    ) -> Result<SearchResult, RequestError> {
        let mut arguments = json!({"query":query,"max_results":limit});
        if self.offset > 0 {
            arguments["retstart"] = self.offset.into();
        }
        let found = session.call("search_articles", arguments).await?;
        let total = found["total_count"]
            .as_u64()
            .ok_or("PubMed 检索回执缺少匹配数量。")?;
        let items = found["pmids"]
            .as_array()
            .ok_or("PubMed 检索回执缺少 PMID 列表。")?;
        let mut page_ids = HashSet::new();
        let mut ids = Vec::new();
        for item in items {
            let id = item
                .as_str()
                .filter(|id| valid_pmid(id))
                .ok_or("PubMed 检索返回了无效的 PMID。")?;
            if page_ids.insert(id) && !self.seen.contains(id) {
                ids.push(id);
            }
        }
        let next_offset = self
            .offset
            .checked_add(items.len() as u64)
            .ok_or("PubMed 检索偏移超出可用范围。")?;
        // A changing index can shrink below a committed offset. Only an empty
        // page at or beyond its current total is consistent in that case.
        if items.len() > limit
            || (items.is_empty() && self.offset < total)
            || (!items.is_empty() && next_offset > total)
        {
            return Err("PubMed 检索回执中的 PMID 与匹配数量不一致。".into());
        }
        let mut records = Vec::with_capacity(ids.len());
        if !ids.is_empty() {
            let metadata = search_metadata(session, &ids).await?;
            for id in ids {
                let article = metadata
                    .iter()
                    .find(|row| row["identifiers"]["pmid"].as_str() == Some(id));
                if let (Some(cache), Some(row)) = (&mut self.abstracts, article) {
                    if row.get("abstract").is_some() {
                        if let Ok(text) = abstract_text(row, MAX_EVIDENCE_ABSTRACT) {
                            cache.insert(id.into(), text);
                        }
                    }
                }
                records.push(Evidence::from_article(id, article));
            }
        }
        // Advance by the server's raw page length, including overlapping PMIDs.
        // Commit both the offset and seen IDs only after the metadata call succeeds.
        self.offset = next_offset;
        self.seen
            .extend(records.iter().map(|record| record.id.clone()));
        self.finished = self.offset >= total;
        Ok(SearchResult {
            total,
            articles: records,
            has_more: !self.finished,
        })
    }
}

// A user-supplied Boolean expression must stay inside the group we add
// around it. An unfinished tag or quote could absorb the date filter.
fn groupable_topic(topic: &str) -> bool {
    let mut depth = 0;
    let mut quoted = false;
    let mut in_tag = false;
    for ch in topic.chars() {
        match ch {
            '"' | '(' | ')' if in_tag => return false,
            '"' => quoted = !quoted,
            _ if quoted => {}
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            '[' if !in_tag => in_tag = true,
            ']' if in_tag => in_tag = false,
            ')' | '[' | ']' => return false,
            _ => {}
        }
    }
    depth == 0 && !quoted && !in_tag
}

pub(crate) struct AbstractBatch {
    pub records: Vec<Result<SelectedAbstract, String>>,
    pub fetched: usize,
    pub lookup_error: Option<String>,
}

pub(crate) struct SelectedAbstract {
    pub text: Option<String>,
    pub bibliography: BibliographicMetadata,
}

async fn selected_metadata(ids: &[&str]) -> Result<Vec<Value>, String> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let (client, endpoint) = connection()?;
    let mut session = Session::open(client, &endpoint).await?;
    let result = articles(&mut session, ids).await;
    session.close().await;
    Ok(result?)
}

async fn articles(session: &mut Session<'_>, ids: &[&str]) -> Result<Vec<Value>, RequestError> {
    let mut data = session
        .call("get_article_metadata", json!({"pmids":ids}))
        .await?;
    data["articles"]
        .as_array_mut()
        .map(std::mem::take)
        .ok_or_else(|| "PubMed 未返回有效的文献元数据。".into())
}

async fn search_metadata(
    session: &mut Session<'_>,
    ids: &[&str],
) -> Result<Vec<Value>, RequestError> {
    match articles(session, ids).await {
        Err(RequestError::Tool(_)) if (2..=PAGE_SIZE).contains(&ids.len()) => {}
        result => return result,
    }

    // The search already confirmed these PMIDs. Isolate a rejected batch
    // without repeating the search or trusting rows returned for another PMID.
    let mut recovered = Vec::new();
    for &id in ids {
        match articles(session, &[id]).await {
            Ok(rows) => recovered.extend(
                rows.into_iter()
                    .find(|row| row["identifiers"]["pmid"] == id),
            ),
            Err(RequestError::Tool(_)) => {}
            Err(error) => return Err(error),
        }
    }
    if recovered.is_empty() {
        return Err("PubMed MCP 批量读取题录失败，逐个 PMID 补查后仍未取得本批题录详情。".into());
    }
    Ok(recovered)
}

async fn article_in(
    session: &mut Session<'_>,
    id: &str,
    abstract_limit: Option<usize>,
) -> Result<Evidence, String> {
    let metadata = articles(session, &[id]).await?;
    let row = metadata
        .iter()
        .find(|row| row["identifiers"]["pmid"].as_str() == Some(id))
        .ok_or_else(|| format!("PubMed 未返回 PMID {id} 的文献记录。"))?;
    let mut evidence = Evidence::from_article(id, Some(row));
    if let Some(limit) = abstract_limit {
        evidence.text = abstract_text(row, limit)?;
    }
    Ok(evidence)
}

fn abstract_text(row: &Value, limit: usize) -> Result<Option<String>, String> {
    Ok(match &row["abstract"] {
        Value::Null => None,
        Value::String(raw) => {
            let text = abstract_excerpt(raw, limit);
            // The hosted connector also uses a literal placeholder for some
            // PubMed records whose abstract is absent (e.g. PMID 25470192).
            let marker = text.trim_matches(['[', ']', '.']);
            let unavailable = ["abstract not available", "no abstract available"]
                .iter()
                .any(|missing| marker.eq_ignore_ascii_case(missing));
            (!text.is_empty() && !unavailable).then_some(text)
        }
        _ => return Err("PubMed 返回的摘要格式无法读取。".into()),
    })
}

fn normalized_text(raw: &str) -> String {
    let doc = dom_query::Document::fragment(raw);
    doc.select("script, style").remove();
    let text = doc.text();
    let mut content = text.split_whitespace().collect::<Vec<_>>().join(" ");
    content.retain(|c| !c.is_control() && !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'));
    content
}

fn plain_text(raw: &str, limit: usize) -> String {
    let mut content = normalized_text(raw);
    if let Some((offset, _)) = content.char_indices().nth(limit) {
        content.truncate(offset);
        content.push('…');
    }
    content
}

fn abstract_excerpt(raw: &str, limit: usize) -> String {
    let mut text = normalized_text(raw);
    if text.char_indices().nth(limit).is_some() {
        // Both abstract limits leave room for the marker and both endpoints.
        let keep = limit - ABSTRACT_GAP.chars().count();
        let prefix = keep / 2;
        let suffix = keep - prefix;
        let start = text.char_indices().nth(prefix).unwrap().0;
        let end = text.char_indices().nth_back(suffix - 1).unwrap().0;
        text.replace_range(start..end, ABSTRACT_GAP);
    }
    text
}

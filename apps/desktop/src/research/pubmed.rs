//! Read-only PubMed search and abstract retrieval through Anthropic's public MCP connector.
#[cfg(test)]
mod tests;
mod transport;

use reqwest::Client;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashSet;
use transport::Session;

pub(crate) const ENDPOINT: &str = "https://pubmed.mcp.claude.com/mcp";
#[cfg(test)]
tokio::task_local! {
    pub(crate) static FIXTURE_ENDPOINT: String;
}
const MAX_RESULTS: usize = 5;
const MAX_EXPLICIT_ABSTRACT: usize = 12_000;
const MAX_EVIDENCE_ABSTRACT: usize = 2_000;

#[derive(Debug, Serialize)]
pub(crate) struct Evidence {
    pub id: String,
    pub title: String,
    pub text: Option<String>,
    pub url: String,
    pub doi_url: Option<String>,
}

impl Evidence {
    fn from_article(id: &str, article: Option<&Value>) -> Self {
        Self {
            id: id.into(),
            title: article
                .and_then(|a| a["title"].as_str())
                .map(|s| plain_text(s, 500))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "PubMed 未提供题名".into()),
            text: None,
            url: format!("https://pubmed.ncbi.nlm.nih.gov/{id}/"),
            doi_url: article
                .and_then(|a| a["identifiers"]["doi"].as_str())
                .and_then(super::doi::resolver_url)
                .map(|url| url.to_string()),
        }
    }

    fn display_citation(&self) -> String {
        let mut line = format!("{}\nPMID {} · {}", self.title, self.id, self.url);
        if let Some(url) = &self.doi_url {
            line.push_str(&format!("\nDOI：{url}"));
        }
        line
    }

    fn display_abstract(&self) -> String {
        let text = self
            .text
            .as_deref()
            .unwrap_or("PubMed 未收录该文献的摘要。");
        format!("PubMed 文献摘要\n{}\n\n{text}", self.display_citation())
    }
}

struct SearchResult {
    total: u64,
    articles: Vec<Evidence>,
}

impl SearchResult {
    fn display(&self) -> String {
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
    let builder = transport::client_builder();
    #[cfg(test)]
    if let Ok(endpoint) = FIXTURE_ENDPOINT.try_with(Clone::clone) {
        let client = builder
            .no_proxy()
            .build()
            .map_err(|_| "无法初始化 PubMed MCP 连接。")?;
        return Ok((client, endpoint));
    }
    let client = builder
        .https_only(true)
        .build()
        .map_err(|_| "无法初始化 PubMed MCP 连接。")?;
    Ok((client, ENDPOINT.into()))
}

pub(super) fn valid_pmid(id: &str) -> bool {
    (1..=9).contains(&id.len()) && !id.starts_with('0') && id.bytes().all(|b| b.is_ascii_digit())
}

pub(crate) async fn search(query: &str) -> Result<String, String> {
    Ok(search_articles(query).await?.display())
}

pub(crate) async fn search_evidence(query: &str) -> Result<Vec<Evidence>, String> {
    Ok(search_articles(query).await?.articles)
}

async fn search_articles(query: &str) -> Result<SearchResult, String> {
    let query = query.trim();
    if query.is_empty() || query.chars().count() > 500 || query.chars().any(char::is_control) {
        return Err("PubMed 检索词应为 1–500 个字符的单行文本。".into());
    }
    if crate::models::contains_provider_key(query) {
        return Err("请移除 PubMed 检索词中的凭据。".into());
    }
    let (client, endpoint) = connection()?;
    let mut session = Session::open(client, &endpoint).await?;
    let result = search_in(&mut session, query).await;
    session.close().await;
    result
}

pub(crate) async fn abstract_by_pmid(pmid: &str) -> Result<String, String> {
    Ok(abstract_article(pmid, MAX_EXPLICIT_ABSTRACT)
        .await?
        .display_abstract())
}

pub(crate) async fn abstract_evidence(pmid: &str) -> Result<Evidence, String> {
    abstract_article(pmid, MAX_EVIDENCE_ABSTRACT).await
}

async fn abstract_article(pmid: &str, limit: usize) -> Result<Evidence, String> {
    let id = pmid.trim();
    if !valid_pmid(id) {
        return Err("PubMed 摘要需要有效的数字 PMID。".into());
    }
    let (client, endpoint) = connection()?;
    let mut session = Session::open(client, &endpoint).await?;
    let result = abstract_in(&mut session, id, limit).await;
    session.close().await;
    result
}

async fn search_in(session: &mut Session<'_>, query: &str) -> Result<SearchResult, String> {
    let found = session
        .call(
            "search_articles",
            json!({"query":query,"max_results":MAX_RESULTS}),
        )
        .await?;
    let total = found["total_count"]
        .as_u64()
        .ok_or("PubMed 检索回执缺少匹配数量。")?;
    let items = found["pmids"]
        .as_array()
        .ok_or("PubMed 检索回执缺少 PMID 列表。")?;
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for item in items.iter().take(MAX_RESULTS) {
        let id = item
            .as_str()
            .filter(|id| valid_pmid(id))
            .ok_or("PubMed 检索返回了无效的 PMID。")?;
        if seen.insert(id) {
            ids.push(id);
        }
    }
    if total < ids.len() as u64 || (total > 0 && ids.is_empty()) {
        return Err("PubMed 检索回执中的 PMID 与匹配数量不一致。".into());
    }
    let mut records = Vec::with_capacity(ids.len());
    if !ids.is_empty() {
        let metadata = articles(session, &ids).await?;
        for id in ids {
            let article = metadata
                .iter()
                .find(|row| row["identifiers"]["pmid"].as_str() == Some(id));
            records.push(Evidence::from_article(id, article));
        }
    }
    Ok(SearchResult {
        total,
        articles: records,
    })
}

async fn articles(session: &mut Session<'_>, ids: &[&str]) -> Result<Vec<Value>, String> {
    let mut data = session
        .call("get_article_metadata", json!({"pmids":ids}))
        .await?;
    data["articles"]
        .as_array_mut()
        .map(std::mem::take)
        .ok_or_else(|| "PubMed 未返回有效的文献元数据。".into())
}

async fn abstract_in(
    session: &mut Session<'_>,
    id: &str,
    limit: usize,
) -> Result<Evidence, String> {
    let metadata = articles(session, &[id]).await?;
    let row = metadata
        .iter()
        .find(|row| row["identifiers"]["pmid"].as_str() == Some(id))
        .ok_or_else(|| format!("PubMed 未返回 PMID {id} 的文献记录。"))?;
    let mut evidence = Evidence::from_article(id, Some(row));
    evidence.text = match &row["abstract"] {
        Value::Null => None,
        Value::String(raw) => {
            let text = plain_text(raw, limit);
            (!text.is_empty()).then_some(text)
        }
        _ => return Err("PubMed 返回的摘要格式无法读取。".into()),
    };
    Ok(evidence)
}

fn plain_text(raw: &str, limit: usize) -> String {
    let doc = dom_query::Document::fragment(raw);
    doc.select("script, style").remove();
    let text = doc.text();
    let mut content = text.split_whitespace().collect::<Vec<_>>().join(" ");
    content.retain(|c| !c.is_control() && !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'));
    if let Some((offset, _)) = content.char_indices().nth(limit) {
        content.truncate(offset);
        content.push('…');
    }
    content
}

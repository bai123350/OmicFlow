//! Read-only PubMed search and abstract retrieval through Anthropic's public MCP connector.
#[cfg(test)]
mod tests;
mod transport;

use reqwest::Client;
use serde_json::{json, Value};
use std::collections::HashSet;
use transport::Session;

pub(crate) const ENDPOINT: &str = "https://pubmed.mcp.claude.com/mcp";
const MAX_RESULTS: usize = 5;

fn client() -> Result<Client, String> {
    transport::client_builder()
        .https_only(true)
        .build()
        .map_err(|_| "无法初始化 PubMed MCP 连接。".into())
}

pub(super) fn valid_pmid(id: &str) -> bool {
    (1..=9).contains(&id.len()) && !id.starts_with('0') && id.bytes().all(|b| b.is_ascii_digit())
}

pub(crate) async fn search(query: &str) -> Result<String, String> {
    let query = query.trim();
    if query.is_empty() || query.chars().count() > 500 || query.chars().any(char::is_control) {
        return Err("PubMed 检索词应为 1–500 个字符的单行文本。".into());
    }
    if crate::models::contains_provider_key(query) {
        return Err("请移除 PubMed 检索词中的凭据。".into());
    }
    let mut session = Session::open(client()?, ENDPOINT).await?;
    let result = search_in(&mut session, query).await;
    session.close().await;
    result
}

pub(crate) async fn abstract_by_pmid(pmid: &str) -> Result<String, String> {
    let id = pmid.trim();
    if !valid_pmid(id) {
        return Err("PubMed 摘要需要有效的数字 PMID。".into());
    }
    let mut session = Session::open(client()?, ENDPOINT).await?;
    let result = abstract_in(&mut session, id).await;
    session.close().await;
    result
}

async fn search_in(session: &mut Session<'_>, query: &str) -> Result<String, String> {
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
    let mut lines = vec![format!(
        "PubMed 文献检索 · 共 {total} 条匹配，本次显示 {} 条",
        ids.len()
    )];
    if !ids.is_empty() {
        let metadata = articles(session, &ids).await?;
        for (index, id) in ids.iter().enumerate() {
            let article = metadata
                .iter()
                .find(|row| row["identifiers"]["pmid"].as_str() == Some(id));
            lines.push(format!("{}. {}", index + 1, citation(id, article)));
        }
    }
    Ok(lines.join("\n\n"))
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

async fn abstract_in(session: &mut Session<'_>, id: &str) -> Result<String, String> {
    let metadata = articles(session, &[id]).await?;
    let row = metadata
        .iter()
        .find(|row| row["identifiers"]["pmid"].as_str() == Some(id))
        .ok_or_else(|| format!("PubMed 未返回 PMID {id} 的文献记录。"))?;
    let body = match &row["abstract"] {
        Value::Null => String::new(),
        Value::String(raw) => plain_text(raw, 12000),
        _ => return Err("PubMed 返回的摘要格式无法读取。".into()),
    };
    let text = if body.is_empty() {
        "PubMed 未收录该文献的摘要。"
    } else {
        &body
    };
    Ok(format!(
        "PubMed 文献摘要\n{}\n\n{text}",
        citation(id, Some(row))
    ))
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

fn citation(id: &str, article: Option<&Value>) -> String {
    let title = article
        .and_then(|a| a["title"].as_str())
        .map(|s| plain_text(s, 500))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "PubMed 未提供题名".into());
    let mut line = format!("{title}\nPMID {id} · https://pubmed.ncbi.nlm.nih.gov/{id}/");
    if let Some(url) = article
        .and_then(|a| a["identifiers"]["doi"].as_str())
        .and_then(super::doi::resolver_url)
    {
        line.push_str(&format!("\nDOI：{url}"));
    }
    line
}

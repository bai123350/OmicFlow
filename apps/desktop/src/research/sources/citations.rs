use super::{json, literature::OPENALEX, record, Record, LIMIT};
use crate::research::{doi, pubmed};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

#[cfg(test)]
mod tests;

#[cfg(test)]
tokio::task_local! {
    pub(crate) static CITATION_FIXTURE_ENDPOINT: String;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CitationDirection {
    References,
    CitedBy,
    Both,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CitationRecord {
    pub record: Record,
    pub pmid: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CitationBatch {
    pub records: Vec<CitationRecord>,
    pub error: Option<String>,
}

impl From<Result<Vec<CitationRecord>, String>> for CitationBatch {
    fn from(result: Result<Vec<CitationRecord>, String>) -> Self {
        match result {
            Ok(records) => Self {
                records,
                error: None,
            },
            Err(error) => Self {
                records: vec![],
                error: Some(error),
            },
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CitationNeighbors {
    pub seed_url: String,
    pub references: Option<CitationBatch>,
    pub cited_by: Option<CitationBatch>,
}

pub(super) fn work_id(url: &str) -> Option<&str> {
    let id = url.strip_prefix("https://openalex.org/")?;
    let n = id.strip_prefix('W')?;
    ((1..=20).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())).then_some(id)
}

fn pmid(url: &str) -> Option<&str> {
    let id = url.strip_prefix("https://pubmed.ncbi.nlm.nih.gov/")?;
    let id = id.strip_suffix('/').unwrap_or(id);
    pubmed::valid_pmid(id).then_some(id)
}

fn doi_path(url: &str) -> Option<&str> {
    let path = url.strip_prefix("https://doi.org/")?;
    let parsed = Url::parse(url).ok()?;
    (parsed.query().is_none()
        && parsed.fragment().is_none()
        && parsed.as_str() == url
        && doi::resolver_url(path).is_some())
    .then_some(path)
}

enum Seed<'a> {
    Work(&'a str),
    Pmid(&'a str),
    Doi(&'a str),
}

impl<'a> Seed<'a> {
    fn parse(url: &'a str) -> Option<Self> {
        if url.len() > 2048 || crate::models::contains_provider_key(url) {
            return None;
        }
        work_id(url)
            .map(Self::Work)
            .or_else(|| pmid(url).map(Self::Pmid))
            .or_else(|| doi_path(url).map(Self::Doi))
    }

    fn verified_work<'b>(&self, identity: &'b Value) -> Result<&'b str, String> {
        let found = identity["id"]
            .as_str()
            .and_then(work_id)
            .ok_or("OpenAlex 未返回可核验的作品标识。")?;
        let matches = match self {
            Self::Work(id) => found == *id,
            Self::Pmid(id) => identity["ids"]["pmid"].as_str().and_then(pmid) == Some(*id),
            Self::Doi(doi) => identity["ids"]["doi"]
                .as_str()
                .and_then(doi_path)
                .is_some_and(|candidate| doi.eq_ignore_ascii_case(candidate)),
        };
        matches
            .then_some(found)
            .ok_or_else(|| "OpenAlex 返回的作品标识与指定来源不一致。".into())
    }
}

pub(crate) fn citation_seed_supported(url: &str) -> bool {
    Seed::parse(url).is_some()
}

fn rows(value: &Value, seed_id: &str) -> Result<Vec<CitationRecord>, String> {
    let items = value["results"]
        .as_array()
        .ok_or("OpenAlex 未返回引文列表。")?;
    if items.len() > LIMIT {
        return Err("OpenAlex 返回的引文数量超出本次请求。".into());
    }
    let mut records = Vec::new();
    let mut seen = HashSet::new();
    for item in items {
        let url = item["id"].as_str().ok_or("OpenAlex 引文缺少作品标识。")?;
        let id = work_id(url).ok_or("OpenAlex 引文作品标识无效。")?;
        if id == seed_id || !seen.insert(id) {
            continue;
        }
        let title = item["title"].as_str().ok_or("OpenAlex 引文缺少题名。")?;
        let url = item["doi"]
            .as_str()
            .filter(|url| doi_path(url).is_some())
            .unwrap_or(url);
        let detail = item["publication_year"]
            .as_u64()
            .filter(|n| (1..=9999).contains(n))
            .map(|n| n.to_string());
        let record = record(id, title, url, detail.as_deref()).ok_or("OpenAlex 引文题录无效。")?;
        records.push(CitationRecord {
            record,
            pmid: item["ids"]["pmid"]
                .as_str()
                .and_then(pmid)
                .map(str::to_owned),
        });
    }
    Ok(records)
}

async fn listing(
    client: &Client,
    endpoint: &Url,
    filter: &str,
    id: &str,
) -> Result<Vec<CitationRecord>, String> {
    let value = json(client.get(endpoint.clone()).query(&[
        ("filter", format!("{filter}:{id}").as_str()),
        ("per_page", &LIMIT.to_string()),
        ("select", "id,doi,ids,title,publication_year"),
        ("sort", "cited_by_count:desc"),
    ]))
    .await?;
    rows(&value, id)
}

pub(super) async fn expand(
    seed_url: &str,
    direction: CitationDirection,
) -> Result<CitationNeighbors, String> {
    let seed = Seed::parse(seed_url)
        .ok_or("引文检索需要已取得论文的 PubMed、DOI 或 OpenAlex 规范链接。")?;
    #[cfg(test)]
    let fixture = CITATION_FIXTURE_ENDPOINT.try_with(Clone::clone).ok();
    #[cfg(test)]
    let (client, endpoint) = match fixture.as_deref() {
        Some(endpoint) => (Client::builder().no_proxy().build().unwrap(), endpoint),
        None => (super::client()?, OPENALEX),
    };
    #[cfg(not(test))]
    let (client, endpoint) = (super::client()?, OPENALEX);
    let endpoint = Url::parse(endpoint).map_err(|_| "OpenAlex 接口地址无效。")?;
    let mut location = endpoint.clone();
    let path = match &seed {
        Seed::Work(id) => id.to_string(),
        Seed::Pmid(id) => format!("pmid:{id}"),
        Seed::Doi(id) => format!("doi:{id}"),
    };
    location.set_path(&format!("{}/{path}", endpoint.path()));
    let identity = json(client.get(location).query(&[("select", "id,ids")])).await?;
    let id = seed.verified_work(&identity)?;
    let (references, cited_by) = match direction {
        CitationDirection::References => (
            Some(listing(&client, &endpoint, "cited_by", id).await),
            None,
        ),
        CitationDirection::CitedBy => (None, Some(listing(&client, &endpoint, "cites", id).await)),
        CitationDirection::Both => {
            let (a, b) = tokio::join!(
                listing(&client, &endpoint, "cited_by", id),
                listing(&client, &endpoint, "cites", id)
            );
            (Some(a), Some(b))
        }
    };
    match (&references, &cited_by) {
        (Some(Err(a)), Some(Err(b))) => {
            return Err(format!("参考文献检索失败：{a} 引用本文检索失败：{b}"))
        }
        (Some(Err(error)), None) | (None, Some(Err(error))) => return Err(error.clone()),
        _ => {}
    }
    Ok(CitationNeighbors {
        seed_url: seed_url.into(),
        references: references.map(Into::into),
        cited_by: cited_by.map(Into::into),
    })
}

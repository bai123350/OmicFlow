use super::{json, literature::OPENALEX, record, Record, LIMIT};
use crate::research::{doi, pubmed::id_from_url as pmid};
use kagent_core::agent::research_loop::RelationDirection;
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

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
    #[serde(default)]
    pub pending_checks: Vec<CitationCheck>,
    #[serde(default, skip_serializing_if = "super::no_retractions")]
    pub excluded_retracted: usize,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CitationCheckReason {
    YearOrder,
    ConflictingIdentifiers,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CitationCheck {
    pub title: String,
    pub url: String,
    pub seed_year: Option<u64>,
    pub related_year: Option<u64>,
    pub reason: CitationCheckReason,
}

impl CitationBatch {
    fn from_result(result: Result<Self, String>) -> Self {
        result.unwrap_or_else(|error| Self {
            records: vec![],
            pending_checks: vec![],
            excluded_retracted: 0,
            error: Some(error),
        })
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
    openalex_id(url, 'W')
}

pub(super) fn retracted_work_ids(rows: &[Value]) -> HashSet<&str> {
    rows.iter()
        .filter(|row| row["is_retracted"].as_bool() == Some(true))
        .filter_map(|row| work_id(row["id"].as_str()?))
        .collect()
}

fn openalex_id(url: &str, prefix: char) -> Option<&str> {
    let id = url.strip_prefix("https://openalex.org/")?;
    let n = id.strip_prefix(prefix)?;
    ((1..=20).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())).then_some(id)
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
        if conflicting_identifiers(identity) {
            return Err(
                "OpenAlex 返回的作品标识存在冲突，种子文献身份待核，未查询其引文关系。".into(),
            );
        }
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

/// Stable cross-index aliases for an OpenAlex search result. Its record link
/// stays the OpenAlex work even when separate identifiers refer to the paper.
pub(super) fn identity_urls(work: &Value) -> Vec<String> {
    let ids = &work["ids"];
    if conflicting_identifiers(work) {
        return Vec::new();
    }
    let doi = work["doi"].as_str().and_then(doi_path);
    let other = ids["doi"].as_str().and_then(doi_path);
    doi.or(other)
        .map(|id| format!("https://doi.org/{id}"))
        .into_iter()
        .chain(
            ids["pmid"]
                .as_str()
                .and_then(pmid)
                .map(|id| format!("https://pubmed.ncbi.nlm.nih.gov/{id}/")),
        )
        .collect()
}

pub(super) fn is_paper_alias(url: &str) -> bool {
    pmid(url).is_some() || doi_path(url).is_some()
}

// OpenAlex can merge distinct journal publications into one work. Require two
// separate publisher DOIs in the same journal AND two different PubMed records.
// Preprint, archive and mirror locations alone cannot establish that conflict.
fn conflicting_identifiers(work: &Value) -> bool {
    let ids = &work["ids"];
    if ids["openalex"]
        .as_str()
        .is_some_and(|url| work["id"] != url)
        || work["doi"]
            .as_str()
            .and_then(doi_path)
            .zip(ids["doi"].as_str().and_then(doi_path))
            .is_some_and(|(a, b)| !a.eq_ignore_ascii_case(b))
    {
        return true;
    }
    let mut journal_dois: HashMap<&str, HashSet<String>> = HashMap::new();
    let mut pmids = HashSet::new();
    for location in work["locations"].as_array().into_iter().flatten() {
        if location["version"] != "publishedVersion" || location["is_published"] != true {
            continue;
        }
        if location["source"]["type"] == "journal" {
            if let (Some(journal), Some(doi)) = (
                location["source"]["id"]
                    .as_str()
                    .and_then(|url| openalex_id(url, 'S')),
                location["doi"].as_str().and_then(doi_path),
            ) {
                journal_dois
                    .entry(journal)
                    .or_default()
                    .insert(doi.to_ascii_lowercase());
            }
        }
        if let Some(id) = location["landing_page_url"].as_str().and_then(pmid) {
            if location["id"]
                .as_str()
                .and_then(|key| key.strip_prefix("pmid:"))
                == Some(id)
            {
                pmids.insert(id);
            }
        }
    }
    pmids.len() > 1 && journal_dois.values().any(|dois| dois.len() > 1)
}

fn publication_year(work: &Value) -> Option<u64> {
    let year = work["publication_year"]
        .as_u64()
        .filter(|n| (1000..=9999).contains(n))?;
    if year > 1971 {
        // A forthcoming issue may already have metadata for next year. Treat
        // dates further in the future as unknown rather than evidence of an edge.
        let previous = year - 1;
        let leap_days_before = |y: u64| (y - 1) / 4 - (y - 1) / 100 + (y - 1) / 400;
        let first_possible_day =
            (previous - 1970) * 365 + leap_days_before(previous) - leap_days_before(1970);
        let today = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs()
            / 86_400;
        if first_possible_day > today {
            return None;
        }
    }
    Some(year)
}

fn rows(
    value: &Value,
    seed_id: &str,
    seed_year: Option<u64>,
    direction: RelationDirection,
    years: super::PublicationYears,
) -> Result<CitationBatch, String> {
    let items = value["results"]
        .as_array()
        .ok_or("OpenAlex 未返回引文列表。")?;
    if items.len() > LIMIT {
        return Err("OpenAlex 返回的引文数量超出本次请求。".into());
    }
    let mut records = Vec::new();
    let mut pending_checks = Vec::new();
    let mut seen = HashSet::new();
    let mut retracted = retracted_work_ids(items);
    retracted.remove(seed_id);
    for item in items {
        let url = item["id"].as_str().ok_or("OpenAlex 引文缺少作品标识。")?;
        let id = work_id(url).ok_or("OpenAlex 引文作品标识无效。")?;
        let related_year = publication_year(item);
        if id == seed_id
            || retracted.contains(id)
            || !super::within_publication_scope(years, related_year, item)
            || !seen.insert(id)
        {
            continue;
        }
        let title = item["title"].as_str().ok_or("OpenAlex 引文缺少题名。")?;
        let source_url = item["doi"]
            .as_str()
            .filter(|url| doi_path(url).is_some())
            .unwrap_or(url);
        let detail = related_year.map(|n| n.to_string());
        let mut record =
            record(id, title, source_url, detail.as_deref()).ok_or("OpenAlex 引文题录无效。")?;
        let reversed = seed_year
            .zip(related_year)
            .is_some_and(|(seed, related)| match direction {
                RelationDirection::References => related > seed,
                RelationDirection::CitedBy => related < seed,
            });
        let check = if conflicting_identifiers(item) {
            Some((CitationCheckReason::ConflictingIdentifiers, url.to_owned()))
        } else if reversed {
            Some((CitationCheckReason::YearOrder, record.url.clone()))
        } else {
            None
        };
        if let Some((reason, url)) = check {
            pending_checks.push(CitationCheck {
                title: record.title,
                url,
                seed_year,
                related_year,
                reason,
            });
            continue;
        }
        record.identity_urls = identity_urls(item);
        records.push(CitationRecord {
            record,
            pmid: item["ids"]["pmid"]
                .as_str()
                .and_then(pmid)
                .map(str::to_owned),
        });
    }
    Ok(CitationBatch {
        records,
        pending_checks,
        excluded_retracted: retracted.len(),
        error: None,
    })
}

async fn listing(
    client: &Client,
    endpoint: &Url,
    id: &str,
    year: Option<u64>,
    direction: RelationDirection,
    years: super::PublicationYears,
) -> Result<CitationBatch, String> {
    let filter = match direction {
        RelationDirection::References => "cited_by",
        RelationDirection::CitedBy => "cites",
    };
    let mut filters = vec![format!("{filter}:{id}")];
    filters.extend(super::literature::openalex_date_filters(years));
    let fields = super::openalex_date_fields(
        "id,doi,ids,title,publication_year,locations,is_retracted",
        years,
    );
    let value = json(
        crate::model_credentials::services::openalex_get(client, endpoint.clone())?.query(&[
            ("filter", filters.join(",").as_str()),
            ("per_page", &LIMIT.to_string()),
            ("select", fields.as_ref()),
            ("sort", "cited_by_count:desc"),
        ]),
    )
    .await?;
    rows(&value, id, year, direction, years)
}

pub(super) async fn expand(
    seed_url: &str,
    direction: CitationDirection,
    years: super::PublicationYears,
) -> Result<CitationNeighbors, String> {
    let years = years.validate()?;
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
    let identity = json(
        crate::model_credentials::services::openalex_get(&client, location)?
            .query(&[("select", "id,ids,publication_year,locations")]),
    )
    .await?;
    let id = seed.verified_work(&identity)?;
    let year = publication_year(&identity);
    let (references, cited_by) = match direction {
        CitationDirection::References => (
            Some(
                listing(
                    &client,
                    &endpoint,
                    id,
                    year,
                    RelationDirection::References,
                    years,
                )
                .await,
            ),
            None,
        ),
        CitationDirection::CitedBy => (
            None,
            Some(
                listing(
                    &client,
                    &endpoint,
                    id,
                    year,
                    RelationDirection::CitedBy,
                    years,
                )
                .await,
            ),
        ),
        CitationDirection::Both => {
            let (a, b) = tokio::join!(
                listing(
                    &client,
                    &endpoint,
                    id,
                    year,
                    RelationDirection::References,
                    years
                ),
                listing(
                    &client,
                    &endpoint,
                    id,
                    year,
                    RelationDirection::CitedBy,
                    years
                )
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
        references: references.map(CitationBatch::from_result),
        cited_by: cited_by.map(CitationBatch::from_result),
    })
}

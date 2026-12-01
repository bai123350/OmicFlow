use super::{client, json, record, text, Record, Source, LIMIT};
use crate::research::{crossref, preferences::LiteratureSettings};
use serde_json::Value;
use std::{collections::HashSet, time::Duration};
use tokio::{
    sync::{Mutex, MutexGuard},
    time::Instant,
};

const OPEN_LIBRARY: &str = "https://openlibrary.org/search.json";
const ARXIV: &str = "https://export.arxiv.org/api/query";
const OPENALEX: &str = "https://api.openalex.org/works";
// Legacy arXiv permits one open connection and no more than one request every three seconds.
static ARXIV_REQUEST: Mutex<Option<Instant>> = Mutex::const_new(None);
// Anonymous Open Library clients are limited to one request per second.
static OPEN_LIBRARY_REQUEST: Mutex<Option<Instant>> = Mutex::const_new(None);

pub(super) const SOURCES: &[Source] = &[
    Source {
        id: "crossref",
        title: "Crossref",
        description: "检索各学科已登记 DOI 的出版物题录，适合核对题名、作者和出版信息。",
    },
    Source {
        id: "open-library",
        title: "Open Library",
        description: "按题名、作者或主题查学术专著和研究参考书，返回作品题录。",
    },
    Source {
        id: "arxiv",
        title: "arXiv",
        description: "检索数学、物理、统计与计算机等学科的预印本题录和版本。",
    },
    Source {
        id: "openalex",
        title: "OpenAlex",
        description: "检索跨学科学术作品，适合按主题发现不同类型的研究。",
    },
];

pub(super) async fn search(source: &str, query: &str) -> Result<Vec<Record>, String> {
    let limit = LIMIT.to_string();
    match source {
        "crossref" => crossref_search(query).await,
        "open-library" => {
            let _permit = wait_for_slot(&OPEN_LIBRARY_REQUEST, Duration::from_secs(1)).await;
            let response = json(client()?.get(OPEN_LIBRARY).query(&[
                ("q", query),
                ("fields", "key,title,author_name,first_publish_year"),
                ("limit", limit.as_str()),
            ]))
            .await?;
            parse_open_library(&response)
        }
        "arxiv" => {
            let phrase = format!("all:\"{}\"", query.replace('"', " "));
            let request = client()?.get(ARXIV).query(&[
                ("search_query", phrase.as_str()),
                ("start", "0"),
                ("max_results", limit.as_str()),
            ]);
            let permit = wait_for_slot(&ARXIV_REQUEST, Duration::from_secs(3)).await;
            let body = text(request).await?;
            drop(permit);
            parse_arxiv(&body)
        }
        "openalex" => {
            let response = json(client()?.get(OPENALEX).query(&[
                ("search", query),
                ("per_page", limit.as_str()),
                ("select", "id,title,publication_year,type"),
            ]))
            .await?;
            parse_openalex(&response)
        }
        _ => Err("未知的文献来源。".into()),
    }
}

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

async fn crossref_search(query: &str) -> Result<Vec<Record>, String> {
    let settings = LiteratureSettings {
        rows: LIMIT as u8,
        ..LiteratureSettings::default()
    };
    let page = crossref::search_page(query, &settings, 0).await?;
    Ok(page
        .records
        .iter()
        .filter_map(|entry| {
            let id = entry.doi_url.strip_prefix("https://doi.org/")?;
            record(id, &entry.title, &entry.doi_url, Some(&entry.details))
        })
        .collect())
}

fn parse_open_library(value: &Value) -> Result<Vec<Record>, String> {
    let rows = value["docs"]
        .as_array()
        .ok_or("Open Library 未返回书目列表。")?;
    let records = rows.iter().filter_map(|row| {
        let key = row["key"].as_str()?;
        let id = key.strip_prefix("/works/")?;
        let number = id.strip_prefix("OL")?.strip_suffix('W')?;
        if !(1..=18).contains(&number.len()) || !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let url = format!("https://openlibrary.org/works/{id}");
        let authors = row["author_name"]
            .as_array()
            .map(|names| {
                names
                    .iter()
                    .filter_map(Value::as_str)
                    .take(3)
                    .collect::<Vec<_>>()
                    .join("、")
            })
            .filter(|names| !names.is_empty());
        let year = row["first_publish_year"]
            .as_u64()
            .filter(|year| (1..=9999).contains(year))
            .map(|year| format!("首版 {year}"));
        let detail = [Some("图书".to_owned()), authors, year]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        record(id, row["title"].as_str()?, &url, Some(&detail))
    });
    Ok(unique(records))
}

fn valid_arxiv_id(value: &str) -> bool {
    if !(8..=40).contains(&value.len()) {
        return false;
    }
    let is_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (base, version) = value.rsplit_once('v').unwrap_or((value, "1"));
    if !is_digits(version) {
        return false;
    }
    if let Some((archive, serial)) = base.split_once('/') {
        return !archive.is_empty()
            && archive.as_bytes()[0].is_ascii_alphabetic()
            && archive
                .bytes()
                .all(|b| b.is_ascii_alphabetic() || matches!(b, b'.' | b'-'))
            && serial.len() == 7
            && is_digits(serial);
    }
    base.split_once('.').is_some_and(|(date, serial)| {
        date.len() == 4 && is_digits(date) && matches!(serial.len(), 4 | 5) && is_digits(serial)
    })
}

fn parse_arxiv(body: &str) -> Result<Vec<Record>, String> {
    let document = dom_query::Document::fragment(body);
    let feed = document.select("feed");
    if feed.is_empty() {
        return Err("arXiv 未返回有效的 Atom 书目列表。".into());
    }
    let mut records = Vec::new();
    for entry in feed.select("feed > entry").iter().take(LIMIT) {
        let locator = entry.select("entry > id").text();
        let locator = locator.trim();
        if locator.starts_with("https://arxiv.org/api/errors")
            || locator.starts_with("http://arxiv.org/api/errors")
        {
            return Err("arXiv 拒绝了本次检索，请缩短检索词。".into());
        }
        let id = ["https://arxiv.org/abs/", "http://arxiv.org/abs/"]
            .iter()
            .find_map(|prefix| locator.strip_prefix(prefix))
            .filter(|id| valid_arxiv_id(id));
        let Some(id) = id else { continue };
        let title = entry.select("entry > title").text();
        let published = entry.select("entry > published").text();
        let year = published
            .get(..4)
            .filter(|s| s.bytes().all(|b| b.is_ascii_digit()));
        let detail = year.map_or_else(|| "预印本".into(), |year| format!("预印本 · {year}"));
        if let Some(row) = record(
            id,
            &title,
            &format!("https://arxiv.org/abs/{id}"),
            Some(&detail),
        ) {
            records.push(row);
        }
    }
    Ok(unique(records.into_iter()))
}

fn parse_openalex(value: &Value) -> Result<Vec<Record>, String> {
    let rows = value["results"]
        .as_array()
        .ok_or("OpenAlex 未返回学术作品列表。")?;
    let records = rows.iter().filter_map(|row| {
        let url = row["id"].as_str()?;
        let id = url.strip_prefix("https://openalex.org/")?;
        let number = id.strip_prefix('W')?;
        if !(1..=20).contains(&number.len()) || !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let detail = [
            row["publication_year"]
                .as_u64()
                .map(|year| year.to_string()),
            row["type"].as_str().map(str::to_owned),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        record(id, row["title"].as_str()?, url, Some(&detail))
    });
    Ok(unique(records))
}

fn unique(records: impl Iterator<Item = Record>) -> Vec<Record> {
    let mut seen = HashSet::new();
    records
        .filter(|row| seen.insert(row.id.to_ascii_lowercase()))
        .take(LIMIT)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_arxiv_atom_metadata_for_current_and_legacy_ids() {
        let body = r#"<?xml version="1.0" encoding="UTF-8"?>
          <feed xmlns="http://www.w3.org/2005/Atom">
            <title>Search query</title>
            <entry>
                <id>http://arxiv.org/abs/2009.09863v1</id>
                <title>Graph &amp; structure</title>
                <published>2020-09-21T14:07:00Z</published>
            </entry>
            <entry>
                <id>https://arxiv.org/abs/hep-ex/0307015v1</id>
                <title>Legacy identifier</title>
            </entry>
            <entry>
                <id>https://outside.invalid/abs/2009.09863v1</id>
                <title>Untrusted origin</title>
            </entry>
            <entry>
                <id>https://arxiv.org/abs/../2009.09863v1</id>
                <title>Invalid identifier</title>
            </entry>
          </feed>"#;
        let rows = parse_arxiv(body).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "2009.09863v1");
        assert_eq!(rows[0].title, "Graph & structure");
        assert_eq!(rows[0].url, "https://arxiv.org/abs/2009.09863v1");
        assert_eq!(rows[1].id, "hep-ex/0307015v1");
        assert!(parse_arxiv(
            "<feed><entry><id>http://arxiv.org/api/errors#bad</id></entry></feed>"
        )
        .is_err());
        assert!(parse_arxiv("<html><body>unavailable</body></html>").is_err());
    }

    #[test]
    fn uses_only_valid_provider_identifiers_and_deduplicates_hits() {
        let work = json!({"key":"/works/OL4617810W","title":"Graph theory","author_name":["Ronald Gould"],"first_publish_year":1988});
        let monographs = parse_open_library(&json!({"docs":[
            work.clone(),work,{"key":"/works/../OL4617810W","title":"Traversal"},
            {"key":"/books/OL4617810W","title":"Wrong collection"},
            {"key":"/works/OL4617810M","title":"Not a work key"}
        ]}))
        .unwrap();
        assert_eq!(monographs.len(), 1);
        assert_eq!(monographs[0].id, "OL4617810W");
        assert_eq!(
            monographs[0].url,
            "https://openlibrary.org/works/OL4617810W"
        );
        assert_eq!(
            monographs[0].detail.as_deref(),
            Some("图书 · Ronald Gould · 首版 1988")
        );
        assert!(parse_open_library(&json!({"docs":[]})).unwrap().is_empty());
        let openalex = parse_openalex(&json!({"results":[
            {"id":"https://openalex.org/W12","title":"Trusted identity","publication_year":2025,"type":"article"},
            {"id":"https://openalex.org/W12","title":"Duplicate"},
            {"id":"https://openalex.org/W12?next=bad","title":"Invalid identifier"},
            {"id":"https://outside.invalid/W12","title":"Untrusted origin"}
        ]})).unwrap();
        assert_eq!(openalex.len(), 1);
        assert_eq!(openalex[0].id, "W12");
        assert!(parse_open_library(&json!({"error":"offline"})).is_err());
        assert!(parse_openalex(&json!({"error":"offline"})).is_err());
    }
}

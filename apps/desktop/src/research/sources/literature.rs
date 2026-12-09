use super::{
    client, json, openalex_date_fields, record, text, within_publication_scope, PublicationYears,
    Record, SearchPage, Source, LIMIT,
};
use crate::research::{
    crossref,
    preferences::{LiteratureSettings, SortOrder},
};
use reqwest::RequestBuilder;
use serde_json::Value;
use std::{collections::HashSet, time::Duration};
use tokio::{
    sync::{Mutex, MutexGuard},
    time::Instant,
};

const OPEN_LIBRARY: &str = "https://openlibrary.org/search.json";
const ARXIV: &str = "https://export.arxiv.org/api/query";
pub(super) const OPENALEX: &str = "https://api.openalex.org/works";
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
        description: "检索跨学科学术作品，并追踪已知论文的参考文献和引用它的研究。",
    },
];

pub(super) async fn search(
    source: &str,
    query: &str,
    page_index: u32,
    papers_only: bool,
    years: PublicationYears,
) -> Result<SearchPage, String> {
    let limit = LIMIT.to_string();
    let offset = (u64::from(page_index) * LIMIT as u64).to_string();
    match source {
        "crossref" => crossref_search(query, page_index, papers_only, years).await,
        "open-library" => {
            let _permit = wait_for_slot(&OPEN_LIBRARY_REQUEST, Duration::from_secs(1)).await;
            let response = json(client()?.get(OPEN_LIBRARY).query(&[
                ("q", query),
                ("fields", "key,title,author_name,first_publish_year"),
                ("limit", limit.as_str()),
                ("offset", offset.as_str()),
            ]))
            .await?;
            parse_open_library(&response, page_index)
        }
        "arxiv" => {
            let phrase = format!("all:\"{}\"", query.replace('"', " "));
            let body = fetch_arxiv(&phrase, &offset, &limit, SortOrder::Relevance).await?;
            parse_arxiv(&body, page_index)
        }
        "openalex" => {
            let response = json(openalex_request(query, page_index, years)?).await?;
            parse_openalex(&response, page_index, years)
        }
        _ => Err("未知的文献来源。".into()),
    }
}

pub(super) fn openalex_date_filters(years: PublicationYears) -> Vec<String> {
    let (from, to) = years.date_bounds();
    let mut filters = Vec::new();
    if let Some(from) = from {
        filters.push(format!("from_publication_date:{from}"));
    }
    if let Some(to) = to {
        filters.push(format!("to_publication_date:{to}"));
    }
    filters
}

fn openalex_request(
    query: &str,
    page_index: u32,
    years: PublicationYears,
) -> Result<RequestBuilder, String> {
    let fields = openalex_date_fields(
        "id,title,publication_year,type,doi,ids,locations,is_retracted",
        years,
    );
    let url = reqwest::Url::parse(OPENALEX).map_err(|_| "OpenAlex 接口地址无效。")?;
    let mut request = crate::model_credentials::services::openalex_get(&client()?, url)?.query(&[
        ("search", query),
        ("per_page", &LIMIT.to_string()),
        ("page", &(u64::from(page_index) + 1).to_string()),
        ("select", fields.as_ref()),
    ]);
    if years.is_restricted() {
        request = request.query(&[("filter", openalex_date_filters(years).join(","))]);
    }
    Ok(request)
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

async fn crossref_search(
    query: &str,
    page_index: u32,
    papers_only: bool,
    years: PublicationYears,
) -> Result<SearchPage, String> {
    let settings = LiteratureSettings {
        rows: LIMIT as u8,
        ..LiteratureSettings::default()
    };
    let scope = if papers_only {
        crossref::Scope::Papers
    } else {
        crossref::Scope::Bibliography
    };
    let offset = u64::from(page_index) * u64::from(settings.rows);
    let page = crossref::search(query, &settings, offset, scope, years).await?;
    let records = page
        .records
        .iter()
        .filter_map(|entry| {
            let id = entry.doi_url.strip_prefix("https://doi.org/")?;
            record(id, &entry.title, &entry.doi_url, Some(&entry.details))
        })
        .collect();
    Ok(SearchPage {
        records,
        has_more: page.has_more,
        total: None,
        excluded_retracted: 0,
    })
}

fn parse_open_library(value: &Value, page_index: u32) -> Result<SearchPage, String> {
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
    let total = value["numFound"]
        .as_u64()
        .or_else(|| value["num_found"].as_u64());
    Ok(SearchPage::from_batch(
        unique(records),
        page_index,
        rows.len(),
        total,
    ))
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

async fn fetch_arxiv(
    expression: &str,
    start: &str,
    limit: &str,
    sort: SortOrder,
) -> Result<String, String> {
    #[cfg(test)]
    let fixture = super::ARXIV_FIXTURE_ENDPOINT.try_with(Clone::clone).ok();
    #[cfg(test)]
    let (http, endpoint) = match fixture.as_deref() {
        Some(endpoint) => (
            reqwest::Client::builder().no_proxy().build().unwrap(),
            endpoint,
        ),
        None => (client()?, ARXIV),
    };
    #[cfg(not(test))]
    let (http, endpoint) = (client()?, ARXIV);
    let mut request = http.get(endpoint).query(&[
        ("search_query", expression),
        ("start", start),
        ("max_results", limit),
    ]);
    if sort == SortOrder::Newest {
        request = request.query(&[("sortBy", "submittedDate"), ("sortOrder", "descending")]);
    }
    let _slot = wait_for_slot(&ARXIV_REQUEST, Duration::from_secs(3)).await;
    text(request).await
}

pub(crate) struct ClaimArticle {
    pub record: Record,
    pub abstract_text: Option<String>,
    pub year: Option<i32>,
    pub published: Option<chrono::NaiveDate>,
}

struct ArxivFeed {
    articles: Vec<ClaimArticle>,
    raw_count: usize,
    total: Option<u64>,
}

fn arxiv_feed(body: &str, limit: usize) -> Result<ArxivFeed, String> {
    let document = dom_query::Document::fragment(body);
    let feed = document.select("feed");
    if feed.is_empty() {
        return Err("arXiv 未返回有效的 Atom 书目列表。".into());
    }
    let mut articles = Vec::new();
    let mut seen = HashSet::new();
    let entries = feed.select("feed > entry");
    let total = feed
        .select(r"opensearch\:totalresults")
        .text()
        .trim()
        .parse()
        .ok();
    for entry in entries.iter().take(limit) {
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
            if seen.insert(row.id.clone()) {
                let summary = entry.select("entry > summary").text();
                let summary = summary.trim();
                articles.push(ClaimArticle {
                    record: row,
                    abstract_text: (!summary.is_empty()).then(|| summary.to_owned()),
                    year: year.and_then(|y| y.parse().ok()),
                    published: published.trim().get(..10).and_then(|day| day.parse().ok()),
                });
            }
        }
    }
    Ok(ArxivFeed {
        articles,
        raw_count: entries.length(),
        total,
    })
}

fn parse_arxiv(body: &str, page_index: u32) -> Result<SearchPage, String> {
    let feed = arxiv_feed(body, LIMIT)?;
    Ok(SearchPage::from_batch(
        feed.articles.into_iter().map(|a| a.record).collect(),
        page_index,
        feed.raw_count,
        feed.total,
    ))
}

pub(crate) async fn claim_arxiv_search(
    query: &str,
    limit: usize,
    years: PublicationYears,
    sort: SortOrder,
) -> Result<Vec<ClaimArticle>, String> {
    super::validate_public_query(query)?;
    if !(1..=LIMIT).contains(&limit) {
        return Err("arXiv 补查篇数超出本次检索预算。".into());
    }
    // The model supplies keywords, never an arXiv query expression.
    let keywords = query
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .filter(|word| word.chars().any(char::is_alphanumeric))
        .map(|word| format!("all:\"{word}\""))
        .collect::<Vec<_>>();
    if keywords.is_empty() {
        return Err("arXiv 补查需要至少一个检索词。".into());
    }
    let mut expression = keywords.join(" AND ");
    if years.is_restricted() {
        let (from, to) = years.validate()?.date_bounds();
        let lower = from.map_or_else(
            || String::from("10000101"),
            |d| d.format("%Y%m%d").to_string(),
        );
        let upper = to.map_or_else(
            || String::from("99991231"),
            |d| d.format("%Y%m%d").to_string(),
        );
        expression.push_str(&format!(" AND submittedDate:[{lower}0000 TO {upper}2359]"));
    }
    let body = fetch_arxiv(&expression, "0", &limit.to_string(), sort).await?;
    Ok(arxiv_feed(&body, limit)?.articles)
}

fn parse_openalex(
    value: &Value,
    page_index: u32,
    years: PublicationYears,
) -> Result<SearchPage, String> {
    let rows = value["results"]
        .as_array()
        .ok_or("OpenAlex 未返回学术作品列表。")?;
    let retracted = super::citations::retracted_work_ids(rows);
    let records = rows.iter().filter_map(|row| {
        let url = row["id"].as_str()?;
        let id = super::citations::work_id(url)?;
        let year = row["publication_year"].as_u64();
        if retracted.contains(id) || !within_publication_scope(years, year, row) {
            return None;
        }
        let detail = [
            year.map(|year| year.to_string()),
            row["type"].as_str().map(str::to_owned),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let mut result = record(id, row["title"].as_str()?, url, Some(&detail))?;
        result.identity_urls = super::citations::identity_urls(row);
        Some(result)
    });
    let mut page = SearchPage::from_batch(
        unique(records),
        page_index,
        rows.len(),
        value["meta"]["count"].as_u64(),
    );
    page.excluded_retracted = retracted.len();
    Ok(page)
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

    fn unscoped_openalex(value: &Value, page_index: u32) -> Result<SearchPage, String> {
        parse_openalex(value, page_index, PublicationYears::default())
    }

    #[test]
    fn openalex_keeps_inclusive_explicit_years_and_pagination() {
        let years = PublicationYears {
            from: Some(2021),
            to: Some(2024),
            ..PublicationYears::default()
        };
        for page_index in [0, 1, u32::MAX] {
            let request = openalex_request("melanoma", page_index, years)
                .unwrap()
                .build()
                .unwrap();
            let params: std::collections::HashMap<_, _> =
                request.url().query_pairs().into_owned().collect();
            assert_eq!(params["search"], "melanoma");
            assert_eq!(params["page"], (u64::from(page_index) + 1).to_string());
            assert_eq!(params["per_page"], "5");
            assert_eq!(
                params["filter"],
                "from_publication_date:2021-01-01,to_publication_date:2024-12-31"
            );
        }
        assert_eq!(
            openalex_date_filters(PublicationYears {
                from: None,
                to: Some(2024),
                ..PublicationYears::default()
            }),
            ["to_publication_date:2024-12-31"],
        );
        let page = parse_openalex(
            &json!({"results":[
            {"id":"https://openalex.org/W1","title":"Before the period","publication_year":2020},
            {"id":"https://openalex.org/W2","title":"First year","publication_year":2021},
            {"id":"https://openalex.org/W3","title":"Unverified year"},
            {"id":"https://openalex.org/W4","title":"Last year","publication_year":2024},
            {"id":"https://openalex.org/W5","title":"After the period","publication_year":2025}
        ],"meta":{"count":9}}),
            0,
            years,
        )
        .unwrap();
        let ids: Vec<_> = page.records.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["W2", "W4"]);
        assert!(page.has_more);
        assert_eq!(page.total, Some(9));
    }

    #[test]
    fn exact_openalex_bounds_keep_only_confirmed_dates_and_the_upstream_offset() {
        let years = PublicationYears {
            from_date: chrono::NaiveDate::from_ymd_opt(2023, 12, 2),
            to_date: chrono::NaiveDate::from_ymd_opt(2026, 12, 2),
            ..PublicationYears::default()
        };
        let request = openalex_request("melanoma", 1, years)
            .unwrap()
            .build()
            .unwrap();
        let params: std::collections::HashMap<_, _> =
            request.url().query_pairs().into_owned().collect();
        assert_eq!(params["page"], "2");
        assert_eq!(
            params["filter"],
            "from_publication_date:2023-12-02,to_publication_date:2026-12-02"
        );
        assert!(params["select"]
            .split(',')
            .any(|key| key == "publication_date"));
        assert!(params["select"]
            .split(',')
            .any(|key| key == "publication_date_precision"));

        let page = parse_openalex(
            &json!({"results":[
                {"id":"https://openalex.org/W1","title":"Too early","publication_year":2023,
                 "publication_date":"2023-12-01","publication_date_precision":"day"},
                {"id":"https://openalex.org/W2","title":"At the first boundary","publication_year":2023,
                 "publication_date":"2023-12-02","publication_date_precision":"day"},
                {"id":"https://openalex.org/W3","title":"No publication date","publication_year":2024},
                {"id":"https://openalex.org/W4","title":"Full month inside the scope","publication_year":2024,
                 "publication_date":"2024-01-01","publication_date_precision":"month"},
                {"id":"https://openalex.org/W5","title":"Month crosses the endpoint","publication_year":2026,
                 "publication_date":"2026-12-01","publication_date_precision":"month"}
            ], "meta":{"count":17}}),
            1,
            years,
        )
        .unwrap();
        let ids: Vec<_> = page.records.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["W2", "W4"]);
        assert!(page.has_more);
        assert_eq!(page.total, Some(17));
    }

    #[tokio::test]
    async fn mounted_crossref_keeps_year_and_paper_type_filters_at_the_next_offset() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            thread,
        };

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = format!("http://{}/works", listener.local_addr().unwrap());
        let scopes = [
            (
                PublicationYears {
                    from: Some(2021),
                    to: Some(2024),
                    ..PublicationYears::default()
                },
                "from-pub-date:2021-01-01,until-pub-date:2024-12-31",
            ),
            (
                PublicationYears {
                    from_date: chrono::NaiveDate::from_ymd_opt(2023, 12, 2),
                    to_date: chrono::NaiveDate::from_ymd_opt(2026, 12, 2),
                    ..PublicationYears::default()
                },
                "from-pub-date:2023-12-02,until-pub-date:2026-12-02",
            ),
        ];
        let wire = thread::spawn(move || {
            for (date_filters, offset) in scopes
                .into_iter()
                .flat_map(|(_, date_filters)| [0, 5].map(|offset| (date_filters, offset)))
            {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let url = reqwest::Url::parse(&format!(
                    "http://localhost{}",
                    line.split_whitespace().nth(1).unwrap()
                ))
                .unwrap();
                let params: std::collections::HashMap<_, _> = url.query_pairs().collect();
                assert_eq!(params["query.bibliographic"], "melanoma");
                assert_eq!(params["filter"], format!("{date_filters},type:journal-article,type:proceedings-article,type:posted-content"));
                assert_eq!(
                    params
                        .get("offset")
                        .map(|n| n.parse::<u32>().unwrap())
                        .unwrap_or(0),
                    offset
                );
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                }
                let body = r#"{"status":"ok","message-type":"work-list","message":{"total-results":5,"items":[]}}"#;
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        crate::research::CROSSREF_ENDPOINT
            .scope(endpoint, async {
                for (years, _) in scopes {
                    for page_index in [0, 1] {
                        crossref_search("melanoma", page_index, true, years)
                            .await
                            .unwrap();
                    }
                }
            })
            .await;
        wire.join().unwrap();
    }

    #[test]
    fn parses_arxiv_atom_metadata_for_current_and_legacy_ids() {
        let body = r#"<?xml version="1.0" encoding="UTF-8"?>
          <feed xmlns="http://www.w3.org/2005/Atom">
            <title>Search query</title>
            <entry>
                <id>http://arxiv.org/abs/2009.09863v1</id>
                <title>Graph &amp; structure</title>
                <summary>Held-out results were unchanged.</summary>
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
        let feed = arxiv_feed(body, 5).unwrap();
        assert_eq!(feed.articles.len(), 2);
        assert_eq!(feed.articles[0].year, Some(2020));
        assert_eq!(
            feed.articles[0].published,
            chrono::NaiveDate::from_ymd_opt(2020, 9, 21)
        );
        assert_eq!(
            feed.articles[0].abstract_text.as_deref(),
            Some("Held-out results were unchanged.")
        );
        assert!(feed.articles[1].abstract_text.is_none());
        assert_eq!(arxiv_feed(body, 1).unwrap().articles.len(), 1);
        let rows = parse_arxiv(body, 0).unwrap().records;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "2009.09863v1");
        assert_eq!(rows[0].title, "Graph & structure");
        assert_eq!(rows[0].url, "https://arxiv.org/abs/2009.09863v1");
        assert_eq!(rows[1].id, "hep-ex/0307015v1");
        assert!(parse_arxiv(
            "<feed><entry><id>http://arxiv.org/api/errors#bad</id></entry></feed>",
            0
        )
        .is_err());
        assert!(parse_arxiv("<html><body>unavailable</body></html>", 0).is_err());
    }

    #[test]
    fn openalex_keyword_search_keeps_the_upstream_page_when_retracted_hits_are_excluded() {
        let payload = json!({"results":[
            {"id":"https://openalex.org/W12","title":"Duplicate without a flag"},
            {"id":"https://openalex.org/W12","title":"Flagged work","is_retracted":true},
            {"id":"https://openalex.org/W13","title":"Older record without status"},
            {"id":"https://openalex.org/W14","title":"Unflagged work","is_retracted":false},
            {"id":"https://openalex.org/W15","title":"Another flagged work","is_retracted":true}
        ],"meta":{"count":9}});
        let page = unscoped_openalex(&payload, 0).unwrap();
        let ids: Vec<_> = page.records.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, ["W13", "W14"]);
        assert_eq!(page.total, Some(9));
        assert_eq!(page.excluded_retracted, 2);
        assert!(page.has_more);

        let sparse = json!({"results":[
            {"id":"https://openalex.org/W18","title":"Flagged work","is_retracted":true}
        ],"meta":{"count":16}});
        let middle = unscoped_openalex(&sparse, 1).unwrap();
        assert!(middle.records.is_empty() && middle.has_more);
        assert_eq!(middle.excluded_retracted, 1);
        let last = unscoped_openalex(&sparse, 3).unwrap();
        assert!(last.records.is_empty() && !last.has_more);
    }

    #[test]
    fn uses_upstream_counts_to_advance_past_duplicates_and_stop_at_the_last_page() {
        let item = json!({"id":"https://openalex.org/W12","title":"Repeated hit"});
        let payload = json!({"results":vec![item; LIMIT], "meta":{"count":10}});
        let first = unscoped_openalex(&payload, 0).unwrap();
        assert_eq!(first.records.len(), 1);
        assert!(first.has_more);
        assert_eq!(first.total, Some(10));
        assert!(!unscoped_openalex(&payload, 1).unwrap().has_more);
        let filtered =
            json!({"results":[{"id":"invalid","title":"discarded"}],"meta":{"count":12}});
        let middle = unscoped_openalex(&filtered, 1).unwrap();
        assert!(middle.records.is_empty() && middle.has_more);
        assert!(!unscoped_openalex(&filtered, 2).unwrap().has_more);
        assert!(
            !unscoped_openalex(&json!({"results":[]}), 1)
                .unwrap()
                .has_more
        );

        let book = json!({"key":"/works/OL12W","title":"A book"});
        let payload = json!({"docs":vec![book; LIMIT], "numFound":7});
        assert!(parse_open_library(&payload, 0).unwrap().has_more);
        let last = parse_open_library(&json!({"docs":[],"numFound":7}), 2).unwrap();
        assert_eq!(last.total, Some(7));
        assert!(!last.has_more);

        let entry = "<entry><id>http://arxiv.org/abs/2009.09863v1</id><title>Graph</title></entry>";
        let feed = format!(
            "<feed><opensearch:totalResults>10</opensearch:totalResults>{}</feed>",
            entry.repeat(LIMIT)
        );
        let first = parse_arxiv(&feed, 0).unwrap();
        assert_eq!(first.total, Some(10));
        assert!(first.has_more);
        assert!(!parse_arxiv(&feed, 1).unwrap().has_more);
    }

    #[test]
    fn uses_only_valid_provider_identifiers_and_deduplicates_hits() {
        let work = json!({"key":"/works/OL4617810W","title":"Graph theory","author_name":["Ronald Gould"],"first_publish_year":1988});
        let monographs = parse_open_library(
            &json!({"docs":[
                work.clone(),work,{"key":"/works/../OL4617810W","title":"Traversal"},
                {"key":"/books/OL4617810W","title":"Wrong collection"},
                {"key":"/works/OL4617810M","title":"Not a work key"}
            ]}),
            0,
        )
        .unwrap()
        .records;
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
        assert!(parse_open_library(&json!({"docs":[]}), 0)
            .unwrap()
            .records
            .is_empty());
        let openalex = unscoped_openalex(&json!({"results":[
            {"id":"https://openalex.org/W12","title":"Trusted identity","publication_year":2025,"type":"article",
             "ids":{"doi":"https://doi.org/10.1234/fixture","pmid":"https://pubmed.ncbi.nlm.nih.gov/104"}},
            {"id":"https://openalex.org/W12","title":"Duplicate"},
            {"id":"https://openalex.org/W12?next=bad","title":"Invalid identifier"},
            {"id":"https://outside.invalid/W12","title":"Untrusted origin"}
        ]}), 0).unwrap().records;
        assert_eq!(openalex.len(), 1);
        assert_eq!(openalex[0].id, "W12");
        assert_eq!(
            openalex[0].identity_urls,
            [
                "https://doi.org/10.1234/fixture",
                "https://pubmed.ncbi.nlm.nih.gov/104/"
            ]
        );
        let conflict = json!({"results":[{
            "id":"https://openalex.org/W12", "title":"Conflicting identity", "doi":"https://doi.org/10.1234/another",
            "ids":{"doi":"https://doi.org/10.1234/fixture","pmid":"https://pubmed.ncbi.nlm.nih.gov/104"}
        }]});
        assert!(unscoped_openalex(&conflict, 0).unwrap().records[0]
            .identity_urls
            .is_empty());
        assert!(parse_open_library(&json!({"error":"offline"}), 0).is_err());
        assert!(unscoped_openalex(&json!({"error":"offline"}), 0).is_err());
    }
}

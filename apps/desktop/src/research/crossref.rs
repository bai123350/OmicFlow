//! Crossref bibliography and article searches from the desktop.
use super::doi::resolver_url;
use super::preferences::{LiteratureSettings, SortOrder, WorkType};
use super::publication_years::PublicationYears;
use kagent_core::agent::research_loop::{Citation, Page};
use reqwest::{Client, StatusCode};
use serde_json::Value;
use std::{collections::HashSet, time::Duration};

const WORKS_URL: &str = "https://api.crossref.org/works";
const FIELDS: &str = "DOI,title,author,issued,container-title";
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    Bibliography,
    Papers,
}

pub(super) async fn search_page(
    query: &str,
    settings: &LiteratureSettings,
    page: u32,
) -> Result<Page, String> {
    search_window(query, settings, u64::from(page) * u64::from(settings.rows)).await
}

pub(super) async fn search_window(
    query: &str,
    settings: &LiteratureSettings,
    offset: u64,
) -> Result<Page, String> {
    search(
        query,
        settings,
        offset,
        Scope::Bibliography,
        saved_years(settings),
    )
    .await
}

fn saved_years(settings: &LiteratureSettings) -> PublicationYears {
    PublicationYears {
        from: settings.from_year,
        to: settings.to_year,
        ..PublicationYears::default()
    }
}

pub(super) async fn search(
    query: &str,
    settings: &LiteratureSettings,
    offset: u64,
    scope: Scope,
    years: PublicationYears,
) -> Result<Page, String> {
    #[cfg(test)]
    if let Ok(endpoint) = super::CROSSREF_ENDPOINT.try_with(Clone::clone) {
        let client = client_builder()
            .no_proxy()
            .build()
            .map_err(|_| "无法初始化 Crossref 连接")?;
        return page_at(&client, &endpoint, query, settings, offset, scope, years).await;
    }
    let client = crate::network::research_client(crate::network::ClientProfile::Crossref, || {
        client_builder().https_only(true)
    })?;
    page_at(&client, WORKS_URL, query, settings, offset, scope, years).await
}

fn client_builder() -> reqwest::ClientBuilder {
    Client::builder()
        .user_agent(concat!(
            "Kagent/",
            env!("CARGO_PKG_VERSION"),
            " (desktop literature search)"
        ))
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
}

async fn page_at(
    client: &Client,
    endpoint: &str,
    query: &str,
    settings: &LiteratureSettings,
    offset: u64,
    scope: Scope,
    years: PublicationYears,
) -> Result<Page, String> {
    let (from, to) = years.validate()?.date_bounds();
    let mut request = client.get(endpoint).query(&[
        ("query.bibliographic", query),
        ("rows", &settings.rows.to_string()),
    ]);
    // Crossref exposes posted-content subtype in complete work records, but
    // does not support it as a select field. A letter is not a preprint.
    if scope == Scope::Bibliography {
        request = request.query(&[("select", FIELDS)]);
    }
    if offset > 0 {
        request = request.query(&[("offset", offset)]);
    }
    if settings.sort == SortOrder::Newest {
        request = request.query(&[("sort", "published"), ("order", "desc")]);
    }
    let mut filters = Vec::new();
    if let Some(from) = from {
        filters.push(format!("from-pub-date:{from}"));
    }
    if let Some(to) = to {
        filters.push(format!("until-pub-date:{to}"));
    }
    match settings.work_type {
        WorkType::Journal => filters.push("type:journal-article".into()),
        WorkType::Conference => filters.push("type:proceedings-article".into()),
        WorkType::All if scope == Scope::Papers => {
            // Repeated type filters are OR'ed; date filters still intersect.
            filters.extend(
                [
                    "type:journal-article",
                    "type:proceedings-article",
                    "type:posted-content",
                ]
                .map(String::from),
            );
        }
        WorkType::All => {}
    }
    if !filters.is_empty() {
        request = request.query(&[("filter", filters.join(","))]);
    }
    let ticket = super::cooldown::Ticket::begin(endpoint)?;
    let mut response = request
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|error| {
            if error.is_timeout() {
                "Crossref 检索超时，请稍后重试"
            } else {
                "无法连接 Crossref，请检查网络后重试"
            }
        })?;
    ticket
        .check(&response)
        .map_err(|e| format!("Crossref {e}"))?;
    if response.status() == StatusCode::TOO_MANY_REQUESTS {
        return Err("Crossref 请求频率受限，请稍后重试（HTTP 429）".into());
    }
    if !response.status().is_success() {
        return Err(format!(
            "Crossref 检索失败（HTTP {}）",
            response.status().as_u16()
        ));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Crossref 响应接收中断")?
    {
        if chunk.len() > MAX_RESPONSE_BYTES - bytes.len() {
            return Err("Crossref 响应超过 1 MiB，请缩小检索范围".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    let response: Value =
        serde_json::from_slice(&bytes).map_err(|_| "Crossref 未返回有效的书目数据")?;
    parse_results(&response, settings.rows, offset, scope)
}

pub(super) fn format_search(page: &Page, settings: &LiteratureSettings) -> String {
    let answer = format_results(page);
    if *settings == LiteratureSettings::default() {
        answer
    } else {
        format!("{answer}\n\n检索条件 · {}", settings.description())
    }
}

// Crossref titles can contain JATS, MathML, or escaped characters. Parse only
// a bounded fragment and put metadata on one line, separate from trusted DOI links.
fn display_text(raw: &str, limit: usize) -> String {
    let fragment: String = raw.chars().take(2048).collect();
    let plain = if fragment.contains(['<', '&']) {
        let doc = dom_query::Document::fragment(fragment.as_str());
        doc.select("script, style").remove();
        doc.text().to_string()
    } else {
        fragment
    };
    let cleaned = plain.replace(
        |c: char| {
            c.is_control()
                || matches!(
                    c,
                    '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                )
        },
        " ",
    );
    let line = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > limit {
        line.chars()
            .take(limit.saturating_sub(1))
            .chain(['…'])
            .collect()
    } else {
        line
    }
}

fn first_title(field: &Value, limit: usize) -> Option<String> {
    field
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .map(|s| display_text(s, limit))
        .find(|s| !s.is_empty())
}

fn author_name(author: &Value) -> Option<String> {
    if let Some(org) = author["name"].as_str() {
        let name = display_text(org, 80);
        if !name.is_empty() {
            return Some(name);
        }
    }
    let parts: Vec<_> = ["family", "given"]
        .iter()
        .filter_map(|key| author[key].as_str())
        .map(|part| display_text(part, 50))
        .filter(|part| !part.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

fn citation_details(item: &Value) -> String {
    let mut fields = Vec::new();
    if let Some(authors) = item["author"].as_array() {
        let mut names = authors.iter().filter_map(author_name);
        let mut label = names.by_ref().take(3).collect::<Vec<_>>().join("、");
        if !label.is_empty() {
            if names.next().is_some() {
                label.push_str(" 等");
            }
            fields.push(format!("作者 {label}"));
        }
    }
    if let Some(year) = item["issued"]["date-parts"][0][0]
        .as_u64()
        .filter(|y| (1..=9999).contains(y))
    {
        fields.push(format!("年份 {year}"));
    }
    if let Some(venue) = first_title(&item["container-title"], 110) {
        fields.push(format!("来源 {venue}"));
    }
    fields.join(" · ")
}

fn paper_kind(item: &Value) -> Option<&'static str> {
    match item["type"].as_str()? {
        "journal-article" => Some("期刊文章"),
        "proceedings-article" => Some("会议论文"),
        "posted-content" => match item["subtype"].as_str()? {
            "preprint" => Some("预印本"),
            "working-paper" | "working_paper" => Some("工作论文"),
            _ => None,
        },
        _ => None,
    }
}

fn parse_results(response: &Value, rows: u8, offset: u64, scope: Scope) -> Result<Page, String> {
    if response["status"] != "ok" || response["message-type"] != "work-list" {
        return Err("Crossref 未返回有效的书目列表".into());
    }
    let items = response["message"]["items"]
        .as_array()
        .ok_or("Crossref 缺少书目记录")?;
    let mut records = Vec::new();
    let mut seen = HashSet::new();
    for item in items.iter().take(usize::from(rows)) {
        let kind = paper_kind(item);
        if scope == Scope::Papers && kind.is_none() {
            continue;
        }
        let Some(url) = item["DOI"].as_str().and_then(resolver_url) else {
            continue;
        };
        let Some(title) = first_title(&item["title"], 240) else {
            continue;
        };
        if !seen.insert(url.as_str().to_ascii_lowercase()) {
            continue;
        }
        let mut details = citation_details(item);
        if let Some(kind) = kind.filter(|_| scope == Scope::Papers) {
            details = if details.is_empty() {
                kind.to_owned()
            } else {
                format!("{kind} · {details}")
            };
        }
        records.push(Citation {
            title,
            details,
            doi_url: url.to_string(),
        });
    }
    // A nonempty raw window may contain invalid or duplicate records. An
    // unexpectedly empty window with a larger reported total is skipped once
    // per requested window, subject to the loop's consecutive-empty limit.
    let advanced_by = if items.is_empty() {
        u64::from(rows)
    } else {
        items.len().min(usize::from(rows)) as u64
    };
    let next_offset = offset.saturating_add(advanced_by);
    let has_more = response["message"]["total-results"]
        .as_u64()
        .map_or(items.len() >= usize::from(rows), |total| {
            next_offset < total
        });
    Ok(Page {
        advanced_by,
        records,
        has_more,
        empty_result: items.is_empty(),
    })
}

fn format_results(page: &Page) -> String {
    if page.empty_result {
        return "Crossref 未找到匹配书目，可以更换题名或关键词再试。".into();
    }
    if page.records.is_empty() {
        return "Crossref 返回的书目缺少有效题名或 DOI，可以更换关键词再试。".into();
    }
    let mut answer = format!("Crossref 书目检索 · {} 条结果", page.records.len());
    for (index, record) in page.records.iter().enumerate() {
        answer.push_str(&format!("\n\n{}. {}", index + 1, record.title));
        if !record.details.is_empty() {
            answer.push_str(&format!("\n{}", record.details));
        }
        answer.push_str(&format!("\nDOI：{}", record.doi_url));
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    fn format_results(response: &Value, rows: u8) -> Result<String, String> {
        Ok(super::format_results(&parse_results(
            response,
            rows,
            0,
            Scope::Bibliography,
        )?))
    }

    async fn search_at(
        client: &Client,
        endpoint: &str,
        query: &str,
        settings: &LiteratureSettings,
    ) -> Result<String, String> {
        let page = page_at(
            client,
            endpoint,
            query,
            settings,
            0,
            Scope::Bibliography,
            saved_years(settings),
        )
        .await?;
        Ok(format_search(&page, settings))
    }

    fn works(items: Value) -> Value {
        json!({"status":"ok","message-type":"work-list","message":{"items":items}})
    }

    #[test]
    fn sparse_offset_page_uses_authoritative_total_before_stopping() {
        let mut response = works(json!([{"DOI":"invalid","title":["Unusable record"]}]));
        assert!(
            !parse_results(&response, 5, 5, Scope::Bibliography)
                .unwrap()
                .has_more
        );
        response["message"]["total-results"] = json!(11);
        let middle = parse_results(&response, 5, 5, Scope::Bibliography).unwrap();
        assert!(middle.has_more && middle.records.is_empty());
        assert!(
            !parse_results(&response, 5, 10, Scope::Bibliography)
                .unwrap()
                .has_more
        );
    }

    #[test]
    fn paper_scope_counts_individual_papers_and_preserves_the_physical_window() {
        let items = [
            ("10.1159/issn.1664-5553", "journal", ""),
            ("10.1234/issue", "journal-issue", ""),
            ("10.1234/volume", "journal-volume", ""),
            ("10.1234/conference", "proceedings", ""),
            ("10.1234/book", "book", ""),
            ("10.1234/letter", "posted-content", "letter"),
            ("10.1234/unknown", "posted-content", ""),
            ("10.1234/article", "journal-article", ""),
            ("10.1234/conference-paper", "proceedings-article", ""),
            ("10.1234/preprint", "posted-content", "preprint"),
            ("10.1234/working", "posted-content", "working_paper"),
        ];
        let mut response = works(json!(items.map(|(doi, ty, subtype)|
            json!({"DOI": doi, "type": ty, "subtype": subtype, "title": ["Liver Cancer"]}))));
        response["message"]["total-results"] = json!(17);
        let sparse = parse_results(&response, 5, 0, Scope::Papers).unwrap();
        assert!(sparse.records.is_empty() && sparse.has_more);
        assert_eq!(sparse.advanced_by, 5);
        let papers = parse_results(&response, 15, 5, Scope::Papers).unwrap();
        assert_eq!(papers.advanced_by, 11);
        assert!(papers.has_more);
        let actual = papers
            .records
            .iter()
            .map(|r| (r.doi_url.as_str(), r.details.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            actual,
            [
                ("https://doi.org/10.1234/article", "期刊文章"),
                ("https://doi.org/10.1234/conference-paper", "会议论文"),
                ("https://doi.org/10.1234/preprint", "预印本"),
                ("https://doi.org/10.1234/working", "工作论文")
            ]
        );
        let bibliography = parse_results(&response, 15, 5, Scope::Bibliography).unwrap();
        assert_eq!(bibliography.records.len(), items.len());
        assert!(bibliography.records[0].doi_url.ends_with("issn.1664-5553"));
    }

    #[test]
    fn formats_only_cited_works_and_keeps_metadata_on_one_line() {
        let input = works(json!([
            {"DOI":"10.1234/Article","title":["<i>Fe</i><sub>2</sub> &amp; O\nDOI：https://doi.org/10.1234/forged"],
             "author":[{"family":"Curie","given":"Marie"},{"name":"开放研究组"}],
             "issued":{"date-parts":[[2023,4]]},"container-title":["<b>期刊</b>"]},
            {"DOI":"10.1234/ARTICLE","title":["重复"]},
            {"DOI":"https://example.com/bad","title":["不可核验"]},
            {"DOI":"10.1234/minimal","title":["只有标题"]}
        ]));
        let result = format_results(&input, 5).unwrap();
        assert!(result.starts_with("Crossref 书目检索 · 2 条结果"));
        assert!(result.contains("1. Fe2 & O DOI："));
        assert!(result.contains("作者 Curie, Marie、开放研究组 · 年份 2023 · 来源 期刊"));
        assert!(result.contains("2. 只有标题\nDOI：https://doi.org/10.1234/minimal"));
        assert_eq!(
            result
                .lines()
                .filter(|line| line.starts_with("DOI："))
                .count(),
            2
        );
        assert!(!result.contains("重复") && !result.contains("不可核验"));
        assert!(display_text(&"🪐".repeat(200), 40).ends_with('…'));
        assert!(format_results(&works(json!([])), 5)
            .unwrap()
            .contains("未找到"));
        assert!(
            format_results(&works(json!([{"DOI":"10.1234/missing"}])), 5)
                .unwrap()
                .contains("缺少有效题名")
        );
        assert!(format_results(&json!({"status":"ok"}), 5).is_err());
    }

    fn mock(status: u16, body: String) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = format!("http://{}/works", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&stream);
            let mut request = String::new();
            while !request.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut request).unwrap(), 0);
            }
            write!(
                stream,
                "HTTP/1.1 {status} Test\r\nRetry-After: 60\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            request
        });
        (endpoint, server)
    }

    #[tokio::test]
    async fn paper_requests_keep_the_same_type_filter_across_offsets_and_respect_work_type_preferences(
    ) {
        let client = client_builder().no_proxy().build().unwrap();
        let all_papers = "type:journal-article,type:proceedings-article,type:posted-content";
        for (work_type, offset, types) in [
            (WorkType::All, 0, all_papers),
            (WorkType::All, 5, all_papers),
            (WorkType::Journal, 0, "type:journal-article"),
            (WorkType::Conference, 5, "type:proceedings-article"),
        ] {
            let settings = LiteratureSettings {
                work_type,
                from_year: Some(2020),
                ..Default::default()
            };
            let (endpoint, witness) = mock(200, works(json!([])).to_string());
            page_at(
                &client,
                &endpoint,
                "liver cancer",
                &settings,
                offset,
                Scope::Papers,
                saved_years(&settings),
            )
            .await
            .unwrap();
            let request = witness.join().unwrap();
            let url = reqwest::Url::parse(&endpoint)
                .unwrap()
                .join(request.split_whitespace().nth(1).unwrap())
                .unwrap();
            let params: std::collections::HashMap<_, _> = url.query_pairs().collect();
            assert_eq!(
                params["filter"],
                format!("from-pub-date:2020-01-01,{types}")
            );
            assert_eq!(
                params
                    .get("offset")
                    .map(|n| n.parse::<u64>().unwrap())
                    .unwrap_or(0),
                offset
            );
            assert_eq!(params["rows"], "5");
            assert_eq!(params["query.bibliographic"], "liver cancer");
            assert!(!params.contains_key("select"));
        }
    }

    #[tokio::test]
    async fn rate_limited_index_is_not_contacted_again_and_another_origin_can_continue() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("state.sqlite");
        let client = client_builder().no_proxy().build().unwrap();
        let settings = LiteratureSettings::default();
        let (blocked, first) = mock(429, "hidden".into());
        let (available, second) = mock(200, works(json!([])).to_string());
        for attempt in 0..2 {
            let reason = super::super::cooldown::TEST_FILE
                .scope(
                    file.clone(),
                    search_at(&client, &blocked, "archives", &settings),
                )
                .await
                .unwrap_err();
            assert!(
                reason.contains("429") && reason.contains("最早") && !reason.contains("hidden"),
                "{attempt}: {reason}"
            );
        }
        first.join().unwrap();
        super::super::cooldown::TEST_FILE
            .scope(file, search_at(&client, &available, "archives", &settings))
            .await
            .unwrap();
        second.join().unwrap();
    }

    #[tokio::test]
    async fn sends_only_bibliographic_terms_and_handles_rate_limits_and_large_responses() {
        let client = client_builder().no_proxy().build().unwrap();
        let settings = LiteratureSettings::default();
        let query = "科学 & R+D / 随机";
        let (endpoint, server) = mock(
            200,
            works(json!([{"DOI":"10.1234/test","title":["样本"]}])).to_string(),
        );
        assert!(search_at(&client, &endpoint, query, &settings)
            .await
            .unwrap()
            .contains("DOI：https://doi.org/10.1234/test"));
        let request = server.join().unwrap();
        let path = request.split_whitespace().nth(1).unwrap();
        let url = reqwest::Url::parse(&endpoint).unwrap().join(path).unwrap();
        assert_eq!(url.path(), "/works");
        let pairs = url.query_pairs().into_owned().collect::<Vec<_>>();
        assert_eq!(
            pairs,
            [
                (String::from("query.bibliographic"), query.to_owned()),
                (String::from("rows"), String::from("5")),
                (String::from("select"), FIELDS.to_owned()),
            ]
        );
        let headers = request.to_ascii_lowercase();
        assert!(headers.contains("user-agent: kagent/"));
        assert!(!headers.contains("authorization:") && !headers.contains("cookie:"));
        for (code, body, expected) in [
            (429, "private body".into(), "429"),
            (503, "private body".into(), "503"),
            (200, "x".repeat(MAX_RESPONSE_BYTES + 1), "1 MiB"),
            (200, "{}".into(), "书目列表"),
        ] {
            let (endpoint, server) = mock(code, body);
            let err = search_at(&client, &endpoint, query, &settings)
                .await
                .unwrap_err();
            assert!(err.contains(expected) && !err.contains("private body"));
            server.join().unwrap();
        }
    }

    #[tokio::test]
    async fn requests_inclusive_publication_filters_and_displays_the_requested_limit() {
        let settings = LiteratureSettings {
            rows: 7,
            sort: SortOrder::Newest,
            from_year: Some(2020),
            to_year: Some(2024),
            work_type: WorkType::Conference,
        };
        let client = client_builder().no_proxy().build().unwrap();
        let items: Vec<_> = (1..=8)
            .map(|n| json!({"DOI": format!("10.1234/{n}"), "title": ["论文"]}))
            .collect();
        let (endpoint, server) = mock(200, works(json!(items)).to_string());
        let answer = search_at(&client, &endpoint, "科研", &settings)
            .await
            .unwrap();
        let request = server.join().unwrap();
        let path = request.split_whitespace().nth(1).unwrap();
        let url = reqwest::Url::parse(&endpoint).unwrap().join(path).unwrap();
        let params: std::collections::HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(params["rows"], "7");
        assert_eq!(params["sort"], "published");
        assert_eq!(params["order"], "desc");
        assert_eq!(
            params["filter"],
            "from-pub-date:2020-01-01,until-pub-date:2024-12-31,type:proceedings-article"
        );
        assert!(answer.starts_with("Crossref 书目检索 · 7 条结果"));
        assert!(answer.contains("2020–2024 年 · 会议论文 · 按出版日期从新到旧 · 最多 7 条"));
        assert_eq!(
            answer
                .lines()
                .filter(|line| line.starts_with("DOI："))
                .count(),
            7
        );
    }

    #[tokio::test]
    async fn additional_pages_keep_query_and_apply_offset_and_detect_end() {
        let client = client_builder().no_proxy().build().unwrap();
        let settings = LiteratureSettings {
            rows: 2,
            ..Default::default()
        };
        let mut body = works(json!([
            {"DOI":"10.1234/new","title":["下一页"]},
            {"DOI":"10.1234/other","title":["另一条"]}
        ]));
        // Exercise multiplication and the end-of-page check beyond a 32-bit offset.
        body["message"]["total-results"] = json!(8_589_934_592_u64);
        let (endpoint, witness) = mock(200, body.to_string());
        let page = page_at(
            &client,
            &endpoint,
            "a b",
            &settings,
            u64::from(u32::MAX) * 2,
            Scope::Bibliography,
            saved_years(&settings),
        )
        .await
        .unwrap();
        assert!(!page.has_more);
        assert_eq!(page.records[0].title, "下一页");
        let request = witness.join().unwrap();
        let url = reqwest::Url::parse(&endpoint)
            .unwrap()
            .join(request.split_whitespace().nth(1).unwrap())
            .unwrap();
        let params: std::collections::HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(params["query.bibliographic"], "a b");
        assert_eq!(params["offset"], "8589934590");
    }
}

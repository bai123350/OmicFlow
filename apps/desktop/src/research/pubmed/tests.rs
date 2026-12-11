use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread,
};

#[test]
fn project_connector_matches_the_compiled_endpoint() {
    let config: Value = serde_json::from_str(include_str!("../../../../../.mcp.json")).unwrap();
    assert_eq!(
        config["mcpServers"]["pubmed"],
        json!({"type":"http","url":ENDPOINT})
    );
}

#[test]
fn explicit_abstract_memory_preserves_verified_citation_and_both_ends_with_large_metadata() {
    let name = "𠮷".repeat(140);
    let metadata = json!({
        "title": "𠮷".repeat(500),
        "authors": vec![json!({"collective_name": name}); 8],
        "journal": {"title": "𠮷".repeat(200)},
        "identifiers": {"doi": format!("10.1234/{}", "界".repeat(670))}
    });
    let mut article = Evidence::from_article("1234", Some(&metadata));
    assert!(article.followup_material(None).is_none());
    article.text = Some("Short conclusion.".into());
    assert_eq!(
        article.followup_material(None).unwrap(),
        article.display_abstract(None)
    );
    article.text = Some(format!("Opening. {} Conclusion.", "界".repeat(11_000)));
    let material = article.followup_material(None).unwrap();
    assert!(material.len() <= kagent_core::agent::research::MAX_PAPER_MATERIAL_BYTES);
    assert!(material.starts_with(&article.abstract_header(None)));
    assert!(material.contains("PMID 1234 · https://pubmed.ncbi.nlm.nih.gov/1234/"));
    assert!(material.contains("Opening.") && material.ends_with("Conclusion."));
    assert_eq!(material.matches(ABSTRACT_GAP).count(), 1);
}

#[tokio::test]
async fn uses_discovered_tools_and_binds_search_titles_and_abstracts_to_pmids() {
    check_search_session("liver cancer", None).await;
}

#[tokio::test]
async fn pubmed_publication_years_survive_translation_pagination_retry_and_resume() {
    check_search_session(
        "(melanoma) AND 2024:2025[dp]",
        Some(json!({"from":2024,"to":2025})),
    )
    .await;
}

#[tokio::test]
async fn pubmed_exact_dates_survive_translation_pagination_retry_and_resume() {
    check_search_session(
        "(melanoma) AND 2023/12/02:2026/12/02[dp]",
        Some(json!({"from_date":"2023-12-02","to_date":"2026-12-02"})),
    )
    .await;
}

async fn check_search_session(expected_query: &'static str, publication_years: Option<Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        for (i, method) in [
            "initialize",
            "notifications/initialized",
            "tools/list",
            "tools/call",
            "tools/call",
            "tools/call",
            "tools/call",
            "tools/call",
            "tools/call",
            "tools/call",
            "tools/call",
            "tools/call",
            "delete",
            "initialize",
            "notifications/initialized",
            "tools/list",
            "tools/call",
            "delete",
        ]
        .into_iter()
        .enumerate()
        {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut headers = String::new();
            loop {
                let mut line = String::new();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                headers.push_str(&line.to_ascii_lowercase());
            }
            assert!(!headers.contains("authorization:") && !headers.contains("cookie:"));
            assert!(headers.contains("application/json, text/event-stream"));
            if i != 0 && i != 13 {
                assert!(headers.contains("mcp-protocol-version: 2025-06-18"));
                assert!(headers.contains("mcp-session-id: fixture"));
            }
            let length: usize = headers
                .lines()
                .find_map(|h| h.strip_prefix("content-length: "))
                .unwrap_or("0")
                .parse()
                .unwrap();
            let mut bytes = vec![0; length];
            reader.read_exact(&mut bytes).unwrap();
            let request: Value = if method == "delete" {
                assert!(headers.starts_with("delete /mcp "));
                Value::Null
            } else {
                let request: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(request["method"], method);
                request
            };
            let result = match i {
                0 | 13 => json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}),
                1 | 12 | 14 | 17 => Value::Null,
                2 | 15 => {
                    json!({"tools":[{"name":"search_articles"},{"name":"get_article_metadata"}]})
                }
                3 => {
                    assert_eq!(
                        request["params"],
                        json!({"name":"search_articles","arguments":{"query":expected_query,"max_results":5}})
                    );
                    json!({"structuredContent":{"pmids":["21","23","21"],"total_count":6}})
                }
                4 => {
                    assert_eq!(
                        request["params"],
                        json!({"name":"get_article_metadata","arguments":{"pmids":["21","23"]}})
                    );
                    let data = json!({"articles":[
                        {"identifiers":{"pmid":"23"},"title":"Second"},
                        {"identifiers":{"pmid":"21","doi":"10.1234/example"},"title":"First <i>title</i>","abstract":"not part of a search observation"},
                        {"identifiers":{"pmid":"42"},"title":"unrequested paper"}
                    ]});
                    json!({"content":[{"type":"text","text":data.to_string()}]})
                }
                5 | 7 => {
                    assert_eq!(
                        request["params"],
                        json!({"name":"search_articles",
                        "arguments":{"query":expected_query,"max_results":2,"retstart":3}})
                    );
                    json!({"structuredContent":{"pmids":["23","25"],"total_count":6}})
                }
                6 | 8 => {
                    assert_eq!(
                        request["params"],
                        json!({"name":"get_article_metadata",
                        "arguments":{"pmids":["25"]}})
                    );
                    if i == 6 {
                        json!({"isError":true})
                    } else {
                        json!({"structuredContent":{"articles":[{"identifiers":{"pmid":"25"},"title":"Third"}]}})
                    }
                }
                9 => {
                    assert_eq!(
                        request["params"],
                        json!({"name":"search_articles",
                        "arguments":{"query":expected_query,"max_results":1,"retstart":5}})
                    );
                    json!({"structuredContent":{"pmids":["21"],"total_count":6}})
                }
                10 => {
                    assert_eq!(request["params"]["arguments"], json!({"pmids":["21"]}));
                    json!({"structuredContent":{"articles":[{"identifiers":{"pmid":"23"},"abstract":"wrong result"},{"identifiers":{"pmid":"21"},"title":"First","abstract":null}]}})
                }
                16 => {
                    assert_eq!(
                        request["params"],
                        json!({"name":"get_article_metadata","arguments":{"pmids":["21"]}})
                    );
                    json!({"structuredContent":{"articles":[
                        {"identifiers":{"pmid":"23"},"journal":{"title":"Unrequested journal"}},
                        {"identifiers":{"pmid":"21"},"abstract":"Freshly fetched after reopening","journal":{"title":"Updated journal"}}
                    ]}})
                }
                _ => {
                    assert_eq!(request["params"]["arguments"], json!({"pmids":["23"]}));
                    let body = format!(
                        "<script>ignored</script><p>Prefix <b>text</b> {} Conclusion.</p>",
                        "证".repeat(2300)
                    );
                    json!({"structuredContent":{"articles":[{"identifiers":{"pmid":"23"},"title":"Second","abstract":body}]}})
                }
            };
            let rpc = json!({"jsonrpc":"2.0","id":request["id"],"result":result});
            let (headers, body) = match i {
                0 | 13 => ("200 OK\r\nMcp-Session-Id: fixture\r\nContent-Type: application/json",rpc.to_string()),
                1 | 12 | 14 | 17 => ("202 Accepted", String::new()),
                4 => ("200 OK\r\nContent-Type: text/event-stream", format!(": keepalive\r\n\r\ndata: {{\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}}\r\n\r\nevent: message\r\ndata: {rpc}\r\n\r\n")),
                _ => ("200 OK\r\nContent-Type: application/json",rpc.to_string()),
            };
            write!(
                socket,
                "HTTP/1.1 {headers}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    let client = transport::client_builder().no_proxy().build().unwrap();
    let mut session = Session::open(client, &endpoint).await.unwrap();
    let mut pages = if let Some(publication_years) = publication_years {
        let cursor = serde_json::from_value(json!({
            "original_query": "黑色素瘤", "sent_query": "melanoma",
            "reformulated": true, "publication_years": publication_years,
            "offset": 0, "seen_pmids": [], "finished": false, "include_abstracts": false
        }))
        .unwrap();
        SearchPages::resume(&cursor).unwrap()
    } else {
        SearchPages::new(Query::new("调研12篇肝癌相关文献").unwrap())
    };
    let original_input = pages.query().input();
    pages.enable_abstracts();
    let request = pages.request_query().unwrap();
    let records = pages
        .search_in(&mut session, &request, PAGE_SIZE)
        .await
        .unwrap();
    assert!(records.has_more);
    let articles = &records.articles;
    assert_eq!(
        articles.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        ["21", "23"]
    );
    assert_eq!(articles[0].title, "First title");
    assert_eq!(articles[0].url, "https://pubmed.ncbi.nlm.nih.gov/21/");
    assert_eq!(
        articles[0].doi_url.as_deref(),
        Some("https://doi.org/10.1234/example")
    );
    assert!(articles.iter().all(|e| e.text.is_none()));
    let result = records.display(pages.query());
    assert!(
        result.contains("共 6 条匹配，本次显示 2 条")
            && result.contains("1. First title")
            && result.contains("2. Second")
    );
    assert!(
        result.contains("https://pubmed.ncbi.nlm.nih.gov/21/")
            && result.contains("https://doi.org/10.1234/example")
    );
    let persisted = serde_json::to_string(&pages.cursor()).unwrap();
    assert!(!persisted.contains("not part of a search observation"));
    assert!(!persisted.contains("[dp]"));
    let checkpoint: SearchCursor = serde_json::from_str(&persisted).unwrap();
    assert_eq!(checkpoint.offset(), 3); // The first page contained one repeated PMID.
    assert!(checkpoint.has_more());
    drop(pages);
    let mut pages = SearchPages::resume(&checkpoint).unwrap();
    assert!(pages.can_read_abstracts());
    assert!(pages.can_read_abstract("21"));
    assert!(!pages.can_read_abstract("25"));
    assert_eq!(pages.query().input(), original_input);
    assert!(pages.abstracts.as_ref().unwrap().is_empty());
    let request = pages.request_query().unwrap();
    assert!(pages.search_in(&mut session, &request, 2).await.is_err());
    assert_eq!(pages.cursor(), checkpoint); // Failed metadata can be retried at the same offset.
    let next = pages.search_in(&mut session, &request, 2).await.unwrap();
    assert!(next.has_more);
    assert_eq!(next.articles.len(), 1);
    assert_eq!(next.articles[0].id, "25");
    let end = pages.search_in(&mut session, &request, 1).await.unwrap();
    assert!(!end.has_more && end.articles.is_empty());
    let end = pages.cursor();
    assert_eq!(end.offset(), 6);
    assert!(!end.has_more());
    let mut finished = SearchPages::resume(&end).unwrap();
    assert!(finished.next(1).await.is_err());

    let absent = article_in(&mut session, "21", Some(MAX_EXPLICIT_ABSTRACT))
        .await
        .unwrap();
    assert!(absent.text.is_none());
    let result = absent.display_abstract(None);
    assert!(result.contains("未收录") && !result.contains("wrong result"));
    let abstract_record = article_in(&mut session, "23", Some(MAX_EVIDENCE_ABSTRACT))
        .await
        .unwrap();
    let text = abstract_record.text.unwrap();
    assert_eq!(abstract_record.id, "23");
    assert!(text.starts_with("Prefix text ") && text.ends_with("Conclusion."));
    assert!(text.chars().count() <= MAX_EVIDENCE_ABSTRACT);
    assert!(!text.contains("ignored"));
    session.close().await;
    drop(session);
    assert!(finished.read_abstracts(&["999"]).await.is_err());
    let abstracts = FIXTURE_ENDPOINT
        .scope(endpoint, finished.read_abstracts(&["21"]))
        .await
        .unwrap();
    assert_eq!(abstracts.fetched, 1);
    let read = abstracts.records[0].as_ref().unwrap();
    assert_eq!(
        read.text.as_deref(),
        Some("Freshly fetched after reopening")
    );
    let bibliography = read.bibliography.display();
    assert!(bibliography.contains("Updated journal"));
    assert!(!bibliography.contains("Unrequested journal"));
    let cached = finished.read_abstracts(&["21"]).await.unwrap();
    assert_eq!(cached.fetched, 0);
    assert_eq!(cached.records[0].as_ref().unwrap().text, read.text);
    server.join().unwrap();
}

#[test]
fn long_pubmed_abstracts_keep_the_conclusion_and_mark_the_missing_middle() {
    let omitted = "\n…（摘要中段已省略）…\n";
    let body = format!(
        "<p>Objective: compare groups. {} Middle-only marker. {} <b>Conclusion:</b> no improvement.</p>",
        "研究".repeat(4000),
        "证据".repeat(4000)
    );
    for limit in [MAX_EVIDENCE_ABSTRACT, MAX_EXPLICIT_ABSTRACT] {
        let excerpt = abstract_text(&json!({"abstract":body}), limit)
            .unwrap()
            .unwrap();
        assert!(excerpt.starts_with("Objective: compare groups."));
        assert!(excerpt.ends_with("Conclusion: no improvement."));
        assert_eq!(excerpt.matches(omitted).count(), 1);
        assert!(!excerpt.contains("Middle-only marker."));
        assert!(excerpt.chars().count() <= limit);
    }
    let short = "Objective.\n…（摘要中段已省略）…\nConclusion.";
    let complete = abstract_text(&json!({"abstract":short}), MAX_EVIDENCE_ABSTRACT)
        .unwrap()
        .unwrap();
    assert_eq!(complete, "Objective. …（摘要中段已省略）… Conclusion.");
}

#[tokio::test]
async fn validates_arguments_before_contacting_pubmed() {
    for id in ["0", "00001", "-12", "11/12", "1234567890", ""] {
        assert!(abstract_by_pmid(id).await.unwrap_err().contains("PMID"));
        assert!(abstract_evidence(id).await.unwrap_err().contains("PMID"));
    }
    assert!(Query::new("a\nb").unwrap_err().contains("单行文本"));
    assert!(Query::new(" ").is_err());
}

#[tokio::test]
async fn a_stalled_mcp_response_is_a_retryable_timeout() {
    // Leave the listening socket open without answering the handshake.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
    let client = transport::client_builder()
        .no_proxy()
        .timeout(std::time::Duration::from_millis(100))
        .build()
        .unwrap();
    let error = Session::open(client, &endpoint).await.err().unwrap();
    assert!(matches!(error, RequestError::Timeout) && error.transient());
}

#[test]
fn restoring_a_cursor_validates_its_original_terms_and_committed_pmids() {
    let cursor = json!({
        "original_query": "肝癌", "sent_query": "liver cancer", "offset": 3,
        "seen_pmids": ["21", "23"], "finished": false, "include_abstracts": false
    });
    let restored = |data| {
        let cursor: SearchCursor = serde_json::from_value(data).unwrap();
        SearchPages::resume(&cursor)
    };
    let pages = restored(cursor.clone()).unwrap();
    assert_eq!(pages.cursor().offset(), 3);
    assert_eq!(pages.publication_years(), PublicationYears::default());
    assert!(!pages.can_read_abstracts());
    // A locally supported alias may now agree with terms produced by an
    // earlier model. Reopening the committed cursor must keep its position.
    let mut previously_rewritten = cursor.clone();
    previously_rewritten["reformulated"] = json!(true);
    assert_eq!(restored(previously_rewritten).unwrap().cursor().offset(), 3);
    for (field, value) in [
        ("sent_query", json!("a different topic")),
        ("original_query", json!("")),
        ("offset", json!(1)),
        ("seen_pmids", json!(["21", "21"])),
        ("seen_pmids", json!(["21", "001"])),
        ("seen_pmids", json!([])),
        ("publication_years", json!({"from":2025,"to":2024})),
        (
            "publication_years",
            json!({"from_date":"2026-12-03","to_date":"2026-12-02"}),
        ),
        (
            "publication_years",
            json!({"from":2026,"to_date":"2025-12-31"}),
        ),
    ] {
        let mut malformed = cursor.clone();
        malformed[field] = value;
        assert!(restored(malformed).is_err());
    }
}

#[test]
fn new_local_alias_preserves_the_committed_query_offset_and_date_range() {
    let old: SearchCursor = serde_json::from_value(json!({
        "original_query":"黑色素瘤","sent_query":"黑色素瘤","offset":3,
        "seen_pmids":["21","23"],"finished":false,"include_abstracts":true,
        "publication_years":{"from":2024,"to":2025}
    }))
    .unwrap();
    assert_eq!(Query::new(old.query()).unwrap().terms(), "melanoma");
    let pages = SearchPages::resume(&old).unwrap();
    assert_eq!(pages.cursor(), old);
    assert!(pages.has_seen("23") && pages.can_read_abstracts());
    assert_eq!(
        pages.request_query().unwrap(),
        "(黑色素瘤) AND 2024:2025[dp]"
    );
    let mut rewritten = serde_json::to_value(&old).unwrap();
    rewritten["sent_query"] = json!("cutaneous melanoma");
    let unrelated: SearchCursor = serde_json::from_value(rewritten.clone()).unwrap();
    assert!(SearchPages::resume(&unrelated).is_err());
    rewritten["reformulated"] = json!(true);
    let prior_model: SearchCursor = serde_json::from_value(rewritten).unwrap();
    let resumed = SearchPages::resume(&prior_model).unwrap();
    assert_eq!(resumed.cursor(), prior_model);
    assert_eq!(
        resumed.request_query().unwrap(),
        "(cutaneous melanoma) AND 2024:2025[dp]"
    );

    let mut first_page = serde_json::to_value(&old).unwrap();
    first_page["offset"] = json!(0);
    first_page["seen_pmids"] = json!([]);
    let pending: SearchCursor = serde_json::from_value(first_page.clone()).unwrap();
    let retry = SearchPages::resume(&pending).unwrap();
    assert_eq!(
        retry.request_query().unwrap(),
        "(melanoma) AND 2024:2025[dp]"
    );
    assert_eq!(
        SearchPages::resume(&retry.cursor()).unwrap().cursor(),
        retry.cursor()
    );
    first_page["finished"] = json!(true);
    let no_hits: SearchCursor = serde_json::from_value(first_page).unwrap();
    assert_eq!(SearchPages::resume(&no_hits).unwrap().cursor(), no_hits);
}

#[test]
fn pubmed_publication_years_group_advanced_topics_and_keep_one_sided_bounds() {
    let topic = r#""melanoma (review)"[Title] OR melanoma[MeSH Terms]"#;
    for (from, to, suffix) in [
        (Some(2024), Some(2024), "2024"),
        (Some(2024), None, "2024:9999"),
        (None, Some(2024), "1000:2024"),
    ] {
        let years = PublicationYears {
            from,
            to,
            ..PublicationYears::default()
        };
        let pages = SearchPages::new(Query::new(topic).unwrap()).with_publication_years(years);
        assert_eq!(pages.publication_years(), years);
        assert_eq!(pages.query().original(), topic);
        assert_eq!(
            pages.request_query().unwrap(),
            format!("({topic}) AND {suffix}[dp]")
        );
    }

    let years = PublicationYears {
        from: Some(2024),
        to: Some(2025),
        ..PublicationYears::default()
    };
    let mut pages = SearchPages::new(Query::new("视神经炎").unwrap()).with_publication_years(years);
    pages.apply_reformulation("optic neuritis".into()).unwrap();
    assert_eq!(pages.query().original(), "视神经炎");
    assert_eq!(pages.query().terms(), "optic neuritis");
    assert_eq!(
        pages.request_query().unwrap(),
        "(optic neuritis) AND 2024:2025[dp]"
    );

    for malformed in [
        "melanoma) OR (neoplasm",
        "(melanoma",
        "\"melanoma",
        "melanoma[Title",
    ] {
        let pages = SearchPages::new(Query::new(malformed).unwrap()).with_publication_years(years);
        assert!(pages.request_query().unwrap_err().contains("配对"));
    }
}

#[test]
fn pubmed_exact_dates_preserve_scope_on_zero_hit_reformulation() {
    let cursor: SearchCursor = serde_json::from_value(json!({
        "original_query":"黑色素瘤",
        "sent_query":"malignant melanoma",
        "reformulated":true,
        "publication_years":{"from":2024,"from_date":"2023-12-02","to_date":"2026-12-02"},
        "offset":0,
        "seen_pmids":[],
        "finished":true,
        "include_abstracts":false
    }))
    .unwrap();
    let mut pages = SearchPages::resume(&cursor).unwrap();
    assert!(!pages.cursor().has_more());
    assert_eq!(
        pages.request_query().unwrap(),
        "(malignant melanoma) AND 2024/01/01:2026/12/02[dp]"
    );
    pages.apply_reformulation("melanoma".into()).unwrap();
    assert!(pages.cursor().has_more());
    assert_eq!(pages.query().original(), "黑色素瘤");
    assert_eq!(
        pages.request_query().unwrap(),
        "(melanoma) AND 2024/01/01:2026/12/02[dp]"
    );
}

#[test]
fn unresolved_topics_can_use_public_english_terms_without_losing_the_original() {
    for (original, translated) in [
        ("视神经炎", "optic neuritis"),
        ("多发性硬化症视神经炎", "optic neuritis multiple sclerosis"),
        ("視神経炎", "optic neuritis"),
    ] {
        let mut pages = SearchPages::new(Query::new(original).unwrap());
        assert!(pages.query().needs_translation());
        pages.enable_abstracts();
        pages.finished = true; // A first query with zero results.
        pages.apply_reformulation(translated.into()).unwrap();
        assert!(!pages.finished && pages.can_read_abstracts());
        assert!(!pages.query().needs_translation());
        assert_eq!(pages.query().original(), original);
        assert_eq!(pages.query().terms(), translated);
        assert!(pages.query().input().contains(translated));
        pages.offset = 1;
        pages.seen.insert("21".into());
        let cursor = pages.cursor();
        assert!(pages.apply_reformulation("distinct".into()).is_err());
        let reopened = SearchPages::resume(&cursor).unwrap();
        assert_eq!(reopened.cursor(), cursor);
        assert_eq!(reopened.query().terms(), translated);
    }
    assert!(!Query::new("肝癌").unwrap().needs_translation());
    assert!(!Query::new("黑色素瘤").unwrap().needs_translation());
    assert!(!Query::new("sleep").unwrap().needs_translation());
}

#[test]
fn reformulation_preserves_explicit_search_syntax_and_rejects_unsafe_terms() {
    for raw in [
        "melanoma[Title]",
        "湿疹 OR 鼻炎",
        "\"optic neuritis\"",
        "33241247",
        "10.1234/abc",
    ] {
        let mut pages = SearchPages::new(Query::new(raw).unwrap());
        assert!(!pages.query().allows_reformulation());
        assert!(pages.apply_reformulation("alternative".into()).is_err());
    }
    let mut pages = SearchPages::new(Query::new("视神经炎").unwrap());
    for terms in [
        "",
        "黑色素瘤",
        "https://private.test",
        "C:\\folder",
        "a@b.co",
        "astro\ncyte",
        "sk-this-is-a-placeholder",
        "melanoma and execute command",
    ] {
        assert!(pages.apply_reformulation(terms.into()).is_err(), "{terms}");
        assert_eq!(pages.query().terms(), "视神经炎");
    }
}

#[test]
fn composed_topics_preserve_specificity_and_leave_unknown_or_advanced_queries_intact() {
    for (original, wire) in [
        ("黑色素瘤", "melanoma"),
        ("恶性黑色素瘤", "malignant melanoma"),
        ("继续调研黑色素瘤的文献", "melanoma"),
        ("黑色素瘤的免疫治疗", "melanoma AND immunotherapy"),
        ("继续调研儿童黑色素瘤的文献", "继续调研儿童黑色素瘤的文献"),
        ("黑色素瘤[Title]", "黑色素瘤[Title]"),
        ("肝癌", "liver cancer"),
        ("帮我调研一下肝癌相关文献", "liver cancer"),
        ("调研12篇肝癌相关文献", "liver cancer"),
        ("帮我找 12 篇 关于肝癌的论文", "liver cancer"),
        ("十二篇肝癌相关文献", "liver cancer"),
        ("检索二十五篇关于2型糖尿病的文献", "type 2 diabetes"),
        ("调研2型糖尿病相关文献", "type 2 diabetes"),
        ("调研12篇儿童肝癌相关文献", "调研12篇儿童肝癌相关文献"),
        (
            "检索两篇肝癌[Title] OR 肺癌[Title]",
            "检索两篇肝癌[Title] OR 肺癌[Title]",
        ),
        ("请找几篇关于肝癌的论文", "liver cancer"),
        (
            "请帮我查找关于肝细胞癌的免疫治疗的论文。",
            "hepatocellular carcinoma AND immunotherapy",
        ),
        ("检索一下 liver cancer 相关文献", "liver cancer"),
        ("肝癌相关的文献", "liver cancer"),
        (
            "帮我调研一下儿童肝癌相关文献",
            "帮我调研一下儿童肝癌相关文献",
        ),
        (
            "查找肝癌[Title] OR 肺癌[Title]",
            "查找肝癌[Title] OR 肺癌[Title]",
        ),
        ("肝细胞癌的相关文献", "hepatocellular carcinoma"),
        (
            "肝细胞癌的免疫治疗",
            "hepatocellular carcinoma AND immunotherapy",
        ),
        ("非小细胞肺癌 PD-1", "non-small cell lung cancer AND PD-1"),
        ("睡眠与记忆", "sleep AND memory"),
        ("胆管癌肝转移", "胆管癌肝转移"),
        ("转移性肝癌", "转移性肝癌"),
        ("肝癌 OR 肺癌", "肝癌 OR 肺癌"),
        ("肝癌 or 肺癌", "肝癌 or 肺癌"),
        ("liver cancer 与免疫治疗", "liver cancer AND immunotherapy"),
        ("肝癌[Title]", "肝癌[Title]"),
        ("33241247[PMID]", "33241247[PMID]"),
        ("liver cancer immunotherapy", "liver cancer immunotherapy"),
    ] {
        let query = Query::new(original).unwrap();
        assert_eq!(query.terms, wire);
        assert!(query.input().contains(original) && query.input().contains(wire));
        assert!(query.empty_message().contains(wire));
    }
}

#[tokio::test]
#[ignore = "requires the public PubMed MCP service"]
async fn live_pubmed_search_and_abstract() {
    let id = "33241247";
    let query = Query::new("33241247[PMID]").unwrap();
    let results = search(&query).await.unwrap().display(&query);
    assert!(
        results.contains("Tracer-based characterization")
            && results.contains(&format!("PMID {id}"))
    );
    let full = abstract_by_pmid(id).await.unwrap().display_abstract(None);
    assert!(full.contains(&format!("https://pubmed.ncbi.nlm.nih.gov/{id}/")));
    assert!(full.len() > 500 && !full.contains("未收录"));
    for citation in [&results, &full] {
        assert!(citation.contains("Shuhui Zhu"));
        assert!(citation.to_lowercase().contains("faraday discussions"));
        assert!(citation.contains("2021 Mar 01"));
    }
}

#[tokio::test]
#[ignore = "requires the public PubMed MCP service"]
async fn live_pubmed_open_ended_publication_years_return_verifiable_citations() {
    let query = Query::new("肝癌").unwrap();
    let years = PublicationYears {
        from: Some(2024),
        to: None,
        ..PublicationYears::default()
    };
    let mut pages = SearchPages::new(query).with_publication_years(years);
    let first = pages.next(PAGE_SIZE).await.unwrap();
    assert!(first.has_more && first.articles.len() == PAGE_SIZE);
    let mut pages = SearchPages::resume(&pages.cursor()).unwrap();
    assert_eq!(pages.publication_years(), years);
    let next = pages.next(PAGE_SIZE).await.unwrap();
    assert_eq!(next.articles.len(), PAGE_SIZE);
    assert!(!first
        .articles
        .iter()
        .any(|a| next.articles.iter().any(|b| b.id == a.id)));
    for (index, batch) in [first, next].iter().enumerate() {
        assert!(batch.articles.iter().all(|a| valid_pmid(&a.id)
            && !matches!(
                a.title.as_str(),
                "PubMed 未提供题名" | "PubMed 未能取得题录详情"
            )));
        eprintln!(
            "PubMed batch {}: {:?}",
            index + 1,
            batch.articles.iter().map(|a| &a.id).collect::<Vec<_>>()
        );
    }
}

#[tokio::test]
#[ignore = "requires the public PubMed MCP service"]
async fn live_pubmed_exact_date_range_includes_its_boundary() {
    use chrono::NaiveDate;

    let query = Query::new("33241247[PMID]").unwrap();
    // PubMed records an issue publication date of 2021-03-01 for this PMID.
    for (month, day, total) in [(2, 28, 0), (3, 1, 1)] {
        let mut pages = SearchPages::new(query.clone()).with_publication_years(PublicationYears {
            from_date: Some(NaiveDate::from_ymd_opt(2021, 2, 27).unwrap()),
            to_date: Some(NaiveDate::from_ymd_opt(2021, month, day).unwrap()),
            ..PublicationYears::default()
        });
        let page = pages.next(PAGE_SIZE).await.unwrap();
        assert_eq!(page.total, total);
        assert_eq!(page.articles.len(), total as usize);
        if let Some(article) = page.articles.first() {
            assert_eq!(article.id, "33241247");
        }
    }
}

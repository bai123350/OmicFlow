use super::*;
use serde_json::json;

fn unscoped_rows(
    value: &Value,
    seed_id: &str,
    seed_year: Option<u64>,
    direction: RelationDirection,
) -> Result<CitationBatch, String> {
    rows(
        value,
        seed_id,
        seed_year,
        direction,
        super::super::PublicationYears::default(),
    )
}

#[test]
fn canonical_seed_must_match_the_resolved_external_identifier() {
    for invalid in [
        "https://localhost/W123",
        "http://openalex.org/W123",
        "https://openalex.org/W1?key=x",
        "https://openalex.org@elsewhere.test/W1",
        "https://doi.org/10.1234/paper#section",
        "https://doi.org/10.1234/../other",
        "https://pubmed.ncbi.nlm.nih.gov/00012/",
        "https://pubmed.ncbi.nlm.nih.gov/12/abstract",
        "file:///W123",
    ] {
        assert!(!citation_seed_supported(invalid), "{invalid}");
    }
    let identity = json!({"id":"https://openalex.org/W12","ids":{
        "doi":"https://doi.org/10.1234/Paper","pmid":"https://pubmed.ncbi.nlm.nih.gov/15"}});
    for url in [
        "https://openalex.org/W12",
        "https://pubmed.ncbi.nlm.nih.gov/15/",
        "https://doi.org/10.1234/paper",
    ] {
        assert_eq!(
            Seed::parse(url).unwrap().verified_work(&identity).unwrap(),
            "W12"
        );
    }
    for other in [
        "https://pubmed.ncbi.nlm.nih.gov/12/",
        "https://doi.org/10.1234/other",
        "https://openalex.org/W13",
    ] {
        assert!(Seed::parse(other)
            .unwrap()
            .verified_work(&identity)
            .is_err());
    }
}

#[test]
fn filters_self_links_duplicates_and_binds_neighbor_metadata_to_real_ids() {
    let hit = json!({"id":"https://openalex.org/W20", "title":"<b>Sample</b>", "doi":"https://doi.org/10.1234/abc",
        "publication_year":2021, "ids":{"pmid":"https://pubmed.ncbi.nlm.nih.gov/123"}});
    let data = json!({"results":[{"id":"https://openalex.org/W10"}, hit, hit,
        {"id":"https://openalex.org/W30", "title":"Second", "doi":"https://othersite.test/path",
         "ids":{"pmid":"https://othersite.test/123"}}]});
    let parse = |data: &Value| unscoped_rows(data, "W10", None, RelationDirection::References);
    let found = parse(&data).unwrap().records;
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].record.title, "Sample");
    assert_eq!(found[0].record.url, "https://doi.org/10.1234/abc");
    assert_eq!(found[0].record.detail.as_deref(), Some("2021"));
    assert_eq!(found[0].pmid.as_deref(), Some("123"));
    assert_eq!(found[1].record.url, "https://openalex.org/W30");
    assert_eq!(found[1].pmid, None);
    let empty = parse(&json!({"results":[]})).unwrap();
    assert!(empty.records.is_empty() && empty.pending_checks.is_empty() && empty.error.is_none());
    for invalid in [
        json!({}),
        json!({"results":[{"id":"https://openalex.org/W5"}]}),
        json!({"results":vec![hit; 6]}),
    ] {
        assert!(parse(&invalid).is_err());
    }
}

#[tokio::test]
async fn both_directions_keep_success_when_the_other_direction_is_rate_limited() {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let endpoint = format!("http://{}/works", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let mut filters = Vec::new();
        for n in 0..3 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let url = Url::parse(&format!(
                "http://localhost{}",
                line.split_whitespace().nth(1).unwrap()
            ))
            .unwrap();
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
            }
            let params: std::collections::HashMap<_, _> = url.query_pairs().collect();
            let (status, body) = if n == 0 {
                assert_eq!(url.path(), "/works/pmid:15");
                (
                    "200 OK",
                    json!({"id":"https://openalex.org/W12","ids":{"pmid":"https://pubmed.ncbi.nlm.nih.gov/15"}}),
                )
            } else {
                assert_eq!(url.path(), "/works");
                assert_eq!(params["per_page"], "5");
                assert!(params["select"]
                    .split(',')
                    .any(|field| field == "is_retracted"));
                let filter = params["filter"].as_ref();
                filters.push(filter.to_owned());
                match filter {
                    "cites:W12" => ("200 OK", json!({"results":[]})),
                    "cited_by:W12" => ("429 Too Many Requests", json!({})),
                    _ => panic!("Unexpected filter {filter}"),
                }
            };
            let body = body.to_string();
            write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
        filters.sort();
        assert_eq!(filters, ["cited_by:W12", "cites:W12"]);
    });
    let graph = CITATION_FIXTURE_ENDPOINT
        .scope(
            endpoint,
            crate::research::sources::expand_mounted_citations_in_years(
                "https://pubmed.ncbi.nlm.nih.gov/15/",
                CitationDirection::Both,
                super::super::PublicationYears::default(),
            ),
        )
        .await
        .unwrap();
    let cited_by = graph.cited_by.unwrap();
    assert!(cited_by.records.is_empty() && cited_by.error.is_none());
    assert!(graph.references.unwrap().error.unwrap().contains("429"));
    server.join().unwrap();
}

#[test]
fn precise_openalex_citation_period_excludes_unconfirmed_and_future_days() {
    let years = super::super::PublicationYears {
        from_date: chrono::NaiveDate::from_ymd_opt(2023, 12, 2),
        to_date: chrono::NaiveDate::from_ymd_opt(2026, 12, 2),
        ..super::super::PublicationYears::default()
    };
    let data = json!({"results":[
        {"id":"https://openalex.org/W1","title":"Boundary","publication_year":2026,
         "publication_date":"2026-12-02","publication_date_precision":"day"},
        {"id":"https://openalex.org/W2","title":"Beyond boundary","publication_year":2026,
         "publication_date":"2026-12-03","publication_date_precision":"day"},
        {"id":"https://openalex.org/W3","title":"Year overlaps lower boundary","publication_year":2023,
         "publication_date":"2023-01-01","publication_date_precision":"year"},
        {"id":"https://openalex.org/W4","title":"Unknown precision","publication_year":2024,
         "publication_date":"2024-01-01"},
        {"id":"https://openalex.org/W5","title":"Full year within scope","publication_year":2024,
         "publication_date":"2024-01-01","publication_date_precision":"year"}
    ]});
    let batch = rows(&data, "W10", None, RelationDirection::CitedBy, years).unwrap();
    let ids: Vec<_> = batch
        .records
        .iter()
        .map(|row| row.record.id.as_str())
        .collect();
    assert_eq!(ids, ["W1", "W5"]);
}

#[test]
fn openalex_citation_neighbors_exclude_confirmed_retractions() {
    let data = json!({"results":[
        {"id":"https://openalex.org/W10","title":"Seed"},
        {"id":"https://openalex.org/W12","title":"Duplicate without a flag"},
        {"id":"https://openalex.org/W13","title":"No retraction information"},
        {"id":"https://openalex.org/W12","title":"Retracted work","is_retracted":true},
        {"id":"https://openalex.org/W14","title":"Unflagged work","is_retracted":false}
    ]});
    let batch = unscoped_rows(&data, "W10", None, RelationDirection::References).unwrap();
    let ids: Vec<_> = batch
        .records
        .iter()
        .map(|row| row.record.id.as_str())
        .collect();
    assert_eq!(ids, ["W13", "W14"]);
    assert_eq!(batch.excluded_retracted, 1);
    assert!(batch.pending_checks.is_empty());
    assert!(batch.error.is_none());
}

#[test]
fn checks_reversed_years_but_keeps_same_year_and_unknown_year() {
    let mut items = Vec::new();
    for (id, year) in [
        ("W1", json!(2021)),
        ("W2", json!(2022)),
        ("W3", json!(2023)),
        ("W4", Value::Null),
        ("W5", json!(9999)),
    ] {
        items.push(
            json!({"id":format!("https://openalex.org/{id}"),"title":id,"publication_year":year}),
        );
    }
    let page = json!({"results":items});
    for (dir, withheld, year) in [
        (RelationDirection::References, "W3", 2023),
        (RelationDirection::CitedBy, "W1", 2021),
    ] {
        let batch = unscoped_rows(&page, "W10", Some(2022), dir).unwrap();
        assert_eq!(batch.records.len(), 4);
        assert!(batch.error.is_none());
        assert!(batch.records.iter().all(|r| r.record.id != withheld));
        assert_eq!(batch.pending_checks.len(), 1);
        let check = &batch.pending_checks[0];
        assert_eq!(check.reason, CitationCheckReason::YearOrder);
        assert_eq!(check.title, withheld);
        assert_eq!(check.seed_year, Some(2022));
        assert_eq!(check.related_year, Some(year));
        let missing = unscoped_rows(&page, "W10", None, dir).unwrap();
        assert!(missing.pending_checks.is_empty());
        assert_eq!(missing.records.len(), 5);
    }
}

fn merged_work() -> Value {
    let mut locations = Vec::new();
    for suffix in ["caac.70090", "caac.21660"] {
        locations.push(json!({"doi":format!("https://doi.org/10.3322/{suffix}"),"version":"publishedVersion","is_published":true,"source":{"type":"journal","id":"https://openalex.org/S126094547"}}));
    }
    for id in ["33538338", "42417444"] {
        locations.push(json!({"id":format!("pmid:{id}"),"landing_page_url":format!("https://pubmed.ncbi.nlm.nih.gov/{id}"),"version":"publishedVersion","is_published":true,"source":{"type":"repository"}}));
    }
    json!({"id":"https://openalex.org/W3128646645","doi":"https://doi.org/10.3322/caac.70090","title":"Global Cancer Statistics 2020","publication_year":2021,"locations":locations})
}

#[test]
fn treats_a_multiple_publication_identity_as_pending_even_when_its_work_year_looks_consistent() {
    let merged = merged_work();
    assert!(Seed::parse("https://openalex.org/W3128646645")
        .unwrap()
        .verified_work(&merged)
        .unwrap_err()
        .contains("种子文献身份待核"));
    let page = unscoped_rows(
        &json!({"results":[merged]}),
        "W4323665841",
        Some(2023),
        RelationDirection::References,
    )
    .unwrap();
    assert!(page.records.is_empty() && page.error.is_none());
    let pending = &page.pending_checks[0];
    assert_eq!(pending.reason, CitationCheckReason::ConflictingIdentifiers);
    assert_eq!(pending.url, "https://openalex.org/W3128646645");
    assert_eq!(pending.related_year, Some(2021));
    for (loc, field, value) in [
        (1, "version", "submittedVersion"),
        (2, "id", "pmid:42417444"),
    ] {
        let mut work = merged.clone();
        work["locations"][loc][field] = json!(value);
        assert!(!conflicting_identifiers(&work));
    }
    let mut work = merged.clone();
    work["locations"][1]["source"]["id"] = json!("https://openalex.org/S2");
    assert!(!conflicting_identifiers(&work));
    let mut work = merged;
    work["locations"][1]["source"]["type"] = json!("repository");
    assert!(!conflicting_identifiers(&work));
}

#[tokio::test]
#[ignore = "requires the public OpenAlex API"]
async fn live_openalex_merged_globocan_record_is_excluded_from_the_2023_bibliography() {
    let graph = expand(
        "https://pubmed.ncbi.nlm.nih.gov/36968098/",
        CitationDirection::References,
        super::super::PublicationYears::default(),
    )
    .await
    .unwrap();
    let batch = graph.references.unwrap();
    assert!(batch.error.is_none());
    assert!(!batch.records.is_empty());
    assert!(batch
        .records
        .iter()
        .all(|r| r.record.url != "https://doi.org/10.3322/caac.70090"));
    eprintln!(
        "References returned: {}; pending: {}",
        batch.records.len(),
        batch.pending_checks.len()
    );
    for check in batch.pending_checks {
        eprintln!(
            "Pending {:?}: {} {:?} -> {:?}",
            check.reason, check.url, check.seed_year, check.related_year
        );
    }
    // If OpenAlex separates its two records in the future, the assertion above
    // still checks that the later publication is absent from the earlier paper.
}

#[tokio::test]
#[ignore = "requires the public OpenAlex API"]
async fn live_openalex_both_directions() {
    let graph = expand(
        "https://doi.org/10.7717/peerj.4375",
        CitationDirection::Both,
        super::super::PublicationYears::default(),
    )
    .await
    .unwrap();
    for batch in [graph.references.unwrap(), graph.cited_by.unwrap()] {
        assert!(batch.error.is_none());
        assert!(!batch.records.is_empty() && batch.records.len() <= LIMIT);
        for hit in batch.records {
            assert!(citation_seed_supported(&hit.record.url));
            eprintln!("{} {} {}", hit.record.id, hit.record.url, hit.record.title);
        }
    }
}

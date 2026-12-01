use super::*;
use serde_json::json;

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
    let found = rows(&data, "W10").unwrap();
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].record.title, "Sample");
    assert_eq!(found[0].record.url, "https://doi.org/10.1234/abc");
    assert_eq!(found[0].record.detail.as_deref(), Some("2021"));
    assert_eq!(found[0].pmid.as_deref(), Some("123"));
    assert_eq!(found[1].record.url, "https://openalex.org/W30");
    assert_eq!(found[1].pmid, None);
    assert!(rows(&json!({"results":[]}), "W10").unwrap().is_empty());
    for invalid in [
        json!({}),
        json!({"results":[{"id":"https://openalex.org/W5"}]}),
        json!({"results":vec![hit; 6]}),
    ] {
        assert!(rows(&invalid, "W10").is_err());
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
            crate::research::sources::expand_mounted_citations(
                "https://pubmed.ncbi.nlm.nih.gov/15/",
                CitationDirection::Both,
            ),
        )
        .await
        .unwrap();
    let cited_by = graph.cited_by.unwrap();
    assert!(cited_by.records.is_empty() && cited_by.error.is_none());
    assert!(graph.references.unwrap().error.unwrap().contains("429"));
    server.join().unwrap();
}

#[tokio::test]
#[ignore = "requires the public OpenAlex API"]
async fn live_openalex_both_directions() {
    let graph = expand(
        "https://doi.org/10.7717/peerj.4375",
        CitationDirection::Both,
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

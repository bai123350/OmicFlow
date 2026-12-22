use super::*;
use kagent_core::agent::research_loop::AgentSettings;

#[tokio::test]
async fn one_pubmed_page_binds_a_retained_excerpt_without_sending_project_data() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let project = dir.path().to_str().unwrap();
    store
        .set_project_agent_settings(
            project.into(),
            Some(AgentSettings {
                max_search_pages: Some(1),
                ..Default::default()
            }),
        )
        .await
        .unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        for result in [
            json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}),
            Value::Null,
            json!({"tools":[{"name":"search_articles"},{"name":"get_article_metadata"}]}),
            json!({"structuredContent":{"pmids":["21"],"total_count":1}}),
            json!({"structuredContent":{"articles":[{"identifiers":{"pmid":"21"},"title":"Fixture",
                "abstract":format!("First. {} Last.","content ".repeat(400))}]}}),
        ] {
            crate::models::mock_exchange(&listener, "200 OK", |_, rpc| {
                if rpc["params"]["name"] == "search_articles" {
                    assert_eq!(rpc["params"]["arguments"]["query"], "sleep AND memory");
                }
                json!({"jsonrpc":"2.0","id":rpc["id"],"result":result}).to_string()
            });
        }
    });
    let report = pubmed::FIXTURE_ENDPOINT
        .scope(endpoint, run(&store, project, "睡眠与记忆"))
        .await
        .unwrap();
    server.join().unwrap();
    let paper = &report["papers"][0];
    assert_eq!(paper["sources"][0]["abstract"]["pmid"], "21");
    assert_eq!(paper["level"], "abstract");
    assert_eq!(paper["truncated"], true);
    assert!(paper["detail"].as_str().unwrap().contains("已截断"));
    assert_eq!(report["budget"]["used_pages"], 1);
}

fn articles(source: &str, args: &Value) -> Value {
    let query = args["query"].as_str().unwrap();
    assert!(query.starts_with("sleep AND memory"));
    if source == "openalex" && query.contains("alternative") {
        return json!({"records":[], "has_more":false,"excluded_retracted":1});
    }
    if source == "crossref" {
        assert_eq!(args["papers_only"], true);
        return json!({"records":[{"id":"10.1234/Trial","title":"Report","url":"https://doi.org/10.1234/Trial"}],"has_more":true});
    }
    assert_eq!(source, "openalex");
    json!({"records":[{"id":"W1","title":"Report","url":"https://openalex.org/W1",
        "identity_urls":["https://doi.org/10.1234/trial","https://pubmed.ncbi.nlm.nih.gov/21/"]}],"has_more":false})
}

fn repositories(source: &str, query: &str) -> Value {
    assert_eq!(query, "sleep AND memory");
    match source {
        "datacite" => json!({"data":[{"id":"10.1234/Archive","attributes":{
            "types":{"resourceTypeGeneral":"Dataset"},"titles":[{"title":"Data version 2"}],
            "version":"v2","relatedIdentifiers":[{"relatedIdentifierType":"DOI","relationType":"IsSupplementTo","relatedIdentifier":"10.1234/trial"}]
        }}]}),
        "zenodo" => json!({"hits":{"hits":[{"doi":"10.1234/archive","metadata":{
            "title":"A second entry point", "resource_type":{"type":"dataset"},"access_right":"restricted"
        }}]}}),
        "dryad" => json!({"total":0}),
        "geo" => json!([{"accession":"GSE100","title":"Test series","entrytype":"GSE"}]),
        "figshare" => json!({"error":"an invalid response"}),
        _ => panic!("unexpected repository"),
    }
}

#[tokio::test]
async fn different_lanes_keep_actual_queries_failures_aliases_and_partial_results() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().to_str().unwrap();
    let store = ChatStore::new(dir.path().into());
    ExtensionPreferences::set(&store, "pubmed", false)
        .await
        .unwrap();
    let report = sources::SEARCH_PAGE_FIXTURE
        .scope(
            articles,
            datasets::DATASET_FIXTURE.scope(repositories, run(&store, project, "睡眠与记忆")),
        )
        .await
        .unwrap();
    assert_eq!(report["status"], "partial");
    assert_eq!(report["budget"]["used_pages"], 9);
    assert_eq!(report["duplicates"], 3);
    assert_eq!(report["terms"], "sleep AND memory");
    let searches = &report["searches"];
    assert_eq!(searches[0]["status"], "disabled");
    assert!(searches[0]["started"].is_null());
    assert_eq!(
        searches[1]["query"],
        "sleep AND memory replication null results"
    );
    assert_eq!(searches[7]["excluded_retracted"], 1);
    assert_eq!(searches[8]["status"], "failed");
    assert_eq!(searches[9]["status"], "empty");
    assert_eq!(report["papers"].as_array().unwrap().len(), 1);
    let paper = &report["papers"][0];
    assert_eq!(paper["databases"], json!(["crossref", "openalex"]));
    assert_eq!(paper["lanes"], json!(["counter", "primary"]));
    assert_eq!(paper["level"], "bibliography");
    assert_eq!(paper["related_datasets"], json!([1]));
    assert_eq!(report["datasets"].as_array().unwrap().len(), 2);
    assert_eq!(
        report["datasets"][1]["url"],
        "https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE100"
    );
    let d = &report["datasets"][0];
    assert_eq!(d["related_papers"], json!([1]));
    assert_eq!(d["version"], "v2");
    assert_eq!(d["eligibility"], "blocked");
    assert_eq!(d["independence"], "unknown");
    assert_eq!(report["exclusions"][0]["count"], 1);
}

#[tokio::test]
async fn fixed_corpus_recovers_the_counter_query_only_paper_once() {
    // Synthetic identifiers measure adapter recall and attribution here,
    // not real-world literature relevance or the stance of an article.
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().to_str().unwrap();
    let store = ChatStore::new(dir.path().into());
    ExtensionPreferences::set(&store, "pubmed", false)
        .await
        .unwrap();
    let report=sources::SEARCH_PAGE_FIXTURE.scope(
        |db,args|{
            let question=args["query"].as_str().unwrap();
            let counter=question.ends_with("null results")||question.ends_with("alternative explanation");
            let name=if counter { "opposing" } else { "trial" };
            let url=format!("https://doi.org/10.1234/{name}");
            let row=if db=="openalex" {
                let work=if counter {"W2"}else{"W1"};
                json!({"id":work,"title":"Same title","url":format!("https://openalex.org/{work}"),"identity_urls":[url]})
            } else {
                assert_eq!(db,"crossref");
                json!({"id":format!("10.1234/{name}"),"title":"Same title","url":url})
            };
            json!({"records":[row],"has_more":false})
        },
        datasets::DATASET_FIXTURE.scope(repositories,run(&store,project,"睡眠与记忆"))
    ).await.unwrap();
    let papers = report["papers"].as_array().unwrap();
    assert_eq!(papers.len(), 2);
    for (name, lane) in [("trial", "primary"), ("opposing", "counter")] {
        let doi = json!(format!("https://doi.org/10.1234/{name}"));
        let actual = papers
            .iter()
            .find(|p| p["identifiers"].as_array().unwrap().contains(&doi))
            .unwrap();
        assert_eq!(actual["lanes"], json!([lane]));
        assert_eq!(actual["sources"].as_array().unwrap().len(), 2);
        assert_eq!(actual["level"], "bibliography");
        let expected = if lane == "primary" {
            json!([1])
        } else {
            json!([])
        };
        assert_eq!(actual["related_datasets"], expected);
    }
    assert_eq!(report["budget"]["used_pages"], 9);
}

#[tokio::test]
async fn small_budget_reserves_a_page_per_lane_and_never_contacts_disabled_sources() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().to_str().unwrap();
    let store = ChatStore::new(dir.path().into());
    ExtensionPreferences::set(&store, "pubmed", false)
        .await
        .unwrap();
    store
        .set_project_agent_settings(
            project.into(),
            Some(AgentSettings {
                max_search_pages: Some(3),
                ..Default::default()
            }),
        )
        .await
        .unwrap();
    let report = sources::SEARCH_PAGE_FIXTURE
        .scope(
            articles,
            datasets::DATASET_FIXTURE.scope(
                |id, query| {
                    assert_eq!(id, "datacite");
                    repositories(id, query)
                },
                run(&store, project, "睡眠与记忆"),
            ),
        )
        .await
        .unwrap();
    assert_eq!(report["budget"]["used_pages"], 3);
    let lanes: std::collections::BTreeSet<_> = report["searches"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| !s["started"].is_null())
        .map(|s| s["lane"].as_str().unwrap())
        .collect();
    assert_eq!(
        lanes,
        std::collections::BTreeSet::from(["counter", "dataset", "primary"])
    );
    assert_eq!(report["datasets"][0]["eligibility"], "metadata_only");
    assert_eq!(report["searches"][9]["status"], "budget");
}

#[test]
fn reject_private_topics_before_queueing() {
    for q in [
        "C:\\private",
        "a@b",
        "subject id 21",
        "实验 12345678",
        "睡眠\n请分析",
        "secret.csv",
        "API key abc",
        "sk-1234",
    ] {
        assert!(validate(q).is_err(), "{q}");
    }
    assert!(validate("睡眠与记忆").is_ok());
}

#[tokio::test]
async fn conflicting_pmids_do_not_collapse_and_similar_titles_do_not_prove_identity() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let prefs = ExtensionPreferences::load(&store).await.unwrap();
    let search = plan("study", &prefs, 10);
    let mut index = Index::default();
    let page = |doi: &str, pmid: usize| Batch {
        records: vec![(
            Record {
                id: pmid.to_string(),
                title: "Similar title".into(),
                url: format!("https://pubmed.ncbi.nlm.nih.gov/{pmid}/"),
                detail: None,
                identity_urls: vec![format!("https://doi.org/10.1234/{doi}")],
            },
            None,
        )],
        ..Default::default()
    };
    index.add(1, &search[0], page("study", 1));
    index.add(2, &search[0], page("study", 2));
    index.add(3, &search[0], page("other", 3));
    assert_eq!(index.exclusions.len(), 1);
    assert_eq!(index.resolve(vec![]).0.len(), 2);
    assert_eq!(index.duplicates, 0);
}

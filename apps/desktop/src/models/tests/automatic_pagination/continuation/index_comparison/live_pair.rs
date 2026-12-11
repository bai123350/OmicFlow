//! Run with `cargo test --locked -p kagent-desktop live_pubmed_crossref_topic_pair -- --ignored --nocapture`.
//! Only the routing model is scripted. The disposable chat uses the public search adapters.
use super::*;
use kagent_core::agent::research_loop::{ResearchToolStatus, SearchKind, SearchStatus};

#[tokio::test]
#[ignore = "queries public PubMed MCP and Crossref, using a loopback routing model"]
async fn live_pubmed_crossref_topic_pair() {
    let review = configured(2).await;
    let question = "请只用 PubMed 和 Crossref 检索 2015 至 2020 年关于 article processing charges in open access journals 的文献，总共只要7篇。只列题录。";
    let route = r#"{"action":"research","tool":{"name":"pubmed_search","query":"article processing charges in open access journals"}}"#;
    let model = review.model(vec![route]);
    // run_turn leaves both public endpoints intact. send() replaces the PubMed endpoint.
    let (turn, snapshots) = DATABASE_EVENTS
        .scope(RefCell::default(), async {
            let turn = tokio::time::timeout(
                Duration::from_secs(90),
                review.run_turn(question, FIRST, None, None),
            )
            .await
            .expect("public bibliography deadline exceeded")
            .expect("desktop research turn failed");
            (turn, DATABASE_EVENTS.with(RefCell::take))
        })
        .await;
    let run = turn.agent_run.expect("missing run receipt");
    let tool = turn.research_tool.expect("missing research tool receipt");
    let searches = &tool.database_searches;
    let last = snapshots.last().expect("missing live database coverage");
    assert_eq!(last["active_search"], Value::Null);
    assert_eq!(last["database_searches"], json!(searches));
    assert_eq!(
        searches.len(),
        2,
        "expected only the two requested topic searches: {searches:?}"
    );
    for database in ["pubmed", "crossref"] {
        assert!(
            snapshots.iter().any(|snapshot| snapshot["active_search"]
                == json!({"database":database, "kind":"topic"})),
            "the live execution never identified {database} as an active topic search"
        );
        let row = searches
            .iter()
            .find(|row| row.database == database && row.kind == SearchKind::Topic)
            .unwrap_or_else(|| panic!("missing {database} topic search: {searches:?}"));
        assert_eq!(
            row.status,
            SearchStatus::Succeeded,
            "{database}: {:?}",
            row.reason
        );
        assert_eq!(row.pages_read, 1, "{database}: {row:?}");
        assert!(row.returned > 0, "{database} returned no records");
        assert!(
            tool.source_providers.iter().any(|source| {
                source.id > 0 && source.providers.iter().any(|id| id == database)
            }),
            "no retained paper credits {database}"
        );
        eprintln!(
            "{database} topic: {} page, {} records returned, {} added",
            row.pages_read, row.returned, row.added
        );
    }
    assert_eq!(tool.status, ResearchToolStatus::Succeeded);
    assert!(tool.source_relations.is_empty());
    assert_eq!((run.tool_calls, run.max_search_pages), (2, Some(2)));
    let total = tool.source_providers.len();
    assert_eq!(total, searches.iter().map(|row| row.added).sum::<usize>());
    eprintln!("deduplicated bibliography: {total} papers");
    assert_eq!(model.join().unwrap().len(), 1);
}

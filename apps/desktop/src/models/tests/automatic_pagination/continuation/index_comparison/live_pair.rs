//! Run with `cargo test --locked -p kagent-desktop live_pubmed_crossref_topic_pair -- --ignored --nocapture`.
//! The decision model runs on loopback. The disposable chat uses the public search adapters.
use super::*;
use kagent_core::agent::research_loop::{ResearchToolStatus, SearchKind, SearchStatus};
use std::collections::HashSet;

// Only needed if the live page has too few distinct cached DOIs to fill the request.
async fn paging_model(listener: TcpListener) {
    listener.set_nonblocking(true).unwrap();
    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
    let decision = reply(FINISH, "stop").to_string();
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        let service = hyper::service::service_fn(|_| async {
            Ok::<_, std::convert::Infallible>(hyper::Response::new(decision.clone()))
        });
        hyper::server::conn::http1::Builder::new()
            .keep_alive(false)
            .serve_connection(hyper_util::rt::TokioIo::new(stream), service)
            .await
            .unwrap();
    }
}

async fn public_turn(
    review: &Review,
    question: &str,
    id: &str,
    source: Option<&str>,
) -> (ChatTurn, Vec<Value>) {
    let work = review.run_turn(question, id, None, source.map(Receipt::Continue));
    let (turn, snapshots) = tokio::time::timeout(Duration::from_secs(90), database_events(work))
        .await
        .unwrap();
    (turn.expect("public research turn failed"), snapshots)
}

#[tokio::test]
#[ignore = "queries public PubMed MCP and Crossref, using a loopback routing model"]
async fn live_pubmed_crossref_topic_pair() {
    let review = configured(2).await;
    let question = "请只用 PubMed 和 Crossref 检索 2015 至 2020 年关于 article processing charges in open access journals 的文献，总共只要7篇。只列题录。";
    let route = r#"{"action":"research","tool":{"name":"pubmed_search","query":"article processing charges in open access journals"}}"#;
    let model = review.model(vec![route]);
    // run_turn leaves both public endpoints intact. send() replaces the PubMed endpoint.
    let (turn, snapshots) = public_turn(&review, question, FIRST, None).await;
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

    let store = ChatStore::new(review.directory.path().into());
    let (_, original) = store.load().await.unwrap();
    let state = &original
        .literature_cursor_for_receipt(None, FIRST)
        .expect("missing original checkpoint")["state"];
    let progress = &state["progress"];
    let prior_ids = state["search"]["identities"].as_object().unwrap();
    assert!(progress["pending"].as_array().unwrap().is_empty());
    let buffered = progress["comparison"]["cursor"]["pending"]
        .as_array()
        .unwrap();
    let available: HashSet<_> = buffered
        .iter()
        .map(|row| row["urls"][0].as_str().unwrap().to_ascii_lowercase())
        .filter(|url| url.starts_with("https://doi.org/") && !prior_ids.contains_key(url))
        .collect();
    let (resumed, updates) = tokio::select! {
        turn = public_turn(&review, "再查2篇", NEXT_TURN, Some(FIRST)) => turn,
        _ = paging_model(review.provider.try_clone().unwrap()), if available.len() < 2 => unreachable!(),
    };
    let next_run = resumed.agent_run.unwrap();
    let next_tool = resumed.research_tool.as_ref().unwrap();
    assert_eq!(next_tool.status, ResearchToolStatus::Succeeded);
    let count = next_tool.source_providers.len();
    assert_eq!(count, total + 2, "{}", resumed.answer);
    for old in &tool.source_evidence.as_ref().unwrap().sources {
        let retained = &next_tool.source_evidence.as_ref().unwrap().sources[old.id - 1];
        assert_eq!((retained.id, &retained.title), (old.id, &old.title));
    }
    assert_eq!(
        updates.last().unwrap()["database_searches"],
        json!(next_tool.database_searches)
    );

    let (_, saved) = store.load().await.unwrap();
    let resume_cursor = saved
        .literature_cursor_for_receipt(None, NEXT_TURN)
        .unwrap();
    let mut network_pages = 0;
    assert_eq!(next_tool.database_searches.len(), searches.len());
    for (previous, next) in searches.iter().zip(&next_tool.database_searches) {
        assert_eq!(
            (&next.database, next.kind),
            (&previous.database, SearchKind::Topic)
        );
        let delta = next.pages_read.checked_sub(previous.pages_read).unwrap();
        if delta == 0 {
            assert_eq!(next.returned, previous.returned);
        }
        network_pages += delta;
        if let Some(state) = resume_cursor.get("state") {
            let progress = &state["progress"];
            let index = if next.database == "pubmed" {
                progress
            } else {
                &progress["comparison"]["cursor"]
            };
            assert_eq!(index["next_page"], next.pages_read);
        }
        eprintln!(
            "{} pages {} -> {}, returned {}, cumulative added {}",
            next.database, previous.pages_read, next.pages_read, next.returned, next.added
        );
    }
    assert_eq!(next_run.tool_calls, network_pages);
    let starts = updates
        .iter()
        .filter(|e| e["active_search"].is_object())
        .count();
    assert_eq!(starts, network_pages as usize);
    assert!(network_pages <= next_run.max_search_pages.unwrap());
    assert_eq!(network_pages == 0, available.len() >= 2);
    let new_urls: Vec<_> = resumed
        .source_urls
        .iter()
        .filter(|url| !turn.source_urls.contains(url))
        .collect();
    let cached_added = new_urls
        .iter()
        .filter(|url| available.contains(&url.to_ascii_lowercase()))
        .count();
    assert_eq!(cached_added, available.len().min(2));
    eprintln!("continuation: {total} -> {count} papers, {} cached rows, {} distinct new DOIs, {network_pages} new topic lookups, new URLs {new_urls:?}", buffered.len(), available.len());
}

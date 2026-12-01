use super::*;
use crate::{
    agent::{dispatcher::Dispatcher, service::DesktopAgent},
    models::picker::ModelPicker,
    projects::ProjectStore,
    research::pubmed::FIXTURE_ENDPOINT,
    servers::local_console::{trace::Recorder, LocalConsole, Scope},
    storage::chat::ChatStore,
};
use kagent_core::{
    agent::{
        research_loop::{AgentSettings, StopReason},
        respond,
    },
    chat::ChatTurn,
    monitor::FleetMonitor,
};

const SELECT: &str = r#"{"action":"research","tool":{"name":"pubmed_search","query":"肝癌"}}"#;
const NEXT: &str = r#"{"action":"read_next","count":2}"#;
const FINISH: &str = r#"{"action":"finish"}"#;
const SUMMARY: &str = r#"{"answer":"第二批取得的新题录见 [7]。"}"#;

// For each expected request, check the offset and fetch metadata only for its own PMIDs.
fn serve_pages(listener: TcpListener, pages: Vec<(usize, usize, bool)>) {
    let rpc = |method: &str, result: Value, expected: Option<Value>| {
        mock_exchange(&listener, "200 OK", |_, packet| {
            assert_eq!(packet["method"], method);
            if let Some(params) = expected {
                assert_eq!(packet["params"], params);
            }
            json!({"id":packet["id"],"jsonrpc":"2.0","result":result}).to_string()
        });
    };
    for (offset, size, fail) in pages {
        rpc(
            "initialize",
            json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}),
            None,
        );
        rpc("notifications/initialized", Value::Null, None);
        rpc(
            "tools/list",
            json!({"tools":[{"name":"search_articles"},{"name":"get_article_metadata"}]}),
            None,
        );
        let mut arguments = json!({"query":"liver cancer","max_results":size});
        if offset > 0 {
            arguments["retstart"] = offset.into();
        }
        let ids = (101 + offset..101 + offset + size)
            .map(|n| n.to_string())
            .collect::<Vec<_>>();
        let found = if fail {
            json!({"isError":true})
        } else {
            json!({"structuredContent":{"pmids":ids,"total_count":50}})
        };
        rpc(
            "tools/call",
            found,
            Some(json!({"name":"search_articles","arguments":arguments})),
        );
        if !fail {
            let articles = ids
                .iter()
                .map(|id| json!({"identifiers":{"pmid":id},"title":format!("Article {id}")}))
                .collect::<Vec<_>>();
            rpc(
                "tools/call",
                json!({"structuredContent":{"articles":articles}}),
                Some(json!({"name":"get_article_metadata","arguments":{"pmids":ids}})),
            );
        }
    }
}

async fn run(
    question: &str,
    answers: Vec<&'static str>,
    pages: Vec<(usize, usize, bool)>,
    page_budget: Option<u32>,
) -> (ChatTurn, Vec<Value>) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}/v1/", server.local_addr().unwrap());
    let expected_decisions = answers.len();
    let model = thread::spawn(move || {
        answers
            .iter()
            .map(|answer| {
                let (_, packet) =
                    mock_exchange(&server, "200 OK", |_, _| reply(answer, "stop").to_string());
                serde_json::from_str::<Value>(packet["messages"][1]["content"].as_str().unwrap())
                    .unwrap()["context"]
                    .clone()
            })
            .collect::<Vec<_>>()
    });
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
    let expected_calls = pages.len();
    let expected_sources: usize = pages
        .iter()
        .filter(|(_, _, fail)| !fail)
        .map(|(_, size, _)| *size)
        .sum();
    let mcp = thread::spawn(move || serve_pages(listener, pages));
    let root = tempfile::tempdir().unwrap();
    let store = ChatStore::new(root.path().into());
    store
        .write_research_setting(
            "agent",
            AgentSettings {
                max_search_pages: page_budget,
                max_context_sources: Some(2),
                ..AgentSettings::default()
            },
        )
        .await
        .unwrap();
    let selected = ModelPicker::default()
        .add(
            &store,
            ModelSelection {
                provider: Provider::Custom,
                model: Some("scripted".into()),
                base_url: Some(base_url),
            },
        )
        .await
        .unwrap();
    let agent = DesktopAgent {
        max_iterations: None,
        progress: None,
        store: &store,
        projects: &ProjectStore::new(root.path().into()),
        session_id: None,
        fleet: &FleetMonitor::new(),
        routes: &Dispatcher::default(),
        model_selection: Some(&selected),
        console: Scope {
            console: &LocalConsole::default(),
            project: None,
        },
    };
    let turn = FIXTURE_ENDPOINT
        .scope(
            endpoint,
            Recorder::new(agent.console.console.clone(), None, |_| {}).run(respond(
                &agent,
                question,
                Some("00000000-0000-4000-8000-000000000025"),
            )),
        )
        .await
        .unwrap();
    assert_eq!(turn.agent_run.unwrap().tool_calls as usize, expected_calls);
    assert_eq!(
        turn.agent_run.unwrap().iterations as usize,
        expected_decisions
    );
    assert_eq!(turn.source_urls.len(), expected_sources);
    let saved = ChatStore::new(root.path().into()).load().await.unwrap().1;
    let persisted = saved.history().last().unwrap();
    assert_eq!(persisted.source_urls, turn.source_urls);
    assert_eq!(persisted.answer, turn.answer);
    let saved_trace = persisted.execution_trace.as_ref().unwrap();
    assert_eq!(
        serde_json::to_value(saved_trace).unwrap(),
        serde_json::to_value(&turn.execution_trace).unwrap()
    );
    mcp.join().unwrap();
    (turn, model.join().unwrap())
}

#[tokio::test]
async fn model_reads_second_batch_then_finishes_with_a_new_source() {
    let (turn, contexts) = run(
        "在 PubMed 检索七篇肝癌相关文献",
        vec![SELECT, NEXT, FINISH, SUMMARY],
        vec![(0, 5, false), (5, 2, false)],
        None,
    )
    .await;
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::Completed);
    assert_eq!(contexts[1]["source_count"], 5);
    assert_eq!(contexts[2]["source_count"], 7);
    for context in &contexts[2..] {
        let observations = context["observations"].as_array().unwrap();
        assert_eq!(observations.len(), 2);
        assert_eq!(observations[0]["id"], 6);
        assert_eq!(observations[1]["id"], 7);
        assert_eq!(observations[1]["title"], "Article 107");
    }
    assert!(
        turn.answer.contains("第二批取得的新题录见 [7]") && turn.answer.contains("[7] Article 107")
    );
    assert_eq!(turn.source_urls.len(), 7);
    let trace = turn.execution_trace.unwrap();
    let synthesis = trace.steps.last().unwrap();
    assert!(synthesis.label.starts_with("整理科研答复"));
    assert_eq!(
        synthesis.output.lines().next(),
        Some("已收录 7 条来源，本次整理可见 2 条（[6]–[7]）")
    );
    assert!(!synthesis.output.contains("Article 107"));
}

#[tokio::test]
async fn later_page_error_preserves_sources_and_their_identifiers() {
    let (turn, _) = run(
        "帮我调研一下肝癌相关文献",
        vec![SELECT, NEXT, NEXT, SUMMARY],
        vec![(0, 5, false), (5, 2, false), (7, 2, true)],
        None,
    )
    .await;
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::ToolError);
    assert_eq!(turn.source_urls.len(), 7);
    assert_eq!(
        turn.source_urls.last().unwrap(),
        "https://pubmed.ncbi.nlm.nih.gov/107/"
    );
    assert!(
        turn.answer.contains("第二批取得的新题录见 [7]")
            && turn.answer.contains("无法完成本次查询")
    );
}

#[tokio::test]
async fn page_budget_stops_after_first_batch_and_final_citations_require_a_visible_source() {
    for (answer, reason) in [
        (r#"{"answer":"证据见 [5]。"}"#, StopReason::SearchPageLimit),
        (r#"{"answer":"不可见的题录 [1]。"}"#, StopReason::ModelError),
    ] {
        let (turn, contexts) = run(
            "帮我调研一下肝癌相关文献",
            vec![SELECT, answer],
            vec![(0, 5, false)],
            Some(1),
        )
        .await;
        assert_eq!(contexts.len(), 2);
        assert_eq!(contexts[1]["observations"][0]["id"], 4);
        assert_eq!(turn.agent_run.unwrap().stop_reason, reason);
        assert!(turn.answer.contains("页数上限") && !turn.answer.contains("不可见的题录"));
        assert_eq!(turn.source_urls.len(), 5);
    }
}

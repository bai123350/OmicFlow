use super::*;
mod abstract_excerpts;
mod citations;
mod continuation;
mod coverage;
mod only_source;
mod sparse;
mod stop;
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
const SELECT_ABSTRACTS: &str = r#"{"action":"research","tool":{"name":"pubmed_search","query":"肝癌","include_abstracts":true}}"#;
const READ_FOUR: &str = r#"{"action":"read_abstracts","source_ids":[4]}"#;

// For each expected request, check the offset and fetch metadata only for its own PMIDs.
fn serve_pages(
    listener: TcpListener,
    pages: Vec<(usize, usize, bool)>,
    supplement: Option<(&[&str], Value)>,
    total: usize,
) {
    serve_pages_for_query(listener, pages, supplement, total, "liver cancer");
}

fn serve_pages_for_query(
    listener: TcpListener,
    pages: Vec<(usize, usize, bool)>,
    supplement: Option<(&[&str], Value)>,
    total: usize,
    query: &str,
) {
    let no_supplement = supplement.is_none();
    serve_pubmed_pages(listener, pages, supplement, total, query, |id| match id {
        "101" => Some("Verified abstract. ".repeat(100)),
        "104" => Some(format!("Verified abstract for {id}")),
        "105" if no_supplement => Some("[Abstract not available]".into()),
        _ => None,
    });
}

fn serve_pubmed_pages(
    listener: TcpListener,
    pages: Vec<(usize, usize, bool)>,
    supplement: Option<(&[&str], Value)>,
    total: usize,
    query: &str,
    page_abstract: impl Fn(&str) -> Option<String>,
) {
    let rpc = |method: &str, result: Value, expected: Option<Value>| {
        mock_exchange(&listener, "200 OK", |_, packet| {
            assert_eq!(packet["method"], method);
            if let Some(params) = expected {
                assert_eq!(packet["params"], params);
            }
            json!({"id":packet["id"],"jsonrpc":"2.0","result":result}).to_string()
        });
    };
    let initialize = || {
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
    };
    for (offset, size, fail) in pages {
        initialize();
        let mut arguments = json!({"query":query,"max_results":size});
        if offset > 0 {
            arguments["retstart"] = offset.into();
        }
        let returned = size.min(total.saturating_sub(offset));
        let ids = (101 + offset..101 + offset + returned)
            .map(|n| n.to_string())
            .collect::<Vec<_>>();
        let found = if fail {
            json!({"isError":true})
        } else {
            json!({"structuredContent":{"pmids":ids,"total_count":total}})
        };
        rpc(
            "tools/call",
            found,
            Some(json!({"name":"search_articles","arguments":arguments})),
        );
        if !fail && !ids.is_empty() {
            let articles = ids
                .iter()
                .map(|id| {
                    let mut row =
                        json!({"identifiers":{"pmid":id},"title":format!("Article {id}")});
                    if let Some(text) = page_abstract(id) {
                        row["abstract"] = text.into();
                    }
                    row
                })
                .collect::<Vec<_>>();
            rpc(
                "tools/call",
                json!({"structuredContent":{"articles":articles}}),
                Some(json!({"name":"get_article_metadata","arguments":{"pmids":ids}})),
            );
        }
    }
    if let Some((pmids, result)) = supplement {
        initialize();
        rpc(
            "tools/call",
            result,
            Some(json!({"name":"get_article_metadata","arguments":{"pmids":pmids}})),
        );
    }
}

async fn disable_other_indexes(store: &ChatStore) {
    for id in ["crossref", "openalex"] {
        crate::research::extensions::ExtensionPreferences::set(store, id, false)
            .await
            .unwrap();
    }
}

async fn run(
    question: &str,
    answers: Vec<&'static str>,
    pages: Vec<(usize, usize, bool)>,
    page_budget: Option<u32>,
) -> (ChatTurn, Vec<Value>) {
    run_scenario(question, answers, pages, page_budget, 0, None, 50).await
}

async fn run_scenario(
    question: &str,
    answers: Vec<&'static str>,
    pages: Vec<(usize, usize, bool)>,
    page_budget: Option<u32>,
    abstract_calls: usize,
    supplement: Option<Value>,
    total: usize,
) -> (ChatTurn, Vec<Value>) {
    let expected_calls = pages.len() + abstract_calls;
    let expected_sources = pages
        .iter()
        .filter(|(_, _, fail)| !fail)
        .map(|(_, size, _)| *size)
        .sum();
    run_fixture(
        question,
        answers,
        page_budget,
        expected_calls,
        expected_sources,
        move |listener| {
            serve_pages(
                listener,
                pages,
                supplement.map(|row| (&["105"][..], row)),
                total,
            )
        },
    )
    .await
}

async fn run_fixture(
    question: &str,
    answers: Vec<&'static str>,
    page_budget: Option<u32>,
    expected_calls: usize,
    expected_sources: usize,
    serve: impl FnOnce(TcpListener) + Send + 'static,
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
    let mcp = thread::spawn(move || serve(listener));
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
    // A paper identified by both DOI and PMID may have multiple verified links.
    assert!(turn.source_urls.len() >= expected_sources);
    let saved = ChatStore::new(root.path().into()).load().await.unwrap().1;
    let persisted = saved.history().last().unwrap();
    assert_eq!(persisted.source_urls, turn.source_urls);
    assert_eq!(persisted.answer, turn.answer);
    assert_eq!(persisted.research_tool, turn.research_tool);
    let saved_trace = persisted.execution_trace.as_ref().unwrap();
    assert_eq!(
        serde_json::to_value(saved_trace).unwrap(),
        serde_json::to_value(&turn.execution_trace).unwrap()
    );
    mcp.join().unwrap();
    let contexts = model.join().unwrap();
    if expected_decisions > 1 {
        assert_eq!(contexts.last().unwrap()["source_count"], expected_sources);
    }
    (turn, contexts)
}

fn assert_synthesis_sources(turn: &ChatTurn, contexts: &[Value]) {
    let observations = contexts.last().unwrap()["observations"].as_array().unwrap();
    let expected: Vec<_> = observations
        .iter()
        .map(|row| {
            json!({
                "id": row["id"],
                "level": row["level"],
                "text_truncated": row["text_truncated"].as_bool().unwrap_or(false)
            })
        })
        .collect();
    let actual = &turn.research_tool.as_ref().unwrap().synthesis_sources;
    assert_eq!(serde_json::to_value(actual).unwrap(), json!(expected));
}

#[tokio::test]
async fn model_reads_second_batch_then_cites_a_new_source() {
    let (turn, contexts) = run(
        "在 PubMed 检索七篇肝癌相关文献",
        vec![SELECT, NEXT, SUMMARY],
        vec![(0, 5, false), (5, 2, false)],
        None,
    )
    .await;
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::Completed);
    assert_eq!(contexts[1]["source_count"], 5);
    assert_eq!(contexts[2]["source_count"], 7);
    let observations = contexts[2]["observations"].as_array().unwrap();
    assert_synthesis_sources(&turn, &contexts);
    assert_eq!(observations.len(), 2);
    assert_eq!(observations[0]["id"], 6);
    assert_eq!(observations[1]["id"], 7);
    assert_eq!(observations[1]["title"], "Article 107");
    assert!(
        turn.answer.contains("第二批取得的新题录见 [7]") && turn.answer.contains("[7] Article 107")
    );
    assert_eq!(turn.source_urls.len(), 7);
    let trace = turn.execution_trace.unwrap();
    let pages = trace
        .steps
        .iter()
        .filter(|step| step.label.starts_with("PubMed MCP · 查题录"))
        .collect::<Vec<_>>();
    assert_eq!(pages.len(), 2);
    assert_ne!(pages[0].id, pages[1].id);
    assert!(pages[0].output.contains("本批新增 5 条，累计取得 5 条"));
    assert!(pages[1].label.contains("第 2 批"));
    assert!(pages[1].output.contains("本批新增 2 条，累计取得 7 条"));
    let synthesis = trace.steps.last().unwrap();
    assert!(synthesis.label.starts_with("整理科研答复"));
    assert_eq!(
        synthesis.output.lines().next(),
        Some("已收录 7 条来源，本次整理可见 2 条（[6]–[7]）")
    );
    assert!(!synthesis.output.contains("Article 107"));
}

#[tokio::test]
async fn earlier_picks_survive_paging_without_displacing_the_next_review_window() {
    let next = r#"{"action":"read_next","count":2,"keep_sources":[4]}"#;
    let answer = r#"{"answer":"首批来源 [4] 与第二批来源 [7] 涵盖了两个研究方向。"}"#;
    let (turn, contexts) = run(
        "帮我找几篇肝癌论文，举例比较",
        vec![SELECT, next, FINISH, answer],
        vec![(0, 5, false), (5, 2, false)],
        None,
    )
    .await;
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::Completed);
    assert_eq!(contexts[1]["max_context_sources"], 2);
    assert_eq!(contexts[2]["kept_sources"], json!([4]));
    let ids = |ctx: &Value| {
        ctx["observations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_u64().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&contexts[2]), [6, 7]);
    assert_eq!(ids(&contexts[3]), [4, 7]);
    assert_synthesis_sources(&turn, &contexts);
    assert!(turn.answer.contains("首批来源 [4] 与第二批来源 [7]"));
}

#[tokio::test]
async fn the_model_can_replace_or_clear_earlier_picks_but_cannot_resurrect_an_unseen_id() {
    let next = r#"{"action":"read_next","count":2,"keep_sources":[4]}"#;
    for (finish, expected) in [
        (r#"{"action":"finish","keep_sources":[6,4]}"#, [4, 6]),
        (r#"{"action":"finish","keep_sources":[]}"#, [6, 7]),
        (r#"{"action":"finish","keep_sources":[1]}"#, [4, 7]),
        (r#"{"action":"finish","keep_sources":[6,6]}"#, [4, 7]),
        (r#"{"action":"finish","keep_sources":[4,6,7]}"#, [4, 7]),
    ] {
        let answer = if expected.contains(&4) {
            r#"{"answer":"最初的研究见 [4]。"}"#
        } else {
            r#"{"answer":"后续检索结果见 [6]。"}"#
        };
        let (turn, contexts) = run(
            "查找肝癌论文，几篇即可",
            vec![SELECT, next, finish, answer],
            vec![(0, 5, false), (5, 2, false)],
            None,
        )
        .await;
        assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::Completed);
        let sources = contexts[3]["observations"].as_array().unwrap();
        assert_eq!(
            [&sources[0]["id"], &sources[1]["id"]],
            [&json!(expected[0]), &json!(expected[1])]
        );
    }
}

#[tokio::test]
async fn selective_read_reuses_metadata_and_keeps_earlier_abstract_in_the_final_window() {
    let answer = r#"{"answer":"根据摘要 [4] 和后续题录 [7] 整理。"}"#;
    let (turn, contexts) = run_scenario(
        "举例介绍肝癌相关论文的研究结果和摘要",
        vec![SELECT_ABSTRACTS, READ_FOUR, NEXT, FINISH, answer],
        vec![(0, 5, false), (5, 2, false)],
        None,
        1,
        None,
        50,
    )
    .await;
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::Completed);
    assert_eq!(contexts[1]["available_abstract_sources"], json!([4, 5]));
    assert!(contexts[1]["observations"][0]["text"].is_null());
    assert_eq!(
        contexts[2]["observations"][0]["text"],
        "Verified abstract for 104"
    );
    assert_eq!(contexts[2]["available_abstract_sources"], json!([5]));
    assert_eq!(contexts[3]["pages_read"], 2);
    let prepared = &contexts.last().unwrap()["observations"];
    assert_eq!(prepared[0]["id"], 4);
    assert_eq!(prepared[0]["level"], "摘要");
    assert_eq!(prepared[1]["id"], 7);
    assert!(turn.answer.contains("根据摘要 [4]") && turn.answer.contains("[4] Article 104 · 摘要"));
    let step = turn
        .execution_trace
        .unwrap()
        .steps
        .into_iter()
        .find(|step| step.label.contains("选读摘要"))
        .unwrap();
    assert!(step.output.contains("PMID · 104") && step.output.contains("复用检索回执 1 条"));
}

#[tokio::test]
async fn single_last_result_can_be_read_and_page_cap_does_not_block_abstracts() {
    let select_one = r#"{"action":"research","tool":{"name":"pubmed_search","query":"肝癌","include_abstracts":true,"count":1}}"#;
    let read_one = r#"{"action":"read_abstracts","source_ids":[1]}"#;
    let answer = r#"{"answer":"摘要提供了背景资料 [1]。"}"#;
    let (turn, contexts) = run_scenario(
        "调研一篇肝癌研究",
        vec![select_one, read_one, answer],
        vec![(0, 1, false)],
        None,
        1,
        None,
        1,
    )
    .await;
    assert_eq!(contexts[1]["can_read_next"], false);
    let abstract_row = &contexts[2]["observations"][0];
    assert!(abstract_row["text"]
        .as_str()
        .unwrap()
        .starts_with("Verified abstract."));
    assert_eq!(abstract_row["text_truncated"], true);
    assert_synthesis_sources(&turn, &contexts);
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::Completed);
    let read = r#"{"action":"read_abstracts","source_ids":[4,5]}"#;
    let answer = r#"{"answer":"选读结果见 [4] [5]。"}"#;
    let (turn, contexts) = run_scenario(
        "调研肝癌摘要",
        vec![SELECT_ABSTRACTS, read, answer],
        vec![(0, 5, false)],
        Some(1),
        1,
        None,
        50,
    )
    .await;
    assert_eq!(contexts[1]["can_read_next"], false);
    assert_eq!(
        contexts[2]["observations"][1]["level"],
        "题录（未收录摘要）"
    );
    assert!(contexts[2]["observations"][1]["text"].is_null());
    assert!(turn.answer.contains("选读结果见 [4] [5]"));
}

#[tokio::test]
async fn citation_repair_uses_the_same_evidence_and_omits_the_rejected_draft() {
    let invalid = r#"{"answer":"Unverified draft [999]."}"#;
    let corrected = r#"{"answer":"本批题录列出了这两篇论文 [1] [2]。"}"#;
    let (turn, contexts) = run(
        "请查两篇肝癌论文",
        vec![SELECT, invalid, corrected],
        vec![(0, 2, false)],
        None,
    )
    .await;
    assert_eq!(contexts[2]["observations"], contexts[1]["observations"]);
    assert!(contexts[2]["citation_feedback"].is_string());
    assert!(!contexts[2].to_string().contains("Unverified draft"));
    assert!(!turn.answer.contains("Unverified draft"));
    assert!(turn.answer.contains("本批题录列出了这两篇论文 [1] [2]"));
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::Completed);
    assert_synthesis_sources(&turn, &contexts);
}

#[tokio::test]
async fn citation_repair_replaces_a_non_navigable_model_reference() {
    let invalid = r#"{"answer":"无法校验的论断见【999】。已收录题录 [1]。"}"#;
    let corrected = r#"{"answer":"题录来源见 [1]，代码示例 `rows[99]` 是说明。"}"#;
    let (turn, contexts) = run(
        "请查两篇肝癌论文",
        vec![SELECT, invalid, corrected],
        vec![(0, 2, false)],
        None,
    )
    .await;
    assert_eq!(contexts[2]["observations"], contexts[1]["observations"]);
    assert!(contexts[2]["citation_feedback"].is_string());
    assert!(!turn.answer.contains("无法校验的论断"));
    assert!(turn.answer.contains("题录来源见 [1]"));
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::Completed);
    assert_synthesis_sources(&turn, &contexts);
}

#[tokio::test]
async fn citation_repair_failure_does_not_label_retrieved_sources_as_used() {
    let invalid = r#"{"answer":"推断依据见 [999]。"}"#;
    let (turn, contexts) = run(
        "请查两篇肝癌论文",
        vec![SELECT, invalid, invalid],
        vec![(0, 2, false)],
        None,
    )
    .await;
    assert!(!contexts[1]["observations"].as_array().unwrap().is_empty());
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::ModelError);
    assert!(turn.answer.contains("模型回答未通过来源编号校验"));
    assert!(!turn.answer.contains("[999]"));
    assert!(turn.answer.contains("[1] Article 101"));
    assert!(turn.research_tool.unwrap().synthesis_sources.is_none());
}

#[tokio::test]
async fn citation_repair_respects_the_remaining_iteration_budget() {
    let mut answers = vec![SELECT];
    answers.extend([r#"{"action":"read_next","count":5}"#; 8]);
    answers.push(r#"{"answer":"未验证的结论 [999]。"}"#);
    let pages = (0..9).map(|page| (page * 5, 5, false)).collect();
    let (turn, contexts) = run("请在 PubMed 查45篇肝癌论文", answers, pages, None).await;
    let run = turn.agent_run.unwrap();
    assert_eq!(run.iterations, run.max_iterations);
    assert_eq!(run.stop_reason, StopReason::ModelError);
    assert!(contexts.last().unwrap()["citation_feedback"].is_null());
    assert!(!turn.answer.contains("[999]"));
    assert!(turn.answer.contains("[45] Article 145"));
}

#[tokio::test]
async fn a_failed_supplement_keeps_the_selected_cached_abstract() {
    let (turn, contexts) = run_scenario(
        "请举例比较几篇肝癌论文的摘要",
        vec![
            SELECT_ABSTRACTS,
            r#"{"action":"read_abstracts","source_ids":[4,5]}"#,
            r#"{"answer":"已取得的摘要见 [4]。"}"#,
        ],
        vec![(0, 5, false)],
        Some(1),
        1,
        Some(json!({"isError":true})),
        50,
    )
    .await;
    let observations = contexts.last().unwrap()["observations"].as_array().unwrap();
    assert_eq!(observations[0]["id"], 4);
    assert_eq!(observations[0]["text"], "Verified abstract for 104");
    assert_eq!(observations[1]["id"], 5);
    assert!(observations[1]["text"].is_null());
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::ToolError);
    let step = turn
        .execution_trace
        .unwrap()
        .steps
        .into_iter()
        .find(|step| step.label.contains("选读摘要"))
        .unwrap();
    assert_eq!(step.state, kagent_core::chat::trace::StepState::Failed);
    assert!(step.output.contains("Verified abstract for 104"));
}

#[tokio::test]
async fn missing_abstract_field_triggers_only_the_selected_pmid_and_lookup_errors_keep_the_bibliography(
) {
    let read = r#"{"action":"read_abstracts","source_ids":[5]}"#;
    for (result, ok) in [
        (
            json!({"structuredContent":{"articles":[
                {"identifiers":{"pmid":"99"},"abstract":"foreign"},
                {"identifiers":{"pmid":"105"},"abstract":"Selected abstract"}
            ]}}),
            true,
        ),
        (json!({"isError":true}), false),
    ] {
        let answers = if ok {
            vec![
                SELECT_ABSTRACTS,
                read,
                FINISH,
                r#"{"answer":"选读的摘要见 [5]。"}"#,
            ]
        } else {
            vec![
                SELECT_ABSTRACTS,
                read,
                r#"{"answer":"已读摘要见 [4]，另一篇仅取得题录 [5]。"}"#,
            ]
        };
        let (turn, contexts) = run_scenario(
            "调研肝癌文献摘要",
            answers,
            vec![(0, 5, false)],
            Some(1),
            1,
            Some(result),
            50,
        )
        .await;
        let row = &contexts.last().unwrap()["observations"][1];
        if ok {
            assert_eq!(row["text"], "Selected abstract");
        } else {
            assert!(row["text"].is_null());
            assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::ToolError);
        }
        assert_eq!(turn.source_urls.len(), 5);
    }
}

#[tokio::test]
async fn invalid_invisible_or_repeated_source_ids_never_reach_pubmed() {
    let answer = r#"{"answer":"本次可核对的摘要见 [4]。"}"#;
    for (actions, reads) in [
        (vec![r#"{"action":"read_abstracts","source_ids":[1]}"#], 0),
        (vec![r#"{"action":"read_abstracts","source_ids":[5,5]}"#], 0),
        (vec![READ_FOUR, READ_FOUR], 1),
    ] {
        let mut sequence = vec![SELECT_ABSTRACTS];
        sequence.extend(actions);
        sequence.push(answer);
        let (turn, _) = run_scenario(
            "只查 PubMed，调研肝癌",
            sequence,
            vec![(0, 5, false)],
            None,
            reads,
            None,
            50,
        )
        .await;
        assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::ModelError);
        assert!(turn.answer.contains("摘要编号无效"));
    }
}

#[tokio::test]
async fn later_page_error_preserves_sources_and_their_identifiers() {
    let (turn, _) = run(
        "只查 PubMed，帮我调研一下肝癌相关文献",
        vec![SELECT, NEXT, NEXT, r#"{"answer":"已取得的摘要见 [1]。"}"#],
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
        turn.answer.contains("已取得的摘要见 [1]")
            && turn.answer.contains("[7] Article 107")
            && turn.answer.contains("无法完成本次查询")
    );
}

#[tokio::test]
async fn page_budget_stops_after_first_batch_and_final_citations_require_a_visible_source() {
    let invisible = r#"{"answer":"不可见的题录 [1]。"}"#;
    for (answers, reason) in [
        (
            vec![r#"{"answer":"已读摘要见 [4]。"}"#],
            StopReason::SearchPageLimit,
        ),
        (vec![invisible, invisible], StopReason::ModelError),
    ] {
        let (turn, contexts) = run(
            "帮我调研一下肝癌相关文献",
            answers,
            vec![(0, 5, false)],
            Some(1),
        )
        .await;
        assert_eq!(contexts[0]["observations"][0]["id"], 4);
        if reason == StopReason::ModelError {
            assert_eq!(contexts[1]["observations"], contexts[0]["observations"]);
        }
        assert_eq!(turn.agent_run.unwrap().stop_reason, reason);
        assert!(turn.answer.contains("页数上限") && !turn.answer.contains("不可见的题录"));
        assert_eq!(turn.source_urls.len(), 5);
    }
}

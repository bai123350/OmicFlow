use super::*;

#[tokio::test]
async fn summary_followup_reformats_the_full_synthesis_without_forwarding_abstracts_or_urls() {
    let review = Review::configured().await;
    let page = review.page_for_query(0, 2, 2, "graph learning");
    let provider = review.model(vec![
        r#"{"action":"research","tool":{"name":"pubmed_search","query":"graph learning","count":2}}"#,
        r#"{"answer":"首篇有可核对的摘要 [1]。"}"#,
        r#"{"answer":"用分层验证来检验假设 [1]，并记录验证边界 [2]。"}"#,
        r#"{"action":"discuss_sources","ids":[1,2],"message":"要点是分层验证 [1] 和记录边界 [2]。"}"#,
    ]);
    let project = Some("graphs");
    review
        .send("请查两篇 graph learning 论文并总结主要发现", FIRST, project)
        .await
        .unwrap();
    page.join().unwrap();
    let question = "请总结这些论文";
    let summary = review.send(question, NEXT_TURN, project).await.unwrap();
    assert_ne!(summary.mode, "replay");
    assert_eq!(summary.source_urls.len(), 2);
    review
        .send("把刚才的总结压缩成两点", LAST, project)
        .await
        .unwrap();
    let packets = provider.join().unwrap();
    assert!(packets[2].to_string().contains("Verified abstract"));
    let followup = &packets[3]["context"];
    let sources = &followup["previous_sources"];
    assert_eq!(sources["count"], 2);
    assert_eq!(sources["discussion"]["question"], question);
    assert!(sources["discussion"]["reply"]
        .as_str()
        .unwrap()
        .contains("分层验证来检验假设"));
    assert!(!followup.to_string().contains("Verified abstract"));
    assert!(!followup.to_string().contains("pubmed.ncbi.nlm.nih.gov"));
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn summary_followup_reopens_exhausted_search_and_sends_only_its_sources_with_history_off() {
    let mut review = Review::configured().await;
    let store = ChatStore::new(review.directory.path().into());
    store
        .write_research_setting(
            "session_context_preferences",
            json!({"dialogue":0,"compact":true}),
        )
        .await
        .unwrap();
    store
        .write_research_setting(
            "agent",
            AgentSettings {
                max_iterations: 2,
                max_search_pages: Some(1),
                max_context_sources: Some(2),
            },
        )
        .await
        .unwrap();
    let selection = r#"{"action":"research","tool":{"name":"pubmed_search","query":"graph learning","count":2}}"#;
    let model = review.model(vec![
        selection,
        r#"{"answer":"检索结果中的第一篇提供了摘要 [1]。"}"#,
    ]);
    let page = review.page_for_query(0, 2, 2, "graph learning");
    let original = review
        .send(
            "请查两篇 graph learning 论文并总结主要发现",
            FIRST,
            Some("graphs"),
        )
        .await
        .unwrap();
    page.join().unwrap();
    assert_eq!(model.join().unwrap().len(), 2);
    assert!(!original.research_tool.as_ref().unwrap().can_continue);
    let (revision, mut chat) = store.load().await.unwrap();
    assert!(chat.literature_excerpts(Some("graphs"), FIRST).is_some());
    chat.record_research("unrelated request", "PRIVATE_UNRELATED_TURN".into());
    store.save(revision, chat).await.unwrap();
    let question = "请根据上述文献写一份报告";
    assert!(review
        .send(question, NEXT_TURN, Some("another project"))
        .await
        .unwrap_err()
        .contains("没有可核对"));
    let provider = review.model(vec![
        r#"{"answer":"第一篇有可供核对的摘要 [1]，第二篇仅有题录 [2]。"}"#,
    ]);
    let turn = crate::session_context::scope(&store, async {
        assert_eq!(crate::session_context::dialogue(), 0);
        review.send(question, NEXT_TURN, Some("graphs")).await
    })
    .await
    .unwrap();
    let packets = provider.join().unwrap();
    assert_eq!(packets.len(), 1);
    let packet = &packets[0];
    assert!(!packet.to_string().contains("PRIVATE_UNRELATED_TURN"));
    assert!(!packet.to_string().contains("检索结果中的第一篇"));
    let context = &packet["context"];
    assert_eq!(context["source_count"], 2);
    assert_eq!(context["observations"][0]["id"], 1);
    assert_eq!(context["observations"][0]["level"], "摘要");
    assert!(context["observations"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Verified abstract"));
    assert_eq!(context["observations"][1]["level"], "题录");
    assert_eq!(turn.source_urls, original.source_urls);
    assert_eq!(turn.agent_run.unwrap().tool_calls, 0);
    assert!(turn.answer.contains("第一篇有可供核对的摘要 [1]"));
    let repeated = review
        .send(question, NEXT_TURN, Some("graphs"))
        .await
        .unwrap();
    assert_eq!(turn.answer, repeated.answer);
    assert!(review
        .send(question, NEXT_TURN, Some("another project"))
        .await
        .is_err());
    assert!(review
        .send("Summarize these papers.", NEXT_TURN, Some("graphs"))
        .await
        .is_err());
    review.selection = ModelPicker::default()
        .select(&store, ModelSelection::local())
        .await
        .unwrap();
    let local = review.send(question, LAST, Some("graphs")).await.unwrap();
    let (_, chat) = store.load().await.unwrap();
    let rows = crate::projects::literature_summary::sources_for_turn(&chat, &local, Some("graphs"))
        .unwrap();
    assert!(rows[0]
        .excerpt
        .as_deref()
        .unwrap()
        .contains("Verified abstract"));
    assert!(rows[1].excerpt.is_none());
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn summary_followup_in_local_mode_is_bound_to_the_active_session_and_original_numbering() {
    use tauri::{
        test::{mock_builder, mock_context, noop_assets},
        Manager,
    };
    let directory = tempfile::tempdir().unwrap();
    let store = ChatStore::new(directory.path().into());
    let project = Some("graph study");
    let urls = vec![
        "https://doi.org/10.1234/graph-a".to_owned(),
        "https://doi.org/10.1234/graph-b".to_owned(),
    ];
    let (revision, mut chat) = store.load().await.unwrap();
    chat.record_crossref_search(FIRST,json!(["crossref", project]).to_string(),"检索文献：graph study",
        format!("Crossref 书目检索 · 2 条结果\n\n1. Graph methods\nDOI：{}\n\n2. Graph evaluation\nDOI：{}",urls[0],urls[1]),urls.clone());
    store.save(revision, chat).await.unwrap();
    let app = mock_builder()
        .manage(store.clone())
        .build(mock_context(noop_assets()))
        .unwrap();
    let new_session = crate::storage::sessions::chat_select_session(None, 1, app.state())
        .await
        .unwrap();
    let projects = ProjectStore::new(directory.path().into());
    let mut agent = DesktopAgent {
        max_iterations: None,
        projects: &projects,
        session_id: Some(new_session),
        progress: Some(&|_, _, _| panic!("local summary attempted a model or tool call")),
        store: &store,
        fleet: &FleetMonitor::new(),
        routes: &Dispatcher::default(),
        model_selection: None,
        console: Scope {
            console: &LocalConsole::default(),
            project,
        },
    };
    let request = "Summarize the papers above.";
    assert!(respond(&agent, request, Some(NEXT_TURN))
        .await
        .unwrap_err()
        .contains("没有可核对"));
    agent.session_id = Some(1);
    assert!(respond(&agent, request, Some(NEXT_TURN))
        .await
        .unwrap_err()
        .contains("会话已切换"));
    crate::storage::sessions::chat_select_session(Some(1), new_session, app.state())
        .await
        .unwrap();
    let turn = respond(&agent, request, Some(NEXT_TURN)).await.unwrap();
    assert_eq!(turn.source_urls, urls);
    assert!(
        turn.answer.contains("[1] Graph methods") && turn.answer.contains("[2] Graph evaluation")
    );
    assert!(turn.answer.contains("只有题录"));
    let run = turn.agent_run.unwrap();
    assert_eq!(
        (run.iterations, run.tool_calls, run.stop_reason),
        (0, 0, StopReason::LocalOnly)
    );
    let (revision, mut saved) = store.load().await.unwrap();
    assert_eq!(
        crate::projects::literature_summary::sources_for_turn(&saved, &turn, project)
            .unwrap()
            .len(),
        2
    );
    saved.record_crossref_search(
        LAST,
        json!(["crossref", project]).to_string(),
        "检索文献：empty topic",
        "Crossref 未找到匹配书目".into(),
        vec![],
    );
    store.save(revision, saved).await.unwrap();
    assert!(respond(
        &agent,
        request,
        Some("00000000-0000-4000-8000-000000000204")
    )
    .await
    .unwrap_err()
    .contains("没有可核对"));
}

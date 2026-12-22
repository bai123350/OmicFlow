use super::*;

#[tokio::test]
async fn summary_followup_compares_the_two_selected_papers_without_requesting_a_paste() {
    let review = Review::first_page(10).await;
    let pair = review
        .send("给我第 1、4 篇论文的链接", NEXT_TURN, None)
        .await
        .unwrap();
    assert_eq!(pair.source_urls.len(), 2);
    let question = "比较这两篇论文的方法";
    assert!(review.send(question, LAST, Some("other")).await.is_err());
    assert_no_calls(&review.provider);
    let provider = review.model(vec![
        r#"{"answer":"所给记录不足以比较全部研究方法 [1] [4]。"}"#,
    ]);
    let result = review.send(question, LAST, None).await.unwrap();
    assert_eq!(result.source_urls, pair.source_urls);
    assert_eq!(
        result.answer,
        review.send(question, LAST, None).await.unwrap().answer
    );
    let packets = provider.join().unwrap();
    let observations = packets[0]["context"]["observations"].as_array().unwrap();
    assert_eq!(observations.len(), 2);
    assert_eq!(observations[0]["id"], 1);
    assert_eq!(observations[1]["id"], 4);
    assert!(!packets[0].to_string().contains("pubmed.ncbi.nlm.nih.gov"));
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn summary_followup_compares_both_results_when_the_whole_search_is_a_pair() {
    let review = Review::configured().await;
    let page = review.page_for_query(0, 2, 2, "graph learning");
    let provider = review.model(vec![
        r#"{"action":"research","tool":{"name":"pubmed_search","query":"graph learning","count":2}}"#,
        r#"{"answer":"首篇有可核对的摘要 [1]。"}"#,
        r#"{"answer":"第一篇有摘要 [1]，第二篇仅有题录 [2]，无法直接核对方法差异。"}"#,
    ]);
    let search = review
        .send("请查两篇 graph learning 论文并总结主要发现", FIRST, None)
        .await
        .unwrap();
    page.join().unwrap();
    let comparison = review
        .send("比较这两篇论文的方法", NEXT_TURN, None)
        .await
        .unwrap();
    assert_eq!(comparison.source_urls, search.source_urls);
    let packets = provider.join().unwrap();
    let rows = packets[2]["context"]["observations"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["level"], "摘要");
    assert_eq!(rows[1]["level"], "题录");
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn summary_followup_compares_only_an_unambiguous_pair() {
    let review = Review::first_page(10).await;
    let error = review
        .send("比较这两篇论文的方法", NEXT_TURN, None)
        .await
        .unwrap_err();
    assert!(error.contains("编号"), "{error}");
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn summary_followup_never_compares_a_single_visible_paper_or_bypasses_disabled_reading() {
    let review = Review::first_page(10).await;
    let store = ChatStore::new(review.directory.path().into());
    review
        .send("给我第 1、4 篇论文的链接", NEXT_TURN, None)
        .await
        .unwrap();
    store
        .write_research_setting(
            "agent",
            AgentSettings {
                max_context_sources: Some(1),
                ..AgentSettings::default()
            },
        )
        .await
        .unwrap();
    let question = "比较这两篇论文的方法";
    let error = review.send(question, LAST, None).await.unwrap_err();
    assert!(error.contains("同时"), "{error}");
    ExtensionPreferences::set(&store, "paper-comparison", false)
        .await
        .unwrap();
    let error = review.send(question, LAST, None).await.unwrap_err();
    assert!(error.contains("已关闭"), "{error}");
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn summary_followup_keeps_the_pasted_pair_and_its_cached_reading() {
    let review = Review::configured().await;
    let provider = review.model(vec![
        r#"{"answer":"两份材料已对读。"}"#,
        r#"{"answer":"两篇采用了不同抽样方法。"}"#,
    ]);
    let supplied = "甲采用随机抽样。\n---\n乙采用便利抽样。";
    review
        .send(&format!("论文对读：{supplied}"), FIRST, None)
        .await
        .unwrap();
    let question = "比较这两篇论文的方法";
    let result = review.send(question, NEXT_TURN, None).await.unwrap();
    assert_eq!(
        result.answer,
        review.send(question, NEXT_TURN, None).await.unwrap().answer
    );
    assert!(result.source_urls.is_empty());
    let packets = provider.join().unwrap();
    assert_eq!(packets[1]["context"]["material"], supplied);
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn local_negated_and_qualified_requests_keep_their_full_scope() {
    for question in [
        "请只查本项目里的黑色素瘤文献",
        "不要检索黑色素瘤文献，只解释怎么使用主题词。",
        "继续调研黑色素瘤的文献，仅限免疫治疗随机试验。",
        "调研黑色素瘤的文献，并与肺癌作比较。",
        "查找3篇黑色素瘤文献",
        "查找记忆的文献",
        "查找葡萄膜炎的论文",
    ] {
        let review = Review::configured().await;
        let model = review.model(vec![r#"{"action":"discuss","message":"按所给范围说明。"}"#]);
        let turn = review.send(question, FIRST, None).await.unwrap();
        assert!(
            turn.answer.ends_with("按所给范围说明。"),
            "{question}: {}",
            turn.answer
        );
        assert!(turn.source_urls.is_empty());
        let requests = model.join().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0]["question"], question);
        assert!(requests[0]["context"].get("observations").is_none());
        assert_no_calls(&review.connector);
    }
}

#[tokio::test]
async fn plain_project_keeps_its_named_pubmed_survey_and_cursor_scoped() {
    let review = Review::configured().await;
    let projects = ProjectStore::new(review.directory.path().into());
    let project = projects.test_project(review.directory.path(), "study");
    let model = review.model(vec![r#"{"answer":"首批取得的摘要见 [1]。"}"#]);
    let pubmed = review.page_for_query(0, 5, 10, "melanoma");
    let turn = review
        .send("继续调研黑色素瘤的文献", FIRST, Some(&project))
        .await
        .unwrap();
    assert_eq!(turn.agent_run.unwrap().iterations, 1);
    let tool = turn.research_tool.as_ref().unwrap();
    assert_eq!(tool.continuation_project.as_deref(), Some(project.as_str()));
    let bibliography = tool.pubmed_bibliography.as_ref().unwrap();
    assert_eq!(bibliography.project.as_deref(), Some(project.as_str()));
    assert_eq!(bibliography.pmid(1), Some("101"));
    pubmed.join().unwrap();
    let requests = model.join().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["context"]["source_count"], 5);
    let (_, chat) = ChatStore::new(review.directory.path().into())
        .load()
        .await
        .unwrap();
    let cursor = chat.literature_cursor(Some(&project)).unwrap();
    assert_eq!(cursor["origin"]["survey"], true);
    assert_eq!(
        cursor["state"]["progress"]["pubmed_cursor"]["sent_query"],
        "melanoma"
    );
    assert!(chat.literature_cursor(None).is_none());
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn a_mounted_project_library_remains_a_choice_for_the_same_request() {
    // Isolate the mount setting from other tests that run concurrently.
    const CHILD: &str = "OMICFLOW_TEST_PROJECT_LIBRARY_ROUTING";
    if std::env::var_os(CHILD).is_none() {
        let executable = std::env::current_exe().unwrap();
        let output = crate::model_credentials::command_without_model_keys(&executable)
            .env(CHILD, "1")
            .env("OMICFLOW_WISP_STUDY", &executable)
            .arg("a_mounted_project_library_remains_a_choice_for_the_same_request")
            .output()
            .await
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && log.contains("1 passed"), "{log}");
        return;
    }
    let review = Review::configured().await;
    let projects = ProjectStore::new(review.directory.path().into());
    let project = projects.test_project(review.directory.path(), "library");
    std::fs::write(
        std::path::Path::new(&project).join(".mcp.json"),
        br#"{"mcpServers":{"wisp-study":{"type":"stdio","library":"L-routing"}}}"#,
    )
    .unwrap();
    let model = review.model(vec![
        r#"{"action":"discuss","message":"可以核对项目文献库。"}"#,
    ]);
    let turn = review
        .send("继续调研黑色素瘤的文献", FIRST, Some(&project))
        .await
        .unwrap();
    assert!(turn.answer.ends_with("可以核对项目文献库。"));
    let requests = model.join().unwrap();
    let offered = requests[0]["context"]["research_extensions"]
        .as_array()
        .unwrap();
    assert!(offered
        .iter()
        .any(|tool| tool["name"] == "wisp_study_search"));
    assert!(offered.iter().any(|tool| tool["name"] == "pubmed_search"));
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn starting_a_named_medical_survey_respects_the_pubmed_switch() {
    let review = Review::configured().await;
    let store = ChatStore::new(review.directory.path().into());
    ExtensionPreferences::set(&store, "pubmed", false)
        .await
        .unwrap();
    let model = review.model(vec![
        r#"{"action":"discuss","message":"当前可使用其他文献来源。"}"#,
    ]);
    let turn = review
        .send("继续调研黑色素瘤的文献", FIRST, None)
        .await
        .unwrap();
    assert!(turn.answer.ends_with("当前可使用其他文献来源。"));
    assert!(turn.source_urls.is_empty());
    let requests = model.join().unwrap();
    let offered = requests[0]["context"]["research_extensions"]
        .as_array()
        .unwrap();
    assert!(offered.iter().all(|tool| tool["name"] != "pubmed_search"));
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn a_medical_search_quoted_in_a_paper_remains_reading_material() {
    let review = Review::configured().await;
    let excerpt = "原文记录了一项待办：“继续调研黑色素瘤的文献”。";
    let model = review.model(vec![r#"{"answer":"该段原文描述的是待办。"}"#]);
    let turn = review
        .send(&format!("论文精读：{excerpt}"), FIRST, None)
        .await
        .unwrap();
    assert_eq!(turn.answer, "该段原文描述的是待办。");
    let requests = model.join().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["context"]["material"], excerpt);
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
}

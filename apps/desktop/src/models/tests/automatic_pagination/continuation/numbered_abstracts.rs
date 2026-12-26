use super::*;
use kagent_core::agent::research_loop::ResearchToolStatus;

const FOURTH: &str = "读第4篇的摘要";
const SECOND: &str = "读第2篇的摘要";
const CONTINUE: &str = "00000000-0000-4000-8000-000000000204";

impl Review {
    fn metadata(&self, expected_pmid: &'static str, row: Value) -> thread::JoinHandle<()> {
        let connector = self.connector.try_clone().unwrap();
        let result = json!({"structuredContent":{"articles":[row]}});
        thread::spawn(move || serve_pages(connector, vec![], Some((&[expected_pmid], result)), 0))
    }

    async fn read_from(
        &self,
        question: &str,
        id: &str,
        project: Option<&str>,
        bibliography: &str,
    ) -> Result<ChatTurn, String> {
        self.dispatch(question, id, project, Some(Receipt::Read(bibliography)))
            .await
    }
}

fn article(id: &str, abstract_text: &str) -> Value {
    json!({"identifiers":{"pmid":id}, "title":format!("Article {id}"), "abstract":abstract_text})
}

fn assert_read(turn: &ChatTurn, source_id: usize, pmid: &str, status: ResearchToolStatus) {
    let activity = turn.research_tool.as_ref().unwrap();
    assert_eq!(activity.status, status);
    let read = activity.pubmed_read.as_ref().unwrap();
    assert_eq!(read.bibliography_request_id, FIRST);
    assert_eq!(read.source_id, source_id);
    assert_eq!(read.pmid, pmid);
}

#[tokio::test]
async fn explicit_pubmed_read_snapshots_the_authorized_result_once() {
    let review = Review::configured().await;
    let store = ChatStore::new(review.directory.path().into());
    let project = Some("reading");
    let model = review.model(vec![SELECT, r#"{"answer":"初次取得的文献见 [5]。"}"#]);
    let mcp = review.page(0, 5, 10);
    review
        .send("请查5篇肝癌相关文献", FIRST, project)
        .await
        .unwrap();
    model.join().unwrap();
    mcp.join().unwrap();
    store
        .run(|c| {
            c.execute_batch("INSERT INTO passage_grants VALUES('reading',1,unixepoch()+86400)")
                .map_err(|e| e.to_string())
        })
        .await
        .unwrap();
    let text = "量化结果。".repeat(750);
    let metadata = review.metadata("104", article("104", &text));
    let read = review
        .read_from(FOURTH, NEXT_TURN, project, FIRST)
        .await
        .unwrap();
    metadata.join().unwrap();
    assert_read(&read, 4, "104", ResearchToolStatus::Succeeded);
    review
        .read_from(FOURTH, NEXT_TURN, project, FIRST)
        .await
        .unwrap();
    let (n, info, body): (usize, String, String) = store
        .run(|c| {
            c.query_row(
        "SELECT COUNT(*),info,body FROM saved_passages WHERE session=1 AND project='reading'",[],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(|e|e.to_string())
        })
        .await
        .unwrap();
    assert_eq!(n, 1);
    let info: Value = serde_json::from_str(&info).unwrap();
    assert_eq!(
        info["source"]["address"],
        "https://pubmed.ncbi.nlm.nih.gov/104/"
    );
    assert_eq!(info["source"]["number"], 4);
    assert_eq!(info["origin"], NEXT_TURN);
    assert_eq!(body, text);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn a_numbered_read_registers_the_doi_before_reopening_a_buffered_comparison() {
    use crate::research::sources::SEARCH_PAGE_FIXTURE;
    let review = Review::configured().await;
    let store = ChatStore::new(review.directory.path().into());
    store
        .write_research_setting(
            "agent",
            AgentSettings {
                max_search_pages: Some(2),
                ..AgentSettings::default()
            },
        )
        .await
        .unwrap();
    let page = review.page(0, 1, 1);
    let model = review.model(vec![
        r#"{"action":"research","tool":{"name":"pubmed_search","query":"liver cancer"},"secondary_index":"crossref"}"#,
        r#"{"answer":"首批文献见 [1] 和 [2]。"}"#,
    ]);
    let first = SEARCH_PAGE_FIXTURE
        .scope(
            |source, _| {
                assert_eq!(source, "crossref");
                let rows: Vec<_> = ["other", "SHARED", "next"].iter().map(|id| {
                    json!({"id":id,"title":id,"url":format!("https://doi.org/10.1234/{id}")})
                }).collect();
                json!({"records":rows,"has_more":false,"total":3})
            },
            review.send(
                "请从 PubMed 和 Crossref 检索 liver cancer 相关文献，总共只要2篇。",
                FIRST,
                None,
            ),
        )
        .await
        .unwrap();
    page.join().unwrap();
    model.join().unwrap();
    assert_eq!(first.source_urls.len(), 2);
    let mut record = article("101", "Previously unavailable passage.");
    record["identifiers"]["doi"] = "10.1234/shared".into();
    let lookup = review.metadata("101", record);
    review.send("读第1篇的摘要", NEXT_TURN, None).await.unwrap();
    lookup.join().unwrap();

    let model = review.model(vec![r#"{"answer":"新增题录见 [3]。"}"#]);
    let more = review.send("再查1篇", LAST, None).await.unwrap();
    let requests = model.join().unwrap();
    assert_eq!(more.agent_run.unwrap().tool_calls, 0);
    assert_eq!(requests[0]["context"]["source_count"], 3);
    assert!(more
        .source_urls
        .iter()
        .any(|url| url == "https://doi.org/10.1234/next"));
    let providers = &more.research_tool.unwrap().source_providers;
    assert_eq!(providers[0].providers, ["pubmed", "crossref"]);
    assert_eq!(providers[2].providers, ["crossref"]);
}

#[tokio::test]
async fn a_conflicting_or_empty_numbered_read_does_not_erase_verified_evidence() {
    let review = Review::first_page(10).await;
    let store = ChatStore::new(review.directory.path().into());
    let mut record = article("104", "Original fourth abstract.");
    record["identifiers"]["doi"] = "10.1234/original".into();
    let lookup = review.metadata("104", record);
    review.send(FOURTH, NEXT_TURN, None).await.unwrap();
    lookup.join().unwrap();
    let before = store.load().await.unwrap().1;
    for (question, pmid, doi) in [
        (FOURTH, "104", "10.1234/conflicting"),
        (SECOND, "102", "10.1234/original"),
    ] {
        let mut conflict = article(pmid, "Unverified text.");
        conflict["identifiers"]["doi"] = doi.into();
        let lookup = review.metadata(pmid, conflict);
        let error = review.send(question, LAST, None).await.unwrap_err();
        lookup.join().unwrap();
        assert!(error.contains("冲突"), "{error}");
        let after = store.load().await.unwrap().1;
        assert_eq!(
            after.literature_cursor(None),
            before.literature_cursor(None)
        );
    }
    let empty = review.metadata("104", article("104", "[Abstract not available]"));
    let read = review.send(FOURTH, CONTINUE, None).await.unwrap();
    empty.join().unwrap();
    assert_read(&read, 4, "104", ResearchToolStatus::NoResults);
    let reopened = store.load().await.unwrap().1;
    let row = &reopened.literature_cursor(None).unwrap()["state"]["collected"]["evidence"][3];
    assert_eq!(row["level"], "摘要");
    assert_eq!(row["text"], "Original fourth abstract.");
}

#[tokio::test]
async fn direct_pubmed_receipt_keeps_its_quote_heavy_abstract_through_two_readings() {
    let review = Review::first_page(10).await;
    let opening = "目的：比较两组终点。";
    let closing = "结论：主要终点相似。";
    let original = format!("{opening}{}{closing}", "\\\"".repeat(4950));
    let metadata = review.metadata("104", article("104", &original));
    let read = review
        .send("PubMed摘要：104", NEXT_TURN, None)
        .await
        .unwrap();
    metadata.join().unwrap();
    assert!(read.answer.contains(&original));
    assert!(read
        .research_tool
        .as_ref()
        .is_none_or(|activity| activity.database_searches.is_empty()));
    assert_no_calls(&review.provider);
    for (question, id) in [("请解读这篇论文", LAST), ("请精读这篇论文", CONTINUE)] {
        let model = review.model(vec![r#"{"answer":"研究报告了相似的主要终点。"}"#]);
        let answer = review.send(question, id, None).await.unwrap();
        assert_eq!(answer.answer, "研究报告了相似的主要终点。");
        let requests = model.join().unwrap();
        assert_eq!(requests.len(), 1);
        let material = requests[0]["context"]["material"].as_str().unwrap();
        assert!(material.contains("PMID 104") && material.contains(opening));
        assert!(material.ends_with(closing));
        assert_eq!(
            material
                .matches(crate::research::pubmed::ABSTRACT_GAP)
                .count(),
            1
        );
    }
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn long_numbered_abstract_survives_reopen_for_close_reading() {
    use kagent_core::agent::research::MAX_PAPER_MATERIAL_BYTES;

    let review = Review::first_page(10).await;
    let opening = "目的：比较两组的主要终点。";
    let conclusion = "结论：两组间未观察到主要终点的改善。";
    let original = format!(
        "{opening}{}{conclusion}",
        "随访期间按统一方法采集数据。".repeat(1100)
    );
    let mut record = article("104", &original);
    record["journal"] = json!({"title":"随访研究期刊"});
    let metadata = review.metadata("104", record);
    let read = review.send(FOURTH, NEXT_TURN, None).await.unwrap();
    metadata.join().unwrap();
    assert_read(&read, 4, "104", ResearchToolStatus::Succeeded);
    assert!(read.answer.len() > MAX_PAPER_MATERIAL_BYTES);
    assert!(read.answer.ends_with(conclusion));
    assert_no_calls(&review.provider);

    let model = review.model(vec![r#"{"answer":"该文报告两组主要终点没有改善。"}"#]);
    let followup = review.send("请解读这篇论文", LAST, None).await.unwrap();
    let requests = model.join().unwrap();
    assert_eq!(requests.len(), 1);
    let material = requests[0]["context"]["material"].as_str().unwrap();
    assert!(material.len() <= MAX_PAPER_MATERIAL_BYTES);
    assert!(material.contains("Article 104") && material.contains("PMID 104"));
    assert!(material.contains(opening) && material.ends_with(conclusion));
    assert_eq!(
        material
            .matches(crate::research::pubmed::ABSTRACT_GAP)
            .count(),
        1
    );
    assert_eq!(followup.answer, "该文报告两组主要终点没有改善。");
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn ordinal_reads_after_reopen_use_persisted_pmids_and_preserve_the_next_search_page() {
    let review = Review::first_page(10).await;
    let mut fourth_record = article("104", "Fetched abstract of the fourth paper.");
    fourth_record["journal"] = json!({"title":"Fourth paper journal"});
    let fourth = review.metadata("104", fourth_record);
    let typed = review.send(FOURTH, NEXT_TURN, None).await.unwrap();
    fourth.join().unwrap();
    assert_read(&typed, 4, "104", ResearchToolStatus::Succeeded);
    assert!(typed
        .answer
        .contains("Fetched abstract of the fourth paper."));
    assert!(typed.answer.contains("来源 [4]"));
    assert!(typed.answer.contains("Fourth paper journal"));
    assert_no_calls(&review.provider);

    // The latest turn is now an abstract. Its bibliography still resolves [2] after a restart.
    let second = review.metadata(
        "102",
        article("102", "Fetched abstract of the second paper."),
    );
    let follow_up = review.send(SECOND, LAST, None).await.unwrap();
    second.join().unwrap();
    assert_read(&follow_up, 2, "102", ResearchToolStatus::Succeeded);
    assert!(follow_up
        .answer
        .contains("Fetched abstract of the second paper."));
    let replayed = review.send(FOURTH, NEXT_TURN, None).await.unwrap();
    assert_eq!(replayed.answer, typed.answer);
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);

    let model = review.model(vec![r#"{"answer":"追加的文献见 [10]。"}"#]);
    let page = review.page(5, 5, 10);
    let next = review.send("继续检索", CONTINUE, None).await.unwrap();
    page.join().unwrap();
    let contexts = model.join().unwrap();
    assert_eq!(contexts.len(), 1);
    let observations = contexts[0]["context"]["observations"].as_array().unwrap();
    for (id, expected) in [
        (2, "Fetched abstract of the second paper."),
        (4, "Fetched abstract of the fourth paper."),
    ] {
        let source = observations.iter().find(|row| row["id"] == id).unwrap();
        assert_eq!(source["level"], "摘要");
        assert_eq!(source["text"], expected);
        if id == 4 {
            assert_eq!(source["bibliography"]["journal"], "Fourth paper journal");
        } else {
            assert!(source.get("bibliography").is_none());
        }
    }
    assert_eq!(next.source_urls.len(), 10);
    assert!(next.answer.contains("[10] Article 110"));
}

#[tokio::test]
async fn button_replay_reopens_its_source_and_validates_both_request_ids() {
    let review = Review::first_page(10).await;
    let store = ChatStore::new(review.directory.path().into());
    let second = review.metadata("102", article("102", "Original second abstract."));
    let clicked = review
        .read_from(SECOND, NEXT_TURN, None, FIRST)
        .await
        .unwrap();
    second.join().unwrap();
    assert_read(&clicked, 2, "102", ResearchToolStatus::Succeeded);
    let fourth = review.metadata("104", article("104", "Subsequent fourth abstract."));
    review.send(FOURTH, LAST, None).await.unwrap();
    fourth.join().unwrap();
    ExtensionPreferences::set(&store, "pubmed", false)
        .await
        .unwrap();
    let replay = review
        .read_from(SECOND, NEXT_TURN, None, FIRST)
        .await
        .unwrap();
    assert_eq!(replay.answer, clicked.answer);
    assert_eq!(replay.request_id, clicked.request_id);
    assert!(review
        .read_from(SECOND, NEXT_TURN, None, LAST)
        .await
        .is_err());
    assert!(review
        .read_from(FOURTH, NEXT_TURN, None, FIRST)
        .await
        .is_err());
    assert_eq!(store.load().await.unwrap().1.history().len(), 3);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn project_scope_and_the_pubmed_switch_apply_before_numbered_lookup() {
    let review = Review::first_page(10).await;
    let store = ChatStore::new(review.directory.path().into());
    let foreign = review
        .read_from(FOURTH, NEXT_TURN, Some("another-project"), FIRST)
        .await;
    let message = foreign.map_or_else(|error| error, |turn| turn.answer);
    assert!(
        !message.contains("Article 104") && !message.contains("PMID 104"),
        "{message}"
    );
    assert_eq!(store.load().await.unwrap().1.history().len(), 1);
    ExtensionPreferences::set(&store, "pubmed", false)
        .await
        .unwrap();
    let disabled = review.send(FOURTH, LAST, None).await;
    let message = disabled.map_or_else(|error| error, |turn| turn.answer);
    assert!(
        message.contains("关闭") || message.contains("启用"),
        "{message}"
    );
    assert!(store
        .load()
        .await
        .unwrap()
        .1
        .literature_cursor(None)
        .is_some());
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn wrong_pmid_is_never_shown_and_an_absent_abstract_is_reported_as_such() {
    let review = Review::first_page(10).await;
    let wrong = review.metadata("104", article("999", "Unrelated text from another paper."));
    let result = review.send(FOURTH, NEXT_TURN, None).await;
    wrong.join().unwrap();
    let message = result.map_or_else(
        |error| error,
        |turn| {
            assert_eq!(
                turn.research_tool.unwrap().status,
                ResearchToolStatus::Failed
            );
            turn.answer
        },
    );
    assert!(!message.contains("Unrelated text") && !message.contains("Article 999"));
    let retry = review.metadata(
        "104",
        article("104", "Correct fourth abstract after retry."),
    );
    let recovered = review.send(FOURTH, NEXT_TURN, None).await.unwrap();
    retry.join().unwrap();
    assert!(recovered
        .answer
        .contains("Correct fourth abstract after retry."));
    let missing = review.metadata("102", article("102", "[Abstract not available]"));
    let empty = review.read_from(SECOND, LAST, None, FIRST).await.unwrap();
    missing.join().unwrap();
    assert_read(&empty, 2, "102", ResearchToolStatus::NoResults);
    assert!(empty.answer.contains("摘要") && !empty.answer.contains("Abstract not available"));
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn selecting_an_older_bibliography_does_not_attach_the_newer_search_cursor() {
    read_older_bibliography(false).await;
}

#[tokio::test]
async fn archived_bibliography_supports_explicit_and_followup_reads_after_reopen() {
    read_older_bibliography(true).await;
}

async fn read_older_bibliography(archive: bool) {
    let review = Review::configured().await;
    let quick = review.page(0, 5, 10);
    review.send("PubMed检索：肝癌", FIRST, None).await.unwrap();
    quick.join().unwrap();
    if archive {
        let store = ChatStore::new(review.directory.path().into());
        for i in 0..16 {
            let (revision, mut chat) = store.load().await.unwrap();
            chat.record_job_report(&format!("job {i}"), "saved".into());
            store.save(revision, chat).await.unwrap();
        }
        assert!(store
            .load()
            .await
            .unwrap()
            .1
            .pubmed_bibliography(FIRST)
            .is_none());
        assert!(review
            .read_from(FOURTH, LAST, Some("other-project"), FIRST)
            .await
            .is_err());
        assert!(review.send(FOURTH, LAST, None).await.is_err());
        assert_no_calls(&review.connector);
    }
    let model = review.model(vec![SELECT, r#"{"answer":"检索结果见 [5]。"}"#]);
    let page = review.page(0, 5, 10);
    let newer = review
        .send("请查5篇肝癌相关文献", NEXT_TURN, None)
        .await
        .unwrap();
    model.join().unwrap();
    page.join().unwrap();
    assert!(newer.research_tool.unwrap().can_continue);
    assert!(review
        .read_from("读第 8 篇摘要", LAST, None, FIRST)
        .await
        .is_err());
    let fourth = review.metadata(
        "104",
        article("104", "Abstract from the quick bibliography."),
    );
    let old = review.read_from(FOURTH, LAST, None, FIRST).await.unwrap();
    fourth.join().unwrap();
    assert_read(&old, 4, "104", ResearchToolStatus::Succeeded);
    assert!(!old.research_tool.unwrap().can_continue);
    let (_, chat) = ChatStore::new(review.directory.path().into())
        .load()
        .await
        .unwrap();
    assert_eq!(chat.current_pubmed_bibliography_id(), Some(FIRST));
    assert!(chat.literature_cursor(None).is_none());
    if archive {
        let second = review.metadata("102", article("102", "Second abstract from the archive."));
        let next = review.send(SECOND, CONTINUE, None).await.unwrap();
        second.join().unwrap();
        assert_read(&next, 2, "102", ResearchToolStatus::Succeeded);
        let store = ChatStore::new(review.directory.path().into());
        let tail = store.load().await.unwrap().1;
        assert_eq!(tail.history().len(), 16);
        assert!(tail
            .history()
            .iter()
            .all(|turn| turn.request_id.as_deref() != Some(FIRST)));
        assert_eq!(
            store.active_transcript(None).await.unwrap().history().len(),
            20
        );
    }
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn numbered_read_enriches_offline_summary_of_direct_pubmed_results() {
    let review = Review::configured().await;
    let page = review.page_for_query(0, 5, 10, "urban heat island");
    review
        .send("PubMed检索：urban heat island", FIRST, None)
        .await
        .unwrap();
    page.join().unwrap();
    let text = "Temperatures were slightly higher in the city.";
    let meta = review.metadata("102", article("102", text));
    let read = review.send(SECOND, NEXT_TURN, None).await.unwrap();
    meta.join().unwrap();
    assert_read(&read, 2, "102", ResearchToolStatus::Succeeded);
    let next = review.send("离线总结这些论文", LAST, None).await.unwrap();
    assert_eq!(next.source_urls, ["https://pubmed.ncbi.nlm.nih.gov/102/"]);
    assert!(next.answer.contains(text), "{}", next.answer);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn numbered_read_enriches_exhausted_search_without_replacing_other_abstracts() {
    let review = Review::configured().await;
    let project = Some("graphs");
    let page = review.page_for_query(0, 2, 2, "graph learning");
    let model = review.model(vec![
        r#"{"action":"research","tool":{"name":"pubmed_search","query":"graph learning","count":2}}"#,
        r#"{"answer":"首篇有可核对的摘要 [1]。"}"#,
        r#"{"answer":"这两篇使用了不同的验证方案 [1][2]。"}"#,
    ]);
    let original = review
        .send("请查两篇 graph learning 论文并总结主要发现", FIRST, project)
        .await
        .unwrap();
    page.join().unwrap();
    assert!(!original.research_tool.unwrap().can_continue);
    let text = "A second validation scheme was used.";
    let meta = review.metadata("102", article("102", text));
    review.send(SECOND, NEXT_TURN, project).await.unwrap();
    meta.join().unwrap();
    review
        .send("给我原始检索结果的全部链接", LAST, project)
        .await
        .unwrap();
    let summary = review
        .send("请总结这些论文", CONTINUE, project)
        .await
        .unwrap();
    let calls = model.join().unwrap();
    let rows = calls[2]["context"]["observations"].as_array().unwrap();
    let first = rows.iter().find(|row| row["id"] == 1).unwrap();
    assert!(first["text"]
        .as_str()
        .unwrap()
        .contains("Verified abstract"));
    let second = rows.iter().find(|row| row["id"] == 2).unwrap();
    assert_eq!(second["level"], "摘要");
    assert_eq!(second["text"], text);
    let evidence = summary.research_tool.unwrap().source_evidence.unwrap();
    assert_eq!(evidence.sources[1].text.as_deref(), Some(text));
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn numbered_read_cannot_enrich_a_new_bibliography_with_the_same_pmids() {
    let review = Review::configured().await;
    let page = review.page_for_query(0, 5, 10, "urban heat island");
    review
        .send("PubMed检索：urban heat island", FIRST, None)
        .await
        .unwrap();
    page.join().unwrap();
    let old = "Old result from an independent bibliography.";
    let meta = review.metadata("102", article("102", old));
    review.send(SECOND, NEXT_TURN, None).await.unwrap();
    meta.join().unwrap();
    let page = review.page_for_query(0, 5, 10, "urban temperature");
    review
        .send("PubMed检索：urban temperature", LAST, None)
        .await
        .unwrap();
    page.join().unwrap();
    let summary = review
        .send("离线总结这些论文", CONTINUE, None)
        .await
        .unwrap();
    assert!(summary.answer.contains("只有题录"), "{}", summary.answer);
    assert!(!summary.answer.contains(old));
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn numbered_read_summary_keeps_both_selected_abstracts_after_link_replays() {
    let review = Review::configured().await;
    let project = Some("urban");
    let page = review.page_for_query(0, 5, 5, "urban temperature");
    review
        .send("PubMed检索：urban temperature", FIRST, project)
        .await
        .unwrap();
    page.join().unwrap();
    for (request, question, pmid, text) in [
        (NEXT_TURN, SECOND, "102", "Abstract on urban shade."),
        (LAST, FOURTH, "104", "Abstract on temperature."),
    ] {
        let meta = review.metadata(pmid, article(pmid, text));
        review.send(question, request, project).await.unwrap();
        meta.join().unwrap();
    }
    for _ in 0..17 {
        let id = uuid::Uuid::new_v4().to_string();
        review
            .send("给我第 2、4 篇论文的链接", &id, project)
            .await
            .unwrap();
    }
    for unrelated in [Some("forestry"), None] {
        let id = uuid::Uuid::new_v4().to_string();
        let error = review
            .send("离线总结这些论文", &id, unrelated)
            .await
            .unwrap_err();
        assert!(error.contains("没有可核对的文献"), "{error}");
    }
    let summary = review
        .send("离线总结这些论文", CONTINUE, project)
        .await
        .unwrap();
    assert!(
        summary.answer.contains("Abstract on urban shade."),
        "{}",
        summary.answer
    );
    assert!(summary.answer.contains("Abstract on temperature."));
    assert_eq!(
        summary.source_urls,
        [
            "https://pubmed.ncbi.nlm.nih.gov/102/",
            "https://pubmed.ncbi.nlm.nih.gov/104/"
        ]
    );
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

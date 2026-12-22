use super::*;
mod abstract_minimum;
mod bibliographic_metadata;
mod crossref_quantity;
mod findings_citations;
mod fixed_page;
mod index_comparison;
mod live_melanoma;
mod local_medical_route;
mod numbered_abstracts;
mod publication_years;
mod retrieval_progress;
mod summary_followup;
mod survey_abstracts;
mod synthesis_transport;
mod transport_retry;
use crate::research::extensions::ExtensionPreferences;

const FIRST: &str = "00000000-0000-4000-8000-000000000201";
const NEXT_TURN: &str = "00000000-0000-4000-8000-000000000202";
const LAST: &str = "00000000-0000-4000-8000-000000000203";
tokio::task_local! {
    static DATABASE_EVENTS: std::cell::RefCell<Vec<Value>>;
}

async fn database_events<F: std::future::Future>(work: F) -> (F::Output, Vec<Value>) {
    DATABASE_EVENTS
        .scope(Default::default(), async {
            let result = work.await;
            let events = DATABASE_EVENTS.with(|events| events.take());
            assert!(events
                .iter()
                .enumerate()
                .all(|(i, e)| e["revision"] == i + 1));
            (result, events)
        })
        .await
}

struct Review {
    directory: tempfile::TempDir,
    selection: ModelSelection,
    provider: TcpListener,
    connector: TcpListener,
}

enum Receipt<'a> {
    Continue(&'a str),
    Read(&'a str),
}

impl Review {
    async fn assert_receipt_intent(&self, turn: &ChatTurn, expected: Option<&str>) {
        use crate::chat_receipt::ChatReceipt;
        let store = ChatStore::new(self.directory.path().into());
        let chat = store.active_transcript(None).await.unwrap();
        let saved = chat
            .history()
            .iter()
            .find(|t| t.request_id == turn.request_id)
            .unwrap();
        for receipt in [
            ChatReceipt::sent(turn.clone(), &store, None).await,
            ChatReceipt::from_history(saved, &chat, None),
        ] {
            let fields = serde_json::to_value(receipt).unwrap();
            assert_eq!(fields["request_id"], turn.request_id.as_deref().unwrap());
            assert_eq!(
                fields.get("continuation_intent"),
                expected.map(Value::from).as_ref()
            );
        }
    }

    async fn configured() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = ChatStore::new(directory.path().into());
        store
            .write_research_setting(
                "agent",
                AgentSettings {
                    max_search_pages: Some(1),
                    ..AgentSettings::default()
                },
            )
            .await
            .unwrap();
        let provider = TcpListener::bind("127.0.0.1:0").unwrap();
        let connector = TcpListener::bind("127.0.0.1:0").unwrap();
        let selection = ModelPicker::default()
            .add(
                &store,
                ModelSelection {
                    provider: Provider::Custom,
                    model: Some("scripted".into()),
                    base_url: Some(format!("http://{}/v1/", provider.local_addr().unwrap())),
                },
            )
            .await
            .unwrap();
        Self {
            directory,
            selection,
            provider,
            connector,
        }
    }

    async fn first_page(total: usize) -> Self {
        let review = Self::configured().await;
        let model = review.model(vec![SELECT, r#"{"answer":"初次取得的文献见 [5]。"}"#]);
        let mcp = review.page(0, 5, total);
        let turn = review
            .send("请查5篇肝癌相关文献", FIRST, None)
            .await
            .unwrap();
        assert_eq!(turn.source_urls.len(), 5);
        assert!(turn.research_tool.unwrap().can_continue);
        assert_eq!(model.join().unwrap().len(), 2);
        mcp.join().unwrap();
        review
    }

    fn model(
        &self,
        replies: Vec<impl AsRef<str> + Send + 'static>,
    ) -> thread::JoinHandle<Vec<Value>> {
        let provider = self.provider.try_clone().unwrap();
        thread::spawn(move || {
            replies
                .into_iter()
                .map(|response| {
                    let (_, packet) = mock_exchange(&provider, "200 OK", |_, _| {
                        reply(response.as_ref(), "stop").to_string()
                    });
                    serde_json::from_str(packet["messages"][1]["content"].as_str().unwrap())
                        .unwrap()
                })
                .collect()
        })
    }

    fn page(&self, offset: usize, size: usize, total: usize) -> thread::JoinHandle<()> {
        self.page_for_query(offset, size, total, "liver cancer")
    }

    fn page_for_query(
        &self,
        offset: usize,
        size: usize,
        total: usize,
        query: &'static str,
    ) -> thread::JoinHandle<()> {
        let connector = self.connector.try_clone().unwrap();
        thread::spawn(move || {
            serve_pages_for_query(connector, vec![(offset, size, false)], None, total, query)
        })
    }

    async fn send(
        &self,
        question: &str,
        id: &str,
        project: Option<&str>,
    ) -> Result<ChatTurn, String> {
        self.send_from(question, id, project, None).await
    }

    // Reopen SQLite on every call, as after a restart. Only the external fixtures keep running.
    async fn send_from(
        &self,
        question: &str,
        id: &str,
        project: Option<&str>,
        source: Option<&str>,
    ) -> Result<ChatTurn, String> {
        self.dispatch(question, id, project, source.map(Receipt::Continue))
            .await
    }

    async fn dispatch(
        &self,
        question: &str,
        id: &str,
        project: Option<&str>,
        receipt: Option<Receipt<'_>>,
    ) -> Result<ChatTurn, String> {
        let endpoint = format!("http://{}/mcp", self.connector.local_addr().unwrap());
        tokio::time::timeout(
            Duration::from_secs(6),
            FIXTURE_ENDPOINT.scope(endpoint, self.run_turn(question, id, project, receipt)),
        )
        .await
        .expect("unexpected request to a model or MCP without a prepared response")
    }

    async fn run_turn(
        &self,
        question: &str,
        id: &str,
        project: Option<&str>,
        receipt: Option<Receipt<'_>>,
    ) -> Result<ChatTurn, String> {
        let store = ChatStore::new(self.directory.path().into());
        let console = LocalConsole::default();
        let agent = DesktopAgent {
            max_iterations: None,
            progress: None,
            store: &store,
            projects: &ProjectStore::new(self.directory.path().into()),
            session_id: None,
            fleet: &FleetMonitor::new(),
            routes: &Dispatcher::default(),
            model_selection: Some(&self.selection),
            console: Scope {
                console: &console,
                project,
            },
        };
        Recorder::with_database_updates(
            console.clone(),
            project.map(str::to_owned),
            |_| {},
            |snapshot| {
                let _ =
                    DATABASE_EVENTS.try_with(|events| events.borrow_mut().push(json!(snapshot)));
            },
        )
        .run(async {
            match receipt {
                None => respond(&agent, question, Some(id)).await,
                Some(Receipt::Continue(source)) => {
                    Box::pin(agent.continue_from_receipt(question, Some(id), source)).await
                }
                Some(Receipt::Read(source)) => {
                    Box::pin(agent.read_from_bibliography(question, Some(id), source)).await
                }
            }
        })
        .await
    }
}

fn assert_no_calls(listener: &TcpListener) {
    listener.set_nonblocking(true).unwrap();
    let result = listener.accept();
    listener.set_nonblocking(false).unwrap();
    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
}

#[tokio::test]
async fn custom_paper_search_requires_a_structured_abstract_for_findings() {
    for (field, reason) in [
        ("abstract", StopReason::Completed),
        ("description", StopReason::InsufficientEvidence),
    ] {
        let review = Review::configured().await;
        let store = ChatStore::new(review.directory.path().into());
        let project = ProjectStore::new(review.directory.path().into())
            .test_project(review.directory.path(), "custom-index");
        let text = "The observed outcome differed between groups.";
        let peer = crate::research::custom_mcp::approved_search_fixture(
            &store,
            &project,
            json!({"title":"Sleep study","doi":"10.1000/fixture",(field):text}),
        )
        .await;
        let mut replies = vec![
            r#"{"action":"research","tool":{"name":"source_search","source":"mcp:local-index:search_papers","query":"sleep"}}"#,
        ];
        if field == "abstract" {
            replies.push(r#"{"answer":"本次检索取得的摘要见 [1]。"}"#);
        }
        let model = review.model(replies);
        let turn = review
            .send(
                "请检索 sleep 文献，先读至少一篇摘要，再总结主要发现。",
                FIRST,
                Some(&project),
            )
            .await
            .unwrap();
        assert_eq!(turn.agent_run.unwrap().stop_reason, reason);
        peer.join().unwrap();
        let requests = model.join().unwrap();
        assert_eq!(turn.source_urls, ["https://doi.org/10.1000/fixture"]);
        if field == "abstract" {
            let observation = &requests[1]["context"]["observations"][0];
            assert_eq!(observation["level"], "摘要");
            assert_eq!(observation["text"], text);
            assert!(turn.answer.contains("本次检索取得的摘要见 [1]"));
        } else {
            assert!(turn.answer.contains("本次可供综述核对的摘要有 0 篇"));
        }
        assert_no_calls(&review.provider);
    }
}

#[tokio::test]
async fn findings_without_readable_abstracts_return_evidence_limits_without_model_prose() {
    for lookup_failed in [false, true] {
        let review = Review::configured().await;
        ChatStore::new(review.directory.path().into())
            .write_research_setting(
                "agent",
                AgentSettings {
                    max_context_sources: Some(2),
                    ..AgentSettings::default()
                },
            )
            .await
            .unwrap();

        let result = if lookup_failed {
            json!({"isError":true})
        } else {
            json!({"structuredContent":{"articles":[
                {"identifiers":{"pmid":"106"},"abstract":null},
                {"identifiers":{"pmid":"107"},"abstract":null}
            ]}})
        };
        let model = review.model(vec![SELECT, r#"{"action":"read_next","count":2}"#]);
        let connector = review.connector.try_clone().unwrap();
        let mcp = thread::spawn(move || {
            serve_pubmed_pages(
                connector,
                vec![(0, 5, false), (5, 2, false)],
                Some((&["106", "107"], result)),
                7,
                "liver cancer",
                |_| None,
            );
        });
        let turn = review
            .send("请在 PubMed 调研7篇肝癌论文并总结主要发现", FIRST, None)
            .await
            .unwrap();
        assert_eq!(turn.source_urls.len(), 7);
        assert!(turn.answer.contains("研究结果尚无法核对"));
        assert!(turn.answer.contains("缺少结果证据"));
        assert_eq!(turn.answer.contains("补充摘要读取未完成"), lookup_failed);
        assert!(turn.answer.contains("[7] Article 107"));
        assert!(turn
            .research_tool
            .as_ref()
            .unwrap()
            .synthesis_sources
            .is_none());
        let run = turn.agent_run.unwrap();
        let reason = if lookup_failed {
            StopReason::ToolError
        } else {
            StopReason::InsufficientEvidence
        };
        assert_eq!(
            (run.iterations, run.tool_calls, run.stop_reason),
            (2, 3, reason)
        );
        assert_eq!(model.join().unwrap().len(), 2);
        mcp.join().unwrap();
        assert_no_calls(&review.provider);
    }
}

#[tokio::test]
async fn a_survey_can_fetch_more_pages_with_the_last_model_call_reserved_for_synthesis() {
    let review = Review::configured().await;
    let store = ChatStore::new(review.directory.path().into());
    disable_other_indexes(&store).await;
    store
        .write_research_setting(
            "agent",
            AgentSettings {
                max_iterations: 1,
                ..AgentSettings::default()
            },
        )
        .await
        .unwrap();
    let provider = review.model(vec![
        r#"{"answer":"已读摘要见 [1]。第三批取得的题录见 [15]。"}"#,
    ]);
    let connector = review.connector.try_clone().unwrap();
    let mcp = thread::spawn(move || {
        serve_pages(
            connector,
            vec![(0, 5, false), (5, 5, false), (10, 5, false)],
            None,
            40,
        )
    });
    let turn = review
        .send("帮我调研一下肝癌相关文献", FIRST, None)
        .await
        .unwrap();
    mcp.join().unwrap();
    let requests = provider.join().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["context"]["source_count"], 15);
    let run = turn.agent_run.unwrap();
    assert_eq!(
        (run.iterations, run.tool_calls, run.stop_reason),
        (1, 3, StopReason::Completed)
    );
    assert!(turn.answer.contains("第三批取得的题录见 [15]"));
}

#[tokio::test]
async fn chinese_pubmed_topic_uses_the_last_round_for_verified_retrieval() {
    let review = Review::configured().await;
    ChatStore::new(review.directory.path().into())
        .write_research_setting(
            "agent",
            AgentSettings {
                max_iterations: 2,
                ..AgentSettings::default()
            },
        )
        .await
        .unwrap();
    let model = review.model(vec![
        r#"{"action":"research","tool":{"name":"pubmed_search","query":"葡萄膜炎"}}"#,
        r#"{"query":"uveitis"}"#,
    ]);
    let mcp = review.page_for_query(0, 5, 5, "uveitis");
    let turn = review
        .send("请调研5篇葡萄膜炎的文献", FIRST, None)
        .await
        .unwrap();
    let requests = model.join().unwrap();
    assert_eq!(requests[1]["question"], "葡萄膜炎");
    assert_eq!(requests[1]["context"], json!({"previous_query":null}));
    assert_eq!(turn.source_urls.len(), 5);
    assert!(turn.answer.contains("[1] Article 101"));
    assert!(turn.answer.contains("已用完本次模型轮数"));
    let run = turn.agent_run.unwrap();
    assert_eq!(
        (run.iterations, run.max_iterations, run.tool_calls),
        (2, 2, 1)
    );
    assert!(turn.research_tool.unwrap().synthesis_sources.is_none());
    mcp.join().unwrap();
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn a_chinese_topic_recovers_from_zero_hits_and_reuses_the_accepted_query() {
    let review = Review::configured().await;
    let store = ChatStore::new(review.directory.path().into());
    disable_other_indexes(&store).await;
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
    let question = "继续调研葡萄膜炎的文献";
    let model = review.model(vec![
        r#"{"action":"research","tool":{"name":"pubmed_search","query":"葡萄膜炎"}}"#,
        r#"{"query":"uveal inflammation"}"#,
        r#"{"query":"uveitis"}"#,
        r#"{"answer":"第一批题录见 [1] 和 [5]。"}"#,
    ]);
    let connector = review.connector.try_clone().unwrap();
    let mcp = thread::spawn(move || {
        serve_pages_for_query(
            connector.try_clone().unwrap(),
            vec![(0, 5, false)],
            None,
            0,
            "uveal inflammation",
        );
        serve_pages_for_query(connector, vec![(0, 5, false)], None, 10, "uveitis");
    });
    let first = review.send(question, FIRST, None).await.unwrap();
    let requests = model.join().unwrap();
    mcp.join().unwrap();
    assert_eq!(requests[1]["question"], "葡萄膜炎");
    assert_eq!(requests[1]["context"], json!({"previous_query":null}));
    assert_eq!(
        requests[2]["context"],
        json!({"previous_query":"uveal inflammation"})
    );
    assert_eq!(requests[3]["context"]["source_count"], 5);
    assert_eq!(first.source_urls.len(), 5);
    assert!(first.research_tool.as_ref().unwrap().can_continue);
    assert!(first.answer.contains("第一批题录见 [1] 和 [5]"));
    assert_eq!(first.agent_run.unwrap().tool_calls, 2);

    let model = review.model(vec![
        r#"{"answer":"此前已核对的摘要见 [1]。补充题录见 [6] 和 [10]。"}"#,
    ]);
    let mcp = review.page_for_query(5, 5, 10, "uveitis");
    let resumed = review.send(question, NEXT_TURN, None).await.unwrap();
    let requests = model.join().unwrap();
    mcp.join().unwrap();
    assert_eq!(requests[0]["context"]["source_count"], 10);
    assert_eq!(resumed.source_urls.len(), 10);
    assert!(resumed.answer.contains("补充题录见 [6] 和 [10]"));
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn naming_the_same_topic_continues_the_saved_search_after_reopen() {
    let review = Review::configured().await;
    let question = "继续调研黑色素瘤的文献";
    // This provider can synthesize a grounded answer, but cannot select a research tool.
    let model = review.model(vec![r#"{"answer":"已取得的摘要见 [1]，首批题录见 [5]。"}"#]);
    let page = review.page_for_query(0, 5, 10, "melanoma");
    let result = review.send(question, FIRST, None).await;
    let requests = model.join().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0]["context"]["source_count"], 5,
        "the first model request must already include PubMed evidence: {result:?}"
    );
    let first = result.unwrap();
    assert!(first.answer.contains("首批题录见 [5]"));
    assert_eq!(first.agent_run.unwrap().iterations, 1);
    assert!(requests[0]["context"]["observations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["id"] == 1 && row["level"] == "摘要"));
    page.join().unwrap();

    let model = review.model(vec![r#"{"answer":"两次收录的题录见 [1] 和 [10]。"}"#]);
    let page = review.page_for_query(5, 5, 10, "melanoma");
    let resumed = review.send(question, NEXT_TURN, None).await.unwrap();
    assert_eq!(resumed.source_urls.len(), 10);
    assert_eq!(model.join().unwrap()[0]["context"]["source_count"], 10);
    page.join().unwrap();
    let replay = review.send(question, NEXT_TURN, None).await.unwrap();
    assert_eq!(replay.answer, resumed.answer);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn continue_after_reopen_uses_the_original_pubmed_cursor_and_keeps_prior_citations() {
    let review = Review::first_page(10).await;
    let model = review.model(vec![
        r#"{"answer":"结合两次检索的文献 [1] 和 [10] 整理。"}"#,
    ]);
    let mcp = review.page(5, 5, 10);
    let turn = review.send("继续检索", NEXT_TURN, None).await.unwrap();
    assert_eq!(turn.user, "继续检索");
    assert!(turn.answer.contains("结合两次检索的文献"));
    assert!(turn.answer.contains("[1] Article 101") && turn.answer.contains("[10] Article 110"));
    assert_eq!(turn.source_urls.len(), 10);
    assert!(!turn.research_tool.as_ref().unwrap().can_continue);
    let requests = model.join().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["context"]["source_count"], 10);
    assert!(requests[0].to_string().contains("肝癌"));
    mcp.join().unwrap();

    let replay = review.send("继续检索", NEXT_TURN, None).await.unwrap();
    assert_eq!(replay.source_urls, turn.source_urls);
    assert_eq!(replay.answer, turn.answer);
    let exhausted = review.send("继续", LAST, None).await.unwrap();
    assert!(exhausted.answer.contains("PubMed") || exhausted.answer.contains("文献"));
    assert!(!exhausted.answer.contains("服务器"));
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn link_replay_keeps_the_search_page_but_never_owns_the_continue_button() {
    let review = Review::first_page(10).await;
    let links = review
        .send("给我第 1、4 篇论文的链接", NEXT_TURN, None)
        .await
        .unwrap();
    assert_eq!(links.mode, "replay");
    assert_eq!(links.source_urls.len(), 2);
    let store = ChatStore::new(review.directory.path().into());
    let (_, chat) = store.load().await.unwrap();
    assert_eq!(chat.research_focus().unwrap().origin, FIRST);
    assert_eq!(
        chat.latest_task().unwrap().request_id.as_deref(),
        Some(FIRST)
    );
    assert!(chat.literature_cursor_for_receipt(None, FIRST).is_some());
    assert!(chat
        .literature_cursor_for_receipt(None, NEXT_TURN)
        .is_none());
    assert!(chat.literature_cursor(Some("another")).is_none());
    let wrong_project = review
        .send("继续", LAST, Some("another"))
        .await
        .unwrap_err();
    assert!(wrong_project.contains("项目"));
    assert!(!wrong_project.contains("肝癌") && !wrong_project.contains("Article"));
    assert!(review
        .send_from("继续检索", LAST, None, Some(NEXT_TURN))
        .await
        .is_err());
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);

    let model = review.model(vec![r#"{"answer":"后续取得的文献见 [10]。"}"#]);
    let page = review.page(5, 5, 10);
    let next = review.send("继续检索", LAST, None).await.unwrap();
    assert_eq!(next.source_urls.len(), 10, "{}", next.answer);
    assert_eq!(next.source_urls[3], links.source_urls[1]);
    page.join().unwrap();
    assert_eq!(model.join().unwrap()[0]["context"]["source_count"], 10);
}

#[tokio::test]
async fn link_replay_cannot_resume_an_unrelated_selection_or_bibliography() {
    let review = Review::first_page(10).await;
    review
        .send("给我第 2 篇论文的链接", NEXT_TURN, None)
        .await
        .unwrap();
    let store = ChatStore::new(review.directory.path().into());
    let (revision, mut chat) = store.load().await.unwrap();
    let original = chat.research_focus().unwrap().clone();
    let mut changed = original.clone();
    changed.selection = Some(vec![3]);
    chat.set_research_focus(changed);
    store.save(revision, chat).await.unwrap();
    assert!(review.send("继续检索", LAST, None).await.is_err());
    assert!(review.send("读第 2 篇摘要", LAST, None).await.is_err());
    let (revision, mut chat) = store.load().await.unwrap();
    chat.set_research_focus(original.clone());
    let mut cursor = chat.literature_cursor(None).unwrap().clone();
    cursor["state"]["collected"]["evidence"]
        .as_array_mut()
        .unwrap()
        .swap(0, 1);
    chat.remember_literature_cursor(None, FIRST, cursor);
    store.save(revision, chat).await.unwrap();
    assert!(review.send("继续检索", LAST, None).await.is_err());
    let (_, mut chat) = store.load().await.unwrap();
    assert_eq!(chat.history().len(), 2);
    let mut other = original.clone();
    other.origin = LAST.to_owned();
    chat.set_research_focus(other);
    chat.set_research_focus(original);
    assert!(chat.literature_cursor(None).is_none());
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn link_replay_and_numbered_read_keep_enriched_evidence_after_archiving() {
    let review = Review::first_page(10).await;
    let question = "给我第 2 篇论文的链接";
    let links = review.send(question, NEXT_TURN, None).await.unwrap();
    assert_eq!(links.source_urls.len(), 1);
    let connector = review.connector.try_clone().unwrap();
    let text = "New abstract fetched by PMID after link replay.";
    let metadata = thread::spawn(move || {
        let result = json!({"structuredContent":{"articles":[{
            "identifiers":{"pmid":"102"}, "title":"Article 102", "abstract":text
        }]}});
        serve_pages(connector, vec![], Some((&["102"], result)), 0)
    });
    let read = review.send("读第 2 篇的摘要", LAST, None).await.unwrap();
    metadata.join().unwrap();
    assert!(read.answer.contains(text));
    assert!(read.research_tool.unwrap().can_continue);
    for _ in 0..17 {
        let id = uuid::Uuid::new_v4().to_string();
        let replay = review.send(question, &id, None).await.unwrap();
        assert_eq!(replay.source_urls, links.source_urls);
    }
    let store = ChatStore::new(review.directory.path().into());
    let (_, chat) = store.load().await.unwrap();
    assert!(!chat
        .history()
        .iter()
        .any(|t| t.request_id.as_deref() == Some(FIRST)));
    assert_eq!(
        chat.latest_task().unwrap().request_id.as_deref(),
        Some(LAST)
    );
    assert!(chat.literature_cursor_for_receipt(None, FIRST).is_some());
    let model = review.model(vec![r#"{"answer":"新文献见 [10]。"}"#]);
    let page = review.page(5, 5, 10);
    let next = review
        .send("继续检索", &uuid::Uuid::new_v4().to_string(), None)
        .await
        .unwrap();
    assert_eq!(next.source_urls.len(), 10, "{}", next.answer);
    page.join().unwrap();
    let packets = model.join().unwrap();
    let observations = packets[0]["context"]["observations"].as_array().unwrap();
    let second = observations.iter().find(|row| row["id"] == 2).unwrap();
    assert_eq!(second["level"], "摘要");
    assert_eq!(second["text"], text);
}

#[tokio::test]
async fn continue_rechecks_the_pubmed_switch_before_sending_any_request() {
    let review = Review::first_page(10).await;
    let store = ChatStore::new(review.directory.path().into());
    ExtensionPreferences::set(&store, "pubmed", false)
        .await
        .unwrap();
    let result = review.send("继续检索", NEXT_TURN, None).await;
    let message = result.map_or_else(|error| error, |turn| turn.answer);
    assert!(
        message.contains("关闭") || message.contains("启用"),
        "{message}"
    );
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn a_failed_next_page_preserves_the_papers_and_retries_the_same_offset() {
    let review = Review::first_page(10).await;
    let provider = review.model(vec![r#"{"answer":"先前已收录的依据见 [5]。"}"#]);
    let connector = review.connector.try_clone().unwrap();
    let failure = thread::spawn(move || serve_pages(connector, vec![(5, 5, true)], None, 10));
    let partial = review.send("下一页", NEXT_TURN, None).await.unwrap();
    provider.join().unwrap();
    failure.join().unwrap();
    assert_eq!(
        partial.agent_run.unwrap().stop_reason,
        StopReason::ToolError
    );
    assert_eq!(partial.source_urls.len(), 5);
    assert!(partial.research_tool.unwrap().can_continue);

    let provider = review.model(vec![r#"{"answer":"继续取得的文献见 [10]。"}"#]);
    let success = review.page(5, 5, 10);
    let retried = review.send("继续", LAST, None).await.unwrap();
    provider.join().unwrap();
    success.join().unwrap();
    assert_eq!(retried.source_urls.len(), 10);
    assert!(retried.answer.contains("继续取得的文献见 [10]"));
    assert!(!retried.research_tool.unwrap().can_continue);
}

#[tokio::test]
async fn a_different_project_cannot_resume_or_learn_the_saved_topic() {
    let review = Review::first_page(10).await;
    let result = review
        .send("继续", NEXT_TURN, Some("another-project"))
        .await;
    let message = result.map_or_else(
        |error| error,
        |turn| {
            assert!(turn.source_urls.is_empty());
            turn.answer
        },
    );
    assert!(
        message.contains("项目") || message.contains("分页"),
        "{message}"
    );
    assert!(!message.contains("肝癌") && !message.contains("Article 101"));
    let (_, chat) = ChatStore::new(review.directory.path().into())
        .load()
        .await
        .unwrap();
    assert!(chat.literature_cursor(None).is_some());
    assert_eq!(chat.history().len(), 1);
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn an_unfinished_additional_quantity_survives_the_per_turn_page_limit() {
    let review = Review::first_page(30).await;
    let provider = review.model(vec![r#"{"answer":"本批读到的文献见 [10]。"}"#]);
    let page = review.page(5, 5, 30);
    let partial = review.send("再找七篇文献", NEXT_TURN, None).await.unwrap();
    provider.join().unwrap();
    page.join().unwrap();
    assert_eq!(
        partial.agent_run.unwrap().stop_reason,
        StopReason::SearchPageLimit
    );
    assert_eq!(partial.source_urls.len(), 10);
    assert!(partial.answer.contains("12") && partial.research_tool.unwrap().can_continue);

    let provider = review.model(vec![r#"{"answer":"已取得最后两篇，参见 [11] 和 [12]。"}"#]);
    let page = review.page(10, 2, 30);
    let complete = review.send("继续", LAST, None).await.unwrap();
    provider.join().unwrap();
    page.join().unwrap();
    assert_eq!(complete.source_urls.len(), 12);
    assert_eq!(
        complete.agent_run.unwrap().stop_reason,
        StopReason::Completed
    );
    assert!(complete.answer.contains("已取得最后两篇"));
    assert!(complete.research_tool.unwrap().can_continue);
}

#[tokio::test]
async fn a_quick_pubmed_receipt_without_a_cursor_gets_a_research_specific_reply() {
    let review = Review::configured().await;
    let page = review.page(0, 5, 10);
    let quick = review.send("PubMed检索：肝癌", FIRST, None).await.unwrap();
    page.join().unwrap();
    assert!(quick.answer.starts_with("PubMed 文献检索"));
    let activity = quick.research_tool.unwrap();
    assert_eq!(
        serde_json::to_value(&activity.database_searches).unwrap(),
        json!([{
            "database":"pubmed", "label":"PubMed", "kind":"topic", "status":"succeeded",
            "batches":[{"page":1,"query":"liver cancer","status":"succeeded","returned":5}],
            "pages_read":1, "returned":5, "added":5
        }])
    );
    assert!(!activity.can_continue);
    let bibliography = activity.pubmed_bibliography.unwrap();
    assert_eq!(bibliography.project, None);
    assert_eq!(bibliography.pmid(4), Some("104"));
    let page = review.page(0, 5, 10);
    let quick = review.send("PubMed检索：肝癌", "", None).await.unwrap();
    page.join().unwrap();
    let generated = quick.request_id.as_deref().unwrap();
    assert!(kagent_core::agent::valid_request_id(generated));
    let (_, reopened) = ChatStore::new(review.directory.path().into())
        .load()
        .await
        .unwrap();
    assert_eq!(reopened.pubmed_bibliography(generated), Some(&bibliography));
    let turn = review.send("继续", NEXT_TURN, None).await.unwrap();
    assert!(turn.answer.contains("文献") && turn.answer.contains("分页"));
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn empty_quick_pubmed_search_records_a_successful_topic_page() {
    let review = Review::configured().await;
    let page = review.page(0, 5, 0);
    let turn = review.send("PubMed检索：肝癌", FIRST, None).await.unwrap();
    page.join().unwrap();
    let activity = turn.research_tool.unwrap();
    assert_eq!(
        activity.status,
        kagent_core::agent::research_loop::ResearchToolStatus::NoResults
    );
    assert_eq!(
        serde_json::to_value(activity.database_searches).unwrap(),
        json!([{
            "database":"pubmed", "label":"PubMed", "kind":"topic", "status":"succeeded",
            "batches":[{"page":1,"query":"liver cancer","status":"succeeded","returned":0}],
            "pages_read":1, "returned":0, "added":0
        }])
    );
    assert!(activity.pubmed_bibliography.is_none());
    assert!(!activity.can_continue);
}

#[tokio::test]
async fn unreadable_or_unsupported_cursor_keeps_the_original_receipt() {
    use crate::chat_receipt::ChatReceipt;
    let review = Review::first_page(10).await;
    let store = ChatStore::new(review.directory.path().into());
    let (_, mut chat) = store.load().await.unwrap();
    let turn = chat.history().last().unwrap().clone();
    for payload in [
        json!({"status":"ready"}),
        json!({"status":"unavailable"}),
        json!({"status":"exhausted","source":"PubMed"}),
    ] {
        chat.remember_literature_cursor(None, FIRST, payload);
        let receipt = ChatReceipt::from_history(&turn, &chat, None);
        assert!(serde_json::to_value(receipt)
            .unwrap()
            .get("continuation_intent")
            .is_none());
    }
    store
        .run(|conn| {
            conn.execute("UPDATE conversation SET body = 'false' WHERE id = 1", [])
                .map_err(|error| error.to_string())
        })
        .await
        .unwrap();
    assert!(store.load().await.is_err());
    let receipt = ChatReceipt::sent(turn.clone(), &store, None).await;
    let mut projected = serde_json::to_value(receipt).unwrap();
    // The warning is derived from the retained turn even if the live
    // cursor is unreadable. Every original field must survive verbatim.
    let assessment = projected
        .as_object_mut()
        .unwrap()
        .remove("claim_assessment")
        .unwrap();
    assert_eq!(assessment["claims"][0]["missing_source_ids"], json!([5]));
    assert_eq!(projected, serde_json::to_value(turn).unwrap());
}

#[tokio::test]
async fn a_continue_button_binds_both_its_source_receipt_and_its_own_request_id() {
    let review = Review::first_page(10).await;
    let wrong = "00000000-0000-4000-8000-000000000099";
    assert!(review
        .send_from("继续检索", NEXT_TURN, None, Some(wrong))
        .await
        .is_err());
    let store = ChatStore::new(review.directory.path().into());
    let (_, chat) = store.load().await.unwrap();
    assert!(chat.literature_cursor(None).is_some());
    assert_eq!(chat.history().len(), 1);
    let first = &chat.history()[0];
    review.assert_receipt_intent(first, Some("search")).await;
    let other_project = crate::chat_receipt::ChatReceipt::from_history(first, &chat, Some("other"));
    assert!(serde_json::to_value(other_project)
        .unwrap()
        .get("continuation_intent")
        .is_none());
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);

    let provider = review.model(vec![r#"{"answer":"追加的文献见 [10]。"}"#]);
    let mcp = review.page(5, 5, 10);
    let page = review
        .send_from("继续检索", NEXT_TURN, None, Some(FIRST))
        .await
        .unwrap();
    provider.join().unwrap();
    mcp.join().unwrap();
    assert_eq!(page.source_urls.len(), 10);
    review.assert_receipt_intent(first, None).await;
    review.assert_receipt_intent(&page, None).await;
    // Another user turn becomes latest before the lost IPC reply is retried.
    review.send("继续", LAST, None).await.unwrap();
    let replay = review
        .send_from("继续检索", NEXT_TURN, None, Some(FIRST))
        .await
        .unwrap();
    assert_eq!(page.request_id, replay.request_id);
    assert_eq!(page.source_urls, replay.source_urls);
    assert_eq!(page.answer, replay.answer);
    assert!(review
        .send_from("继续检索", NEXT_TURN, None, Some(wrong))
        .await
        .is_err());
    assert_eq!(store.load().await.unwrap().1.history().len(), 3);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn switching_to_local_mode_preserves_the_saved_cursor_without_requesting_a_page() {
    let mut review = Review::first_page(10).await;
    let store = ChatStore::new(review.directory.path().into());
    review.selection = ModelPicker::default()
        .select(&store, ModelSelection::local())
        .await
        .unwrap();
    let result = review.send("继续检索", NEXT_TURN, None).await;
    let message = result.map_or_else(|error| error, |turn| turn.answer);
    assert!(message.contains("模型"), "{message}");
    let (_, chat) = store.load().await.unwrap();
    assert!(chat.literature_cursor(None).is_some());
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
}

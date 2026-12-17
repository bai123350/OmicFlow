use super::DesktopAgent;
use crate::{
    agent::dispatcher::Dispatcher,
    storage::{chat::ChatStore, mixed::ResearchPlanRegistration},
};
use kagent_core::{agent::respond, chat::Action, monitor::FleetMonitor};

const REQUEST_ID: &str = "00000000-0000-4000-8000-000000000001";

#[tokio::test]
async fn scoped_model_requests_keep_project_memory_and_exclude_general_dialogue() {
    use crate::models::{
        catalog::ModelProvider, mock_exchange, picker::ModelPicker, ModelSelection,
    };
    use serde_json::{json, Value};

    let directory = tempfile::tempdir().unwrap();
    let store = ChatStore::new(directory.path().into());
    store
        .write_research_setting(
            "session_context_preferences",
            json!({"dialogue":1,"compact":true}),
        )
        .await
        .unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let selection = ModelPicker::default()
        .add(
            &store,
            ModelSelection {
                provider: ModelProvider::Custom,
                model: Some("fixture".into()),
                base_url: Some(format!("http://{}/v1/", listener.local_addr().unwrap())),
            },
        )
        .await
        .unwrap();
    let agent = DesktopAgent {
        max_iterations: None,
        progress: None,
        store: &store,
        projects: &crate::projects::ProjectStore::new(directory.path().into()),
        session_id: None,
        fleet: &FleetMonitor::new(),
        routes: &Dispatcher::default(),
        model_selection: Some(&selection),
        console: crate::servers::local_console::Scope {
            console: &Default::default(),
            project: None,
        },
    };
    let questions = [
        "什么是 JEPA？",
        "跟现在的LLM有啥区别",
        "能举个例子吗？",
        "关于 node-a 的 /papers，报告如何组织？",
    ];
    let model = std::thread::spawn(move || {
        questions.map(|_| {
            let (_, packet) = mock_exchange(&listener, "200 OK", |_, _| {
                json!({"choices":[{"message":{"role":"assistant","content":r#"{"action":"discuss","message":"示例答复"}"#},"finish_reason":"stop"}]}).to_string()
            });
            let input: Value = serde_json::from_str(packet["messages"][1]["content"].as_str().unwrap()).unwrap();
            input["context"].clone()
        })
    });
    respond(
        &agent,
        "记住 node-a 的 /papers 的偏好：报告末尾列出 DOI",
        None,
    )
    .await
    .unwrap();
    crate::session_context::scope(&store, async {
        for question in questions {
            let turn = respond(&agent, question, None).await?;
            assert_eq!(turn.mode, "model");
            assert!(
                turn.answer.ends_with("示例答复"),
                "{question}: {}",
                turn.answer
            );
        }
        Ok(())
    })
    .await
    .unwrap();
    let [_, _, general, scoped] = model.join().unwrap();
    let history = general["recent_dialogue"].as_array().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["question"], questions[1]);
    assert!(history[0]["reply"].as_str().unwrap().ends_with("示例答复"));
    assert!(scoped.get("recent_dialogue").is_none());
    assert_eq!(scoped["project_preference"]["value"], "报告末尾列出 DOI");
}

#[tokio::test]
async fn paper_commands_validate_input_before_any_external_work() {
    use crate::{
        models::{picker::ModelPicker, ModelSelection},
        research::extensions::ExtensionPreferences,
    };
    let temp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(temp.path().into());
    let selected = ModelPicker::default()
        .select(&store, ModelSelection::local())
        .await
        .unwrap();
    let console = crate::servers::local_console::LocalConsole::default();
    let agent = DesktopAgent {
        max_iterations: None,
        progress: None,
        store: &store,
        projects: &crate::projects::ProjectStore::new(temp.path().into()),
        session_id: None,
        fleet: &FleetMonitor::new(),
        routes: &Dispatcher::default(),
        model_selection: Some(&selected),
        console: crate::servers::local_console::Scope {
            console: &console,
            project: None,
        },
    };
    for (input, diagnostic) in [
        ("论文精读：", "粘贴"),
        ("方法审读：https://example.invalid/paper", "粘贴"),
        ("论文对读：试验 A 发现差异。\n---\n", "两篇"),
        ("论文筛选：只有摘要。", "筛选标准"),
        (
            "论文筛选：只纳入随机试验。\n---\nhttps://example.invalid/paper",
            "原文",
        ),
        (
            "论文筛选：只纳入随机试验。\r\n --- \r\n摘要说明采用随机分组。",
            "选择已配置的模型",
        ),
        (
            "论文对读：来源 A 有 7 例。\r\n --- \r\n来源 B 总计 3 例。",
            "选择已配置的模型",
        ),
        (
            "方法审读：论文讨论了在本机运行实验和在 /srv/exp 汇总实验指标。",
            "选择已配置的模型",
        ),
        ("PubMed检索：", "PubMed"),
        ("PubMed摘要：paper", "PMID"),
    ] {
        let err = respond(&agent, input, Some(REQUEST_ID)).await.unwrap_err();
        assert!(err.contains(diagnostic), "{input} -> {err}");
    }
    let long = "a".repeat(16385);
    assert!(
        respond(&agent, &format!("论文精读：{long}"), Some(REQUEST_ID))
            .await
            .unwrap_err()
            .contains("16 KiB")
    );
    assert!(respond(&agent, &long, Some(REQUEST_ID))
        .await
        .unwrap_err()
        .contains("4096"));
    for (id, requests) in [
        (
            "paper-close-reading",
            [
                "论文精读：作者比较了误差。",
                "请帮我精读这篇论文：作者比较了误差。",
            ],
        ),
        (
            "paper-methods-review",
            [
                "方法审读：作者比较了误差。",
                "请帮我审查这篇论文的方法：作者比较了误差。",
            ],
        ),
        (
            "paper-comparison",
            [
                "论文对读：材料甲\n---\n材料乙",
                "请比较下面两篇论文：材料甲\n---\n材料乙",
            ],
        ),
        (
            "paper-screening",
            [
                "论文筛选：只纳入随机试验。\n---\n摘要说明采用随机分组。",
                "论文筛选:只纳入随机试验。\n---\n摘要说明采用随机分组。",
            ],
        ),
        (
            "pubmed",
            ["PubMed检索：commute", "请读取 PMID 33241247 的摘要"],
        ),
    ] {
        ExtensionPreferences::set(&store, id, false).await.unwrap();
        for request in requests {
            let error = respond(&agent, request, Some(REQUEST_ID))
                .await
                .unwrap_err();
            assert!(error.contains("已关闭"), "{request} -> {error}");
        }
        ExtensionPreferences::set(&store, id, true).await.unwrap();
    }
    assert!(store.load().await.unwrap().1.history().is_empty());
    let events = serde_json::to_value(console.snapshot(None)).unwrap();
    assert_eq!(events.as_array().unwrap().len(), 2);
    assert!(events
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["source"] == "research" && e["state"] == "failed"));
    assert!(store.jobs(false).await.unwrap().is_empty());
}

#[tokio::test]
async fn chat_controls_and_trace_reopen_the_same_plan_without_dispatching() {
    let temp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(temp.path().into());
    let fleet = FleetMonitor::new();
    let routes = Dispatcher::default();
    routes
        .subscriptions
        .lock()
        .unwrap()
        .insert(1, ("node-a".into(), "remote/helper.py".into()));
    let agent = DesktopAgent {
        max_iterations: None,
        projects: &crate::projects::ProjectStore::new(temp.path().into()),
        session_id: None,
        progress: None,
        store: &store,
        fleet: &fleet,
        routes: &routes,
        model_selection: None,
        console: crate::servers::local_console::Scope {
            console: &Default::default(),
            project: Some("study"),
        },
    };
    respond(
        &agent,
        "科研计划：比较实验；文献：graph learning；指标：accuracy；node-a /lab/a",
        Some(REQUEST_ID),
    )
    .await
    .unwrap();
    let pause = format!("暂停任务 {REQUEST_ID} 0");
    let change = "00000000-0000-4000-8000-000000000002";
    let receipt = respond(&agent, &pause, Some(change)).await.unwrap();
    assert!(receipt.answer.contains("已暂停"));
    assert_eq!(
        respond(&agent, &pause, Some(change)).await.unwrap().answer,
        receipt.answer
    );
    assert!(store.mixed_pending().await.unwrap().is_empty());
    let stale = format!("补充要求 {REQUEST_ID} 0：指标：F1");
    let supplement = "00000000-0000-4000-8000-000000000003";
    assert!(respond(&agent, &stale, Some(supplement)).await.is_err());
    respond(
        &agent,
        &format!("补充要求 {REQUEST_ID} 1：指标：F1"),
        Some(supplement),
    )
    .await
    .unwrap();
    let reopened = ChatStore::new(temp.path().into());
    let agent = DesktopAgent {
        store: &reopened,
        ..agent
    };
    let trace = respond(&agent, &format!("任务溯源 {REQUEST_ID} 第2步"), None)
        .await
        .unwrap();
    assert!(
        trace.answer.contains("已暂停")
            && trace.answer.contains("node-a · /lab/a")
            && trace.answer.contains("待核验 · 必需数值列 · F1")
    );
    assert!(!trace.answer.contains("步骤 1"));
    assert!(
        respond(&agent, &format!("任务溯源 {REQUEST_ID} 第19步"), None)
            .await
            .is_err()
    );
    respond(
        &agent,
        &format!("恢复任务 {REQUEST_ID}"),
        Some("00000000-0000-4000-8000-000000000004"),
    )
    .await
    .unwrap();
    assert!(!reopened.mixed_pending().await.unwrap().is_empty());
    respond(
        &agent,
        &format!("取消任务 {REQUEST_ID}"),
        Some("00000000-0000-4000-8000-000000000005"),
    )
    .await
    .unwrap();
    let result = respond(&agent, &format!("任务结果 {REQUEST_ID}"), None)
        .await
        .unwrap();
    assert!(
        result.answer.contains("当前任务 · 已取消")
            && result.answer.contains("已确认取消")
            && result.answer.contains("补充要求")
    );
    assert!(reopened.jobs(false).await.unwrap().is_empty());
}

#[tokio::test]
async fn chat_answers_only_the_current_plan_question_and_replays_its_receipt() {
    use kagent_core::agent::decision::{Proposal, Slot};
    const REPLY: &str = "00000000-0000-4000-8000-000000000002";
    let data = tempfile::tempdir().unwrap();
    let store = ChatStore::new(data.path().into());
    let (revision, mut chat) = store.load().await.unwrap();
    let created = chat.record_research_plan(REQUEST_ID, "科研计划", "已登记".into());
    let model =
        serde_json::from_value(serde_json::json!({"provider":"openai","model":"planner"})).unwrap();
    store
        .reserve_mixed_with_decision(
            revision,
            chat,
            created,
            ResearchPlanRegistration {
                databases: Vec::new(),
                topic: "graph learning".into(),
                goal: "比较实验".into(),
                project: "project".into(),
                targets: vec![("node-a".into(), "/lab".into(), "helper.py".into())],
                config: Some((model, 3)),
                required_metrics: vec!["accuracy".into()],
            },
        )
        .await
        .unwrap();
    let claim = store.decision_claim().await.unwrap().unwrap();
    store
        .decision_apply(
            &claim,
            Ok(Proposal::Clarify {
                slot: Slot::Unit,
                question: "准确率单位是什么？".into(),
            }),
        )
        .await
        .unwrap();
    let agent = DesktopAgent {
        max_iterations: None,
        projects: &crate::projects::ProjectStore::new(data.path().into()),
        session_id: None,
        progress: None,
        store: &store,
        fleet: &FleetMonitor::new(),
        routes: &Dispatcher::default(),
        model_selection: None,
        console: crate::servers::local_console::Scope {
            console: &Default::default(),
            project: Some("project"),
        },
    };
    let revision = store
        .decision_view(REQUEST_ID.into())
        .await
        .unwrap()
        .unwrap()
        .revision;
    let stale = format!("回答澄清 {REQUEST_ID} {}：百分数", revision - 1);
    assert!(respond(&agent, &stale, Some(REPLY)).await.is_err());
    let answer = format!("回答澄清 {REQUEST_ID} {revision}：百分数");
    let receipt = respond(&agent, &answer, Some(REPLY)).await.unwrap();
    assert_eq!(
        respond(&agent, &answer, Some(REPLY)).await.unwrap().answer,
        receipt.answer
    );
    assert_eq!(store.load().await.unwrap().1.history().len(), 2);
    let report = respond(&agent, &format!("任务结果 {REQUEST_ID}"), None)
        .await
        .unwrap();
    assert!(report.answer.contains("单位 · 百分数") && report.answer.contains("已用 1 / 3 轮"));
    assert!(store.jobs(false).await.unwrap().is_empty());
}

#[tokio::test]
async fn chat_creates_and_recovers_one_research_plan_before_remote_nodes_are_online() {
    let data = tempfile::tempdir().unwrap();
    let store = ChatStore::new(data.path().into());
    let fleet = FleetMonitor::new();
    let routes = Dispatcher::default();
    let console = Default::default();
    let mut agent = DesktopAgent {
        max_iterations: None,
        projects: &crate::projects::ProjectStore::new(data.path().into()),
        session_id: None,
        progress: None,
        store: &store,
        fleet: &fleet,
        routes: &routes,
        model_selection: None,
        console: crate::servers::local_console::Scope {
            console: &console,
            project: Some("project A"),
        },
    };
    let question = "跨节点研究：graph learning；node-a /lab/a；node-b /lab/b";
    assert!(respond(&agent, question, Some(REQUEST_ID))
        .await
        .unwrap_err()
        .contains("添加服务器"));
    assert!(store.load().await.unwrap().1.history().is_empty());
    for (key, name) in [(1, "node-a"), (2, "node-b")] {
        routes
            .subscriptions
            .lock()
            .unwrap()
            .insert(key, (name.into(), "remote/helper.py".into()));
    }
    let turn = respond(&agent, question, Some(REQUEST_ID)).await.unwrap();
    assert_eq!(turn.mode, "research_plan");
    assert_eq!(turn.request_id.as_deref(), Some(REQUEST_ID));
    routes.subscriptions.lock().unwrap().clear();
    assert_eq!(
        respond(&agent, question, Some(REQUEST_ID))
            .await
            .unwrap()
            .answer,
        turn.answer
    );
    assert_eq!(store.load().await.unwrap().1.history().len(), 1);
    assert!(store.jobs(false).await.unwrap().is_empty());
    let list = respond(&agent, "任务列表", None).await.unwrap();
    assert!(list.answer.contains("graph learning") && list.answer.contains(REQUEST_ID));
    let status = respond(&agent, "任务结果", None).await.unwrap();
    assert!(status.answer.contains("Crossref") && status.answer.contains("/lab/b/metrics.csv"));
    let replay = respond(&agent, &format!("任务回放 {REQUEST_ID}"), None)
        .await
        .unwrap();
    assert_eq!(status.answer, replay.answer);
    let diagnostic = respond(&agent, "node-b 刚才为什么失败？", None)
        .await
        .unwrap();
    assert!(diagnostic.answer.contains("node-b") && !diagnostic.answer.contains("node-a"));
    agent.console.project = Some("project B");
    assert!(respond(&agent, question, Some(REQUEST_ID))
        .await
        .unwrap_err()
        .contains("其他项目"));
}

#[tokio::test]
async fn completed_review_retries_reuse_the_scoped_receipt_and_history_queries_do_not_spend_rounds()
{
    use kagent_core::agent::research_loop::{
        AgentRun, ResearchOutcome, ResearchToolActivity, ResearchToolStatus, StopReason,
    };
    let data = tempfile::tempdir().unwrap();
    let store = ChatStore::new(data.path().into());
    let question = "调研文献：graph learning";
    let (rev, mut history) = store.load().await.unwrap();
    let binding = serde_json::json!(["project A", 3, null]).to_string();
    history.record_literature_review(
        REQUEST_ID,
        binding,
        question,
        ResearchOutcome {
            run: AgentRun {
                iterations: 2,
                max_iterations: 3,
                max_search_pages: Some(1),
                max_context_sources: Some(2),
                tool_calls: 1,
                stop_reason: StopReason::Completed,
            },
            answer: "仅取自 project A 的已保存回执".into(),
            source_urls: vec!["https://doi.org/10.1234/one".into()],
            research_tool: Some(ResearchToolActivity {
                database_searches: Vec::new(),
                source_providers: Vec::new(),
                pubmed_bibliography: None,
                pubmed_read: None,
                dataset_search: None,
                label: "Crossref".into(),
                status: ResearchToolStatus::Succeeded,
                source_relations: Vec::new(),
                synthesis_sources: None,
                source_evidence: None,
                can_continue: false,
                continuation_project: None,
            }),
        },
    );
    store.save(rev, history).await.unwrap();
    let reopened = ChatStore::new(data.path().into());
    let mut agent = DesktopAgent {
        max_iterations: Some(3),
        projects: &crate::projects::ProjectStore::new(data.path().into()),
        session_id: None,
        progress: Some(&|_, _, _| panic!("unexpected model or tool request")),
        store: &reopened,
        fleet: &FleetMonitor::new(),
        routes: &Dispatcher::default(),
        model_selection: None,
        console: crate::servers::local_console::Scope {
            console: &Default::default(),
            project: Some("project A"),
        },
    };
    let active = reopened.start_review(REQUEST_ID).unwrap();
    assert!(respond(&agent, question, Some(REQUEST_ID))
        .await
        .unwrap_err()
        .contains("在运行"));
    drop(active);
    let turn = respond(&agent, question, Some(REQUEST_ID)).await.unwrap();
    assert_eq!(
        serde_json::to_value(&turn).unwrap()["research_tool"],
        serde_json::json!({"label": "Crossref", "status": "succeeded"})
    );
    let run = turn.agent_run.unwrap();
    assert_eq!(
        (
            run.iterations,
            run.max_search_pages,
            run.max_context_sources
        ),
        (2, Some(1), Some(2))
    );
    assert_eq!(reopened.load().await.unwrap().1.history().len(), 1);
    agent.console.project = Some("project B");
    assert!(respond(&agent, question, Some(REQUEST_ID))
        .await
        .unwrap_err()
        .contains("其他调研参数"));
    agent.console.project = Some("project A");
    agent.max_iterations = Some(2);
    assert!(respond(&agent, question, Some(REQUEST_ID)).await.is_err());
    let replay = respond(&agent, "任务结果", None).await.unwrap();
    assert!(replay.answer.starts_with("上次调研回执"));
    assert_eq!(replay.mode, "replay");
    assert_eq!(replay.source_urls, turn.source_urls);
    assert!(replay.agent_run.is_none() && replay.request_id.is_none());
    assert!(replay.research_tool.is_none());
    assert_eq!(
        reopened.load().await.unwrap().1.latest_task().unwrap().user,
        question
    );
}

#[tokio::test]
async fn invalid_search_never_falls_through_to_a_model_or_a_server_job() {
    let data = tempfile::tempdir().unwrap();
    let store = ChatStore::new(data.path().into());
    let fleet = FleetMonitor::new();
    let routes = Dispatcher::default();
    let agent = DesktopAgent {
        max_iterations: None,
        projects: &crate::projects::ProjectStore::new(data.path().into()),
        session_id: None,
        progress: None,
        store: &store,
        fleet: &fleet,
        routes: &routes,
        model_selection: None,
        console: crate::servers::local_console::Scope {
            console: &Default::default(),
            project: None,
        },
    };
    for question in [
        "检索文献：",
        "在本机检索文献：图学习，再训练模型",
        "调研文献：主题，然后运行训练",
    ] {
        assert!(respond(&agent, question, None)
            .await
            .unwrap_err()
            .contains("关键词"));
    }
    assert!(store.load().await.unwrap().1.history().is_empty());
    assert!(store.jobs(false).await.unwrap().is_empty());
}

#[tokio::test]
async fn followups_on_local_research_keep_file_names_on_the_right_host() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    let (revision, mut c) = store.load().await.unwrap();
    c.record_research("本机整理文献", "project-paper.pdf".into());
    store.save(revision, c).await.unwrap();
    let fleet = FleetMonitor::new();
    let routes = Dispatcher::default();
    let agent = DesktopAgent {
        max_iterations: None,
        projects: &crate::projects::ProjectStore::new(tmp.path().into()),
        session_id: None,
        progress: None,
        store: &store,
        fleet: &fleet,
        routes: &routes,
        model_selection: None,
        console: crate::servers::local_console::Scope {
            console: &Default::default(),
            project: None,
        },
    };
    assert!(respond(&agent, "任务结果", None)
        .await
        .unwrap()
        .answer
        .contains("project-paper.pdf"));
    let remote = respond(&agent, "node-a 刚才为什么报错？", None)
        .await
        .unwrap();
    assert!(remote.answer.contains("node-a") && !remote.answer.contains("project-paper.pdf"));
    assert!(respond(&agent, "本机刚才为什么报错？", None)
        .await
        .unwrap()
        .answer
        .contains("project-paper.pdf"));
}

#[tokio::test]
async fn resubmitting_a_two_step_request_recovers_the_same_receipt_after_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let store = ChatStore::new(directory.path().into());
    let fleet = FleetMonitor::new();
    let routes = Dispatcher::default();
    let agent = DesktopAgent {
        max_iterations: None,
        projects: &crate::projects::ProjectStore::new(directory.path().into()),
        session_id: None,
        progress: None,
        store: &store,
        fleet: &fleet,
        routes: &routes,
        model_selection: None,
        console: crate::servers::local_console::Scope {
            console: &Default::default(),
            project: None,
        },
    };
    let question = "在 /srv/project 先执行目录巡检，再检查磁盘用量";
    let first = respond(&agent, question, Some(REQUEST_ID)).await.unwrap();
    assert_eq!(first.action, Action::Dispatch);
    assert_eq!(first.request_id.as_deref(), Some(REQUEST_ID));
    assert!(first.answer.contains("没有可分配的 Linux 服务器"));

    let reopened = ChatStore::new(directory.path().into());
    let routes = Dispatcher::default();
    let next = DesktopAgent {
        max_iterations: None,
        projects: &crate::projects::ProjectStore::new(directory.path().into()),
        session_id: None,
        progress: None,
        store: &reopened,
        fleet: &fleet,
        routes: &routes,
        model_selection: None,
        console: crate::servers::local_console::Scope {
            console: &Default::default(),
            project: None,
        },
    };
    let retry = respond(&next, question, Some(REQUEST_ID)).await.unwrap();
    assert_eq!(retry.answer, first.answer);
    assert_eq!(reopened.load().await.unwrap().1.history().len(), 1);
    assert!(respond(&next, "在 /other 执行目录巡检", Some(REQUEST_ID))
        .await
        .is_err());
    assert!(reopened
        .jobs_for_request(REQUEST_ID.into())
        .await
        .unwrap()
        .is_empty());

    let report = respond(&next, "查看任务进度", None).await.unwrap();
    assert_eq!(report.action, Action::JobReport);
    assert!(report.answer.contains("未派发"));
    assert_eq!(reopened.load().await.unwrap().1.history().len(), 2);
}

#[tokio::test]
async fn explicit_task_reports_survive_reopen_and_keep_the_latest_literature_task() {
    use crate::storage::jobs::Binding;
    use kagent_core::dispatch::JobKind;

    const OTHER_ID: &str = "00000000-0000-4000-8000-000000000002";
    const UNKNOWN_ID: &str = "00000000-0000-4000-8000-000000000003";
    let data = tempfile::tempdir().unwrap();
    let store = ChatStore::new(data.path().into());
    let original_prompt = "私有试验 A 的提交原文";
    for (id, prompt, hosts) in [
        (REQUEST_ID, original_prompt, vec!["node-a", "node-b"]),
        (OTHER_ID, "私有对照试验的提交原文", vec!["node-control"]),
    ] {
        let (revision, mut chat) = store.load().await.unwrap();
        let hosts: Vec<String> = hosts.into_iter().map(str::to_owned).collect();
        let turn = chat.record_assignment(id, prompt, "已接受".into(), &hosts, &Default::default());
        let bindings = hosts
            .into_iter()
            .map(|host| Binding {
                host,
                fingerprint: "0".repeat(64),
                helper: "test-helper".into(),
                reason: "fixture".into(),
            })
            .collect();
        store
            .reserve(
                revision,
                chat,
                turn,
                "/lab".into(),
                vec![JobKind::MetricsSummary],
                bindings,
            )
            .await
            .unwrap();
        for mut job in store.jobs_for_request(id.into()).await.unwrap() {
            assert!(store.claim(job.operation.clone()).await.unwrap());
            job.version += 1;
            let (state, output, code) = match job.host.as_str() {
                "node-a" => ("succeeded", Some("accuracy=0.84".into()), Some(0)),
                "node-b" => ("running", None, None),
                "node-control" => ("succeeded", Some("accuracy=0.55".into()), Some(0)),
                _ => unreachable!(),
            };
            store
                .observed(job, state.into(), String::new(), output, code)
                .await
                .unwrap();
        }
    }
    let (revision, mut chat) = store.load().await.unwrap();
    chat.record_literature_search("检索文献：控制试验", "私有书目 DOI".into());
    store.save(revision, chat).await.unwrap();
    drop(store);

    let reopened = ChatStore::new(data.path().into());
    let fleet = FleetMonitor::new();
    let routes = Dispatcher::default();
    let agent = DesktopAgent {
        max_iterations: None,
        projects: &crate::projects::ProjectStore::new(data.path().into()),
        session_id: None,
        progress: None,
        store: &reopened,
        fleet: &fleet,
        routes: &routes,
        model_selection: None,
        console: crate::servers::local_console::Scope {
            console: &Default::default(),
            project: None,
        },
    };
    let list = respond(&agent, "任务列表", None).await.unwrap();
    assert_eq!(list.action, Action::JobReport);
    assert!(list.answer.contains(REQUEST_ID) && list.answer.contains(OTHER_ID));
    assert!(!list.answer.contains("accuracy=") && !list.answer.contains("私有书目"));
    let status = respond(&agent, &format!("任务进度 {REQUEST_ID}"), None)
        .await
        .unwrap();
    assert_eq!(status.action, Action::JobReport);
    assert!(status.answer.contains("1/2") && status.answer.contains("node-b"));
    assert!(!status.answer.contains("accuracy=") && !status.answer.contains("node-control"));
    let question = format!("任务结果 {REQUEST_ID}");
    let result = respond(&agent, &question, None).await.unwrap();
    assert!(result.answer.contains("accuracy=0.84") && !result.answer.contains("accuracy=0.55"));
    let replay = respond(&agent, &format!("任务回放 {REQUEST_ID}"), None)
        .await
        .unwrap();
    assert_eq!(replay.action, Action::JobReport);
    assert!(replay.answer.contains("已验收 1/2") && replay.answer.contains("作业登记"));
    assert!(!replay.answer.contains("accuracy=") && !replay.answer.contains("node-control"));
    let unknown = respond(&agent, &format!("任务结果 {UNKNOWN_ID}"), None)
        .await
        .unwrap();
    assert_eq!(unknown.action, Action::JobReport);
    assert!(unknown.answer.contains("没有找到") && !unknown.answer.contains("私有书目"));
    let latest = respond(&agent, "任务结果", None).await.unwrap();
    assert_eq!(latest.action, Action::LiteratureSearch);
    assert_eq!(latest.answer, "私有书目 DOI");
    let context = reopened
        .load()
        .await
        .unwrap()
        .1
        .model_context(&Default::default())
        .to_string();
    assert!(
        !context.contains(REQUEST_ID)
            && !context.contains("accuracy=")
            && !context.contains("私有书目")
    );
    assert_eq!(reopened.jobs(false).await.unwrap().len(), 3);

    reopened.clear().await.unwrap();
    let list = respond(&agent, "任务列表", None).await.unwrap().answer;
    assert!(list.contains(REQUEST_ID) && !list.contains(OTHER_ID));
    assert!(!list.contains(original_prompt) && !list.contains("私有对照试验"));
    let result = respond(&agent, &question, None).await.unwrap().answer;
    assert!(
        result.contains("node-a") && result.contains("node-b") && result.contains("accuracy=0.84")
    );
    assert!(!result.contains(original_prompt));
    assert_eq!(reopened.jobs(false).await.unwrap().len(), 2);
}

#[tokio::test]
async fn explicit_preferences_route_locally_even_when_their_text_mentions_operations() {
    let directory = tempfile::tempdir().unwrap();
    let store = ChatStore::new(directory.path().into());
    let fleet = FleetMonitor::new();
    let routes = Dispatcher::default();
    let agent = DesktopAgent {
        max_iterations: None,
        projects: &crate::projects::ProjectStore::new(directory.path().into()),
        session_id: None,
        progress: None,
        store: &store,
        fleet: &fleet,
        routes: &routes,
        model_selection: None,
        console: crate::servers::local_console::Scope {
            console: &Default::default(),
            project: None,
        },
    };
    let value = "文献报告解释“执行目录巡检”";
    let question = format!("记住 node-a 的 /papers 的偏好：{value}");
    let saved = respond(&agent, &question, None).await.unwrap();
    assert_eq!(saved.action, Action::Memory);
    for (question, present) in [
        ("查看 node-a 的 /papers 的偏好", true),
        ("查看 node-a 的 /other 的偏好", false),
        ("查看 node-b 的 /papers 的偏好", false),
    ] {
        let reply = respond(&agent, question, None).await.unwrap();
        assert_eq!(reply.action, Action::Memory);
        assert_eq!(reply.answer.contains(value), present);
    }
    respond(&agent, "忘记 node-a 的 /papers 的偏好", None)
        .await
        .unwrap();
    let forgotten = respond(&agent, "查看 node-a 的 /papers 的偏好", None)
        .await
        .unwrap();
    assert!(!forgotten.answer.contains(value));
    let named = format!("记住 node-a 的 /papers 的记忆「报告模板」：{value}");
    assert_eq!(
        respond(&agent, &named, None).await.unwrap().action,
        Action::Memory
    );
    let memory = respond(&agent, "查看 node-a 的 /papers 的记忆「报告模板」", None)
        .await
        .unwrap();
    assert_eq!(memory.action, Action::Memory);
    assert!(memory.answer.contains(value));
    assert!(store.jobs(false).await.unwrap().is_empty());
}

#[tokio::test]
async fn ambiguous_second_step_never_submits_the_valid_first_step() {
    let directory = tempfile::tempdir().unwrap();
    let store = ChatStore::new(directory.path().into());
    let fleet = FleetMonitor::new();
    let routes = Dispatcher::default();
    let agent = DesktopAgent {
        max_iterations: None,
        projects: &crate::projects::ProjectStore::new(directory.path().into()),
        session_id: None,
        progress: None,
        store: &store,
        fleet: &fleet,
        routes: &routes,
        model_selection: None,
        console: crate::servers::local_console::Scope {
            console: &Default::default(),
            project: None,
        },
    };
    let question = "在 /srv/papers 先执行目录巡检，再根据情况操作";
    assert!(respond(&agent, question, None).await.is_err());
    assert!(store.load().await.unwrap().1.history().is_empty());
    let receipt = respond(&agent, question, Some(REQUEST_ID)).await.unwrap();
    assert!(receipt.answer.contains("请说明任务"));
    assert!(receipt.evidence.is_empty());
    assert!(store.contract(REQUEST_ID.into()).await.unwrap().is_none());
    assert!(store.jobs(false).await.unwrap().is_empty());
}

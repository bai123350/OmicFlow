use super::DesktopAgent;
use crate::{agent::dispatcher::Dispatcher, storage::chat::ChatStore};
use kagent_core::{agent::respond, chat::Action, monitor::FleetMonitor};

const REQUEST_ID: &str = "00000000-0000-4000-8000-000000000001";

#[tokio::test]
async fn invalid_search_never_falls_through_to_a_model_or_a_server_job() {
    let data = tempfile::tempdir().unwrap();
    let store = ChatStore::new(data.path().into());
    let fleet = FleetMonitor::new();
    let routes = Dispatcher::default();
    let agent = DesktopAgent {
        store: &store,
        fleet: &fleet,
        routes: &routes,
        model_selection: None,
        console: crate::servers::local_console::Scope {
            console: &Default::default(),
            project: None,
        },
    };
    for question in ["检索文献：", "在本机检索文献：图学习，再训练模型"] {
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

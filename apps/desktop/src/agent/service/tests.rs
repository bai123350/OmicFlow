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

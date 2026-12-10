use super::*;
use crate::{
    agent::dispatcher::Dispatcher,
    models::{catalog::ModelProvider, picker::ModelPicker, ModelSelection},
    projects::ProjectStore,
    servers::local_console::{LocalConsole, Scope},
    storage::chat::ChatStore,
};
use kagent_core::{agent::respond, chat::Action, monitor::FleetMonitor};
use serde_json::json;
use std::net::TcpListener;

const QUESTION: &str =
    "提出竞争假设：今年站点的平均测量值升高，是原有站点变化还是新增站点拉高均值？";
const OBSERVATION: &str = "今年站点的平均测量值升高，是原有站点变化还是新增站点拉高均值？";
const ID: &str = "00000000-0000-4000-8000-000000000018";

#[test]
fn identifies_a_requested_design_and_keeps_the_supplied_observation() {
    for (request, phenomenon) in [
        (QUESTION, OBSERVATION),
        ("根据下面实验结果提出竞争假设：周末均值升高", "周末均值升高"),
        ("不绑定基线，请提出竞争假设：周末均值升高", "周末均值升高"),
        (
            "设计区分实验：同样温度下二号样品偏暗",
            "同样温度下二号样品偏暗",
        ),
        (
            "请帮我给出两种竞争解释：A 组均值在周末升高",
            "A 组均值在周末升高",
        ),
        (
            "上月均值为 1.2，本月升至 1.6。请提出竞争假设，并设计区分实验。",
            "上月均值为 1.2，本月升至 1.6",
        ),
        ("针对热天波动更大提出两个竞争假说", "热天波动更大"),
        (
            "现象：原样和复测不同，设计能区分原因的实验。",
            "原样和复测不同",
        ),
        (
            "Please design a discriminating experiment: measurements drifted",
            "measurements drifted",
        ),
        ("请针对这个现象提出竞争假设", ""),
    ] {
        assert_eq!(
            hypothesis_observation(request),
            Some(phenomenon),
            "{request}"
        );
        assert!(
            kagent_core::agent::research::pasted_paper_request(request).is_none(),
            "{request}"
        );
    }
    for other in [
        "什么是竞争假设？",
        "如何设计区分实验？",
        "不要提出竞争假设，请先解释均值。",
        "解释为什么要提出两种竞争假设：今年站点的均值升高。",
        "请翻译：提出竞争假设：今年站点的均值升高。",
        "作者在文章中提出竞争假设。",
        "论文精读：实验显示平均温度上升。请提出竞争假设。",
        "提出竞争假设是什么意思？",
        "请给出这组观测的均值和中位数。",
        "运行实验：比较站点均值",
    ] {
        assert_eq!(hypothesis_observation(other), None, "{other}");
    }
    for long in [
        "针对材料".to_owned() + &"反复测量结果。".repeat(400),
        "Review this paper: ".to_owned() + &"The measurements fluctuated. ".repeat(220),
    ] {
        assert_eq!(hypothesis_observation(&long), None);
    }
    assert_eq!(baseline(QUESTION).unwrap(), Some("latest"));
    assert_eq!(baseline("不绑定基线").unwrap(), None);
    assert_eq!(baseline(&format!("基线编号：{ID}。")).unwrap(), Some(ID));
    assert!(baseline("基线编号无效").is_err());
}

#[tokio::test]
async fn normal_chat_persists_the_shared_plan_and_retry_reuses_it() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let projects = ProjectStore::new(data.clone());
    let project = projects.test_project(temp.path(), "stations-private-workspace-fixture");
    let store = ChatStore::new(data.clone());
    let (revision, mut prior) = store.load().await.unwrap();
    prior.record_job_report("上个任务的日志", "private-previous-receipt-17".into());
    store.save(revision, prior).await.unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let model = ModelPicker::default()
        .add(
            &store,
            ModelSelection {
                provider: ModelProvider::Custom,
                model: Some("plan-fixture".into()),
                base_url: Some(format!("http://{}/v1", listener.local_addr().unwrap())),
            },
        )
        .await
        .unwrap();
    let worker = std::thread::spawn(move || {
        crate::models::mock_exchange(&listener, "200 OK", |_, _| {
            let content = json!({"explanations":[],"assessments":[],"missing":["需记录相同站点在两期的配对测量值。"]});
            json!({"choices":[{"message":{"role":"assistant","content": content.to_string()},"finish_reason":"stop"}]}).to_string()
        })
    });
    let console = LocalConsole::default();
    let fleet = FleetMonitor::new();
    let routes = Dispatcher::default();
    let agent = DesktopAgent {
        store: &store,
        projects: &projects,
        session_id: Some(1),
        fleet: &fleet,
        routes: &routes,
        model_selection: Some(&model),
        max_iterations: None,
        progress: None,
        console: Scope {
            console: &console,
            project: Some(&project),
        },
    };
    let turn = Box::pin(respond(&agent, QUESTION, Some(ID))).await.unwrap();
    let (_, packet) = worker.join().unwrap();
    assert!(packet.to_string().contains(OBSERVATION));
    assert!(!packet
        .to_string()
        .contains("stations-private-workspace-fixture"));
    assert!(!packet.to_string().contains("private-previous-receipt-17"));
    assert_eq!(turn.request_id.as_deref(), Some(ID));
    assert_eq!(turn.action, Action::Research);
    assert_eq!(turn.mode, "hypothesis_plan");
    assert!(turn.answer.contains("两期的配对测量值"));
    let reopened = ChatStore::new(data);
    let plan = hypotheses::get(&reopened, &project, 1, ID).await.unwrap();
    assert_eq!(plan.phenomenon, OBSERVATION);
    assert_eq!(plan.plan_id, ID);
    // The one-shot model endpoint is closed. Retrying must use the same plan and chat turn.
    let reopened_agent = DesktopAgent {
        store: &reopened,
        ..agent
    };
    let retry = Box::pin(respond(&reopened_agent, QUESTION, Some(ID)))
        .await
        .unwrap();
    assert_eq!(retry.answer, turn.answer);
    let (_, chat) = reopened.load().await.unwrap();
    assert_eq!(
        chat.history()
            .iter()
            .filter(|t| t.request_id.as_deref() == Some(ID))
            .count(),
        1
    );
    assert!(
        Box::pin(respond(&reopened_agent, "提出竞争假设：其他现象", Some(ID)))
            .await
            .is_err()
    );
}

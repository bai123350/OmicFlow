use super::{
    decision::{self, DecisionProvider},
    dispatcher::{self, Dispatcher},
    mixed::{self, ResearchIo},
    service::DesktopAgent,
};
use crate::{
    models::{catalog::ModelProvider, picker::ModelPicker, ModelSelection},
    projects::ProjectStore,
    servers::local_console::{LocalConsole, Scope},
    storage::{chat::ChatStore, jobs::Binding, mixed::MixedWork},
};
use kagent_core::{
    agent::{
        decision::{DecisionStatus, Proposal, Slot},
        execution::{
            DispatchError, JobBackend, JobObservation, MetricArtifactReceipt, OperationRef,
            PersistedIntent, Progress, QueryError, Receipt,
        },
        research_loop::DecisionError,
        respond,
    },
    monitor::FleetMonitor,
};
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Arc, Mutex,
    },
};

const TASK: &str = "00000000-0000-4000-8000-000000000101";
const ANSWER: &str = "00000000-0000-4000-8000-000000000102";
const EXPORT: &str = "00000000-0000-4000-8000-000000000103";
const QUERY: &str = "graph classification benchmarks";
const GOAL: &str = "比较图分类实验";
const DOI: &str = "https://doi.org/10.1234/graph-benchmark";
const HELPER: &str = "remote/kagent_tmux.py";
const ANSWER_TEXT: &str = "比例";

#[derive(Default)]
struct Model {
    calls: AtomicUsize,
}

impl DecisionProvider for Model {
    async fn propose(
        &self,
        goal: &str,
        context: Value,
        selection: &ModelSelection,
    ) -> Result<Proposal, DecisionError> {
        assert_eq!(goal, GOAL);
        assert_eq!(selection.model.as_deref(), Some("scripted"));
        assert_eq!(context["topic"], QUERY);
        let body = context.to_string();
        for private in ["/lab/a", "/lab/b", HELPER, DOI, "node-b"] {
            assert!(!body.contains(private), "unnecessary data in model context");
        }
        let proposal = match self.calls.fetch_add(1, Relaxed) {
            0 => {
                assert_eq!(context["round"], 1);
                assert_eq!(context["citation_count"], 0);
                Proposal::Plan { steps: vec![1] }
            }
            1 => {
                assert_eq!(context["round"], 2);
                assert_eq!(context["citation_count"], 1);
                Proposal::Clarify {
                    slot: Slot::Unit,
                    question: "准确率使用何种单位？".into(),
                }
            }
            2 => {
                assert_eq!(context["round"], 3);
                assert_eq!(context["answers"]["unit"], ANSWER_TEXT);
                Proposal::Plan { steps: vec![2, 3] }
            }
            3 => {
                assert_eq!(context["round"], 4);
                assert_eq!(context["citation_count"], 1);
                assert_eq!(context["steps"][1]["verified_fields"], json!(["accuracy"]));
                assert_eq!(context["steps"][2]["verified_fields"], json!(["accuracy"]));
                assert_eq!(context["comparisons"][0]["status"], "comparable");
                Proposal::Finish {}
            }
            _ => panic!("unexpected model call after completion"),
        };
        Ok(proposal)
    }
}

#[derive(Default)]
struct Tools {
    bibliography_calls: AtomicUsize,
    starts: Mutex<Vec<(String, String)>>,
    reads: Mutex<Vec<(String, String)>>,
}

fn node(host: &str) -> (&'static str, String, &'static str) {
    match host {
        "node-a" => ("/lab/a", "a".repeat(64), "0.8"),
        "node-b" => ("/lab/b", "b".repeat(64), "0.9"),
        _ => panic!("unbound host {host}"),
    }
}

impl ResearchIo for Tools {
    async fn bibliography(
        &self,
        work: &MixedWork,
        _: &ChatStore,
        db: kagent_core::agent::mixed::Database,
    ) -> Result<Vec<kagent_core::agent::mixed::bibliography::Record>, String> {
        assert_eq!(db, kagent_core::agent::mixed::Database::Crossref);
        assert_eq!(work.topic, QUERY);
        self.bibliography_calls.fetch_add(1, Relaxed);
        Ok(vec![kagent_core::agent::mixed::bibliography::Record::new(
            "Graph classification benchmarks".into(),
            String::new(),
            vec![DOI.into()],
        )])
    }

    async fn preflight(&self, work: &MixedWork) -> Result<Binding, String> {
        let (directory, fingerprint, _) = node(&work.host);
        assert_eq!(work.workdir, directory);
        assert_eq!(work.helper, HELPER);
        Ok(Binding {
            host: work.host.clone(),
            helper: work.helper.clone(),
            fingerprint,
            reason: "测试目录已核对".into(),
        })
    }
}

impl JobBackend for Tools {
    async fn dispatch(&self, intent: &PersistedIntent<'_>) -> Result<Receipt, DispatchError> {
        let op = intent.operation;
        let (directory, fingerprint, _) = node(op.host);
        assert_eq!(intent.workdir, directory);
        assert_eq!(intent.fingerprint, fingerprint);
        assert_eq!(op.helper, HELPER);
        self.starts
            .lock()
            .unwrap()
            .push((op.host.into(), op.id.into()));
        if op.host == "node-b" {
            return Err(DispatchError::Unknown("模拟启动确认丢失".into()));
        }
        Ok(Receipt {
            operation_id: op.id.into(),
            session: format!("kagent-{}", op.id),
            reused: false,
        })
    }

    async fn observe(&self, op: &OperationRef<'_>) -> Result<JobObservation, QueryError> {
        let (directory, fingerprint, mean) = node(op.host);
        self.reads
            .lock()
            .unwrap()
            .push((op.host.into(), op.id.into()));
        let capture = serde_json::from_value(json!({
            "metrics_sha256":fingerprint,
            "manifest_sha256":"c".repeat(64),
            "manifest":{
                "schema_version":2,"metrics_sha256":fingerprint,"split_file_sha256":fingerprint,
                "dataset":"graph-fixture","dataset_version":"v1","split":"test",
                "metrics":{"accuracy":{"definition":"fraction correct","unit":"fraction","aggregation":"mean"}}
            },
            "split_evidence":{
                "file_sha256":fingerprint,"membership_sha256":"d".repeat(64),"sample_count":2,"issue":null
            }
        })).unwrap();
        Ok(JobObservation {
            progress: Progress::Succeeded,
            output: "fixture job output".into(),
            experiment: Some(MetricArtifactReceipt {
                workdir: directory.into(),
                binding: fingerprint,
                summary: format!(
                    "metrics.csv · 2 行数据\naccuracy: n=2, mean={mean}, min={mean}, max={mean}"
                ),
                capture,
            }),
        })
    }
}

async fn decide_once(store: &ChatStore, model: &Model) {
    let claim = store.decision_claim().await.unwrap().unwrap();
    assert!(decision::evaluate(store, claim, model).await.unwrap());
}

#[tokio::test]
async fn research_loop_from_chat_through_restart_to_verified_report() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let store = ChatStore::new(app.clone());
    let projects = ProjectStore::new(app.clone());
    let project = projects.test_project(temp.path(), "loop-project");
    let selection = ModelPicker::default()
        .add(
            &store,
            ModelSelection {
                provider: ModelProvider::Custom,
                model: Some("scripted".into()),
                base_url: Some("http://127.0.0.1:8080/v1".into()),
            },
        )
        .await
        .unwrap();
    let routes = Dispatcher::default();
    for (key, name) in [(1, "node-a"), (2, "node-b")] {
        routes
            .subscriptions
            .lock()
            .unwrap()
            .insert(key, (name.into(), HELPER.into()));
    }
    let model = Model::default();
    let tools = Arc::new(Tools::default());
    let agent = DesktopAgent {
        max_iterations: Some(5),
        progress: None,
        store: &store,
        projects: &projects,
        session_id: None,
        fleet: &FleetMonitor::new(),
        routes: &routes,
        model_selection: Some(&selection),
        console: Scope {
            console: &LocalConsole::default(),
            project: Some(&project),
        },
    };
    let question =
        format!("科研计划：{GOAL}；文献：{QUERY}；指标：accuracy；node-a /lab/a；node-b /lab/b");
    let registered = respond(&agent, &question, Some(TASK)).await.unwrap();
    assert_eq!(registered.request_id.as_deref(), Some(TASK));
    assert!(store.mixed_pending().await.unwrap().is_empty());
    decide_once(&store, &model).await;
    mixed::tick(&store, &tools).await.unwrap();
    assert!(store.jobs(false).await.unwrap().is_empty());
    decide_once(&store, &model).await;
    let clarification = store.decision_view(TASK.into()).await.unwrap().unwrap();
    assert_eq!(
        clarification.checkpoint.status,
        DecisionStatus::NeedsClarification
    );
    assert!(store.decision_claim().await.unwrap().is_none());
    respond(
        &agent,
        &format!("回答澄清 {TASK} {}：{ANSWER_TEXT}", clarification.revision),
        Some(ANSWER),
    )
    .await
    .unwrap();

    decide_once(&store, &model).await;
    mixed::tick(&store, &tools).await.unwrap();
    let jobs = store.jobs_for_request(TASK.into()).await.unwrap();
    assert_eq!(jobs.len(), 2);
    let b_operation = jobs
        .iter()
        .find(|job| job.host == "node-b")
        .unwrap()
        .operation
        .clone();
    for job in jobs {
        dispatcher::advance(store.clone(), job, tools.as_ref())
            .await
            .unwrap();
    }
    assert!(store.decision_claim().await.unwrap().is_none());

    let reopened = ChatStore::new(app);
    let agent = DesktopAgent {
        store: &reopened,
        ..agent
    };
    let still_running = reopened
        .jobs_for_request(TASK.into())
        .await
        .unwrap()
        .into_iter()
        .find(|job| job.host == "node-b")
        .unwrap();
    assert_eq!(still_running.state, "unknown");
    assert_eq!(still_running.operation, b_operation);
    dispatcher::advance(reopened.clone(), still_running, tools.as_ref())
        .await
        .unwrap();
    decide_once(&reopened, &model).await;
    let finished = reopened.decision_view(TASK.into()).await.unwrap().unwrap();
    assert_eq!(finished.checkpoint.status, DecisionStatus::Completed);
    assert_eq!(finished.checkpoint.rounds, 4);
    assert!(reopened.decision_claim().await.unwrap().is_none());

    let replay = respond(&agent, &format!("任务回放 {TASK}"), None)
        .await
        .unwrap();
    assert!(replay.answer.contains(DOI) && replay.answer.contains(&b_operation));
    let export = format!("导出研究报告 {TASK}");
    let receipt = respond(&agent, &export, Some(EXPORT)).await.unwrap();
    assert!(receipt.answer.contains("SHA-256"));
    let cached = respond(&agent, &export, Some(EXPORT)).await.unwrap();
    assert_eq!(cached.answer, receipt.answer);
    let reports = fs::read_dir(Path::new(&project).join("reports"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    assert_eq!(reports.len(), 2);
    let file = |extension| {
        reports
            .iter()
            .find(|path| path.extension().and_then(|v| v.to_str()) == Some(extension))
            .unwrap()
    };
    let (markdown, html) = (file("md"), file("html"));
    assert!(fs::read_to_string(markdown).unwrap().contains(&format!(
        "](./{})",
        html.file_name().unwrap().to_str().unwrap()
    )));
    for path in [markdown, html] {
        assert!(receipt.answer.contains(path.to_str().unwrap()));
        let report = fs::read_to_string(path).unwrap();
        for evidence in [DOI, b_operation.as_str(), "accuracy", "0.8", "0.9"] {
            assert!(
                report.contains(evidence),
                "{} is missing {evidence}",
                path.display()
            );
        }
    }
    assert_eq!(tools.bibliography_calls.load(Relaxed), 1);
    assert_eq!(model.calls.load(Relaxed), 4);
    let mut starts = tools.starts.lock().unwrap().clone();
    let mut reads = tools.reads.lock().unwrap().clone();
    starts.sort();
    reads.sort();
    assert_eq!(starts.len(), 2);
    assert_eq!(reads, starts);
}

use super::*;
use crate::storage::{jobs::Binding, mixed::ResearchPlanRegistration};
use std::sync::Mutex;
use std::time::Duration;

const ID: &str = "cross-node-decision";
const GOAL: &str = "Review measurement evidence";
const TOPIC: &str = "graph benchmarking";
const DIR: &str = "/private/experiment/path";
const SOURCE: &str =
    "Crossref 书目检索 · 1 条结果\n\n1. Private title\nDOI：https://doi.org/10.1234/metrics";

struct Witness {
    next: Value,
    requests: Mutex<Vec<(ModelSelection, Value)>>,
}

impl Witness {
    fn returning(next: Value) -> Self {
        Self {
            next,
            requests: Mutex::default(),
        }
    }
}

impl DecisionProvider for Witness {
    async fn propose(
        &self,
        goal: &str,
        context: Value,
        model: &ModelSelection,
    ) -> Result<Proposal, DecisionError> {
        assert_eq!(goal, GOAL);
        assert_eq!(context["topic"], TOPIC);
        assert_eq!(
            context["comparisons"],
            json!([{"metric":"accuracy","status":"insufficient","split_verification":"declaration_only"}])
        );
        let sent = context.to_string();
        for private in [
            DIR,
            "private-host",
            "Private title",
            "remote/helper.py",
            "10.1234/metrics",
            "private-stderr",
        ] {
            assert!(
                !sent.contains(private),
                "unexpected private field: {private}"
            );
        }
        self.requests.lock().unwrap().push((model.clone(), context));
        serde_json::from_value(self.next.clone()).map_err(|_| DecisionError {
            attempted: true,
            message: "invalid proposal".into(),
        })
    }
}

fn model(id: &str) -> ModelSelection {
    serde_json::from_value(
        json!({"provider":"custom","model":id,"base_url":"http://127.0.0.1:8080/v1/"}),
    )
    .unwrap()
}

async fn reserve(store: &ChatStore, budget: u32) {
    let (revision, mut chat) = store.load().await.unwrap();
    let turn = chat.record_research_plan(ID, "科研计划", "已登记".into());
    store
        .reserve_mixed_with_decision(
            revision,
            chat,
            turn,
            ResearchPlanRegistration {
                databases: Vec::new(),
                topic: TOPIC.into(),
                goal: GOAL.into(),
                project: "C:/private-project".into(),
                targets: vec![("private-host".into(), DIR.into(), "remote/helper.py".into())],
                config: Some((model("planner-a"), budget)),
                required_metrics: vec!["accuracy".into()],
            },
        )
        .await
        .unwrap();
}

async fn run_one(store: &ChatStore, provider: &Witness) {
    let claim = store
        .decision_claim()
        .await
        .unwrap()
        .expect("new research decision");
    assert!(evaluate(store, claim, provider).await.unwrap());
}

#[tokio::test]
async fn queued_decisions_use_the_owning_projects_current_permission_and_session() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    reserve(&store, 1).await;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut selected = model("metered-planner");
    selected.base_url = Some(format!("http://{}/v1/", listener.local_addr().unwrap()));
    store
        .decision_select_model(ID.into(), 1, selected.clone())
        .await
        .unwrap();
    let claim = store.decision_claim().await.unwrap().unwrap();
    let session = claim.session.expect("new plan owns a session");
    assert_eq!(claim.project, "C:/private-project");
    project_permissions::ensure(
        &store,
        Some(&claim.project),
        project_permissions::Capability::Model,
    )
    .await
    .unwrap();
    store.run(|conn| {
        conn.execute(
            r#"INSERT INTO desktop_capability_settings VALUES ('C:/private-project',1,'{"model":false}')"#,
            [],
        ).map_err(|e| e.to_string())?;
        Ok(())
    }).await.unwrap();
    evaluate(&store, claim, &DesktopProvider { store: &store })
        .await
        .unwrap();
    let decision = store.decision_view(ID.into()).await.unwrap().unwrap();
    assert!(decision.checkpoint.detail.contains("执行权限"));
    assert_eq!(decision.checkpoint.rounds, 0);

    store
        .run(|conn| {
            conn.execute("DELETE FROM desktop_capability_settings", [])
                .map_err(|e| e.to_string())?;
            Ok(())
        })
        .await
        .unwrap();
    store
        .decision_select_model(ID.into(), decision.revision, selected)
        .await
        .unwrap();
    let retry = store.decision_claim().await.unwrap().unwrap();
    let server = std::thread::spawn(move || {
        models::mock_exchange(&listener, "200 OK", |_, _| {
            json!({"choices":[{"finish_reason":"stop","message":{
                "role":"assistant", "content":r#"{"action":"plan","steps":[1]}"#
            }}]})
            .to_string()
        })
    });
    assert!(evaluate(&store, retry, &DesktopProvider { store: &store })
        .await
        .unwrap());
    let decision = store.decision_view(ID.into()).await.unwrap().unwrap();
    assert_eq!(decision.checkpoint.rounds, 1);
    assert_eq!(decision.checkpoint.approved, vec![1]);
    server.join().unwrap();
    let owner: i64 = store
        .run(|conn| {
            conn.query_row(
        "SELECT session_id FROM model_usage WHERE model='metered-planner' AND origin='desktop'",
        [], |r| r.get(0),
    ).map_err(|e| e.to_string())
        })
        .await
        .unwrap();
    assert_eq!(owner, session);
}

#[tokio::test]
async fn background_provider_uses_the_saved_route_for_its_api_base() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/", proxy.local_addr().unwrap());
    store
        .write_research_setting(
            "network_routes",
            json!({
                "model_api_routes": {
                    "https://background-route.invalid/v1/": {"mode":"custom", "address":address}
                }
            }),
        )
        .await
        .unwrap();
    let selection = serde_json::from_value(json!({
        "provider":"custom", "model":"test-planner", "base_url":"https://background-route.invalid/v1"
    }))
    .unwrap();
    reserve(&store, 1).await;
    store
        .decision_select_model(ID.into(), 1, selection)
        .await
        .unwrap();
    let claim = store.decision_claim().await.unwrap().unwrap();
    let worker_store = store.clone();
    let worker = tokio::spawn(async move {
        evaluate(
            &worker_store,
            claim,
            &DesktopProvider {
                store: &worker_store,
            },
        )
        .await
    });

    let (stream, _) = tokio::time::timeout(Duration::from_secs(3), proxy.accept())
        .await
        .expect("background provider must connect to the saved proxy")
        .unwrap();
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(3), stream.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    assert!(line.starts_with("CONNECT background-route.invalid:443 "));
    stream
        .get_mut()
        .write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    assert!(worker.await.unwrap().unwrap());
    let failed = store.decision_view(ID.into()).await.unwrap().unwrap();
    assert_eq!(
        failed.checkpoint.status,
        kagent_core::agent::decision::DecisionStatus::ModelError
    );
    assert_eq!(failed.checkpoint.rounds, 1);
    let retried = store
        .decision_select_model(ID.into(), failed.revision, failed.model)
        .await
        .unwrap();
    assert_eq!(
        retried.checkpoint.status,
        kagent_core::agent::decision::DecisionStatus::BudgetExhausted
    );
}

#[tokio::test]
async fn model_receives_split_verdict_without_experiment_records() {
    use kagent_core::agent::comparison::BoundExperiment;

    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    reserve(&store, 10).await;
    let mut claim = store.decision_claim().await.unwrap().unwrap();
    assert!(evidence_context(&claim)
        .get("declared_experiment_change")
        .is_none());
    claim.experiment_change = Some(
        serde_json::from_value(json!({
            "variable":"seed", "baseline_value":"42", "variant_value":"7", "reason":"repeatability",
            "targets":[{"ordinal":2, "workdir":DIR}]
        }))
        .unwrap(),
    );
    assert_eq!(
        evidence_context(&claim)["declared_experiment_change"],
        json!({
            "variable":"seed", "baseline_value":"42", "variant_value":"7", "reason":"repeatability"
        })
    );
    let template = claim
        .steps
        .iter()
        .find(|s| s.kind == "metrics")
        .unwrap()
        .clone();
    claim.steps.clear();
    let membership = "c".repeat(64);
    for (index, character) in ["a", "b"].into_iter().enumerate() {
        let mut step = template.clone();
        let op = format!("private-job-{index}");
        let digest = character.repeat(64);
        step.ordinal = index + 2;
        step.host = format!("private-host-{index}");
        step.workdir = format!("{DIR}/{index}");
        step.operation = Some(op.clone());
        step.exit_code = Some(0);
        step.state = "succeeded".into();
        step.evidence = "metrics.csv · 2 行数据\naccuracy: n=2, mean=0.875, min=0.75, max=1".into();
        claim.steps.push(step);
        let capture = serde_json::from_value(json!({
            "metrics_sha256":digest, "manifest_sha256":digest, "issue":null,
            "manifest":{"schema_version":2,"metrics_sha256":digest,"split_file_sha256":digest,
                "dataset":"private-dataset","dataset_version":"v1","split":"private-split",
                "metrics":{"accuracy":{"definition":"private-method","unit":"fraction","aggregation":"mean"}}},
            "split_evidence":{"file_sha256":digest,"membership_sha256":membership,"sample_count":237,"issue":null}
        })).unwrap();
        claim.captures.insert(
            op,
            BoundExperiment {
                fingerprint: digest,
                capture,
            },
        );
    }
    for (hash, status, verification) in [
        (&membership, "comparable", "verified"),
        (&"d".repeat(64), "incompatible", "different"),
    ] {
        claim
            .captures
            .get_mut("private-job-1")
            .unwrap()
            .capture
            .split_evidence
            .as_mut()
            .unwrap()
            .membership_sha256 = Some(hash.clone());
        let context = evidence_context(&claim);
        assert_eq!(
            context["comparisons"],
            json!([{
                "metric":"accuracy", "status":status, "split_verification":verification
            }])
        );
        let sent = context.to_string();
        for private in [
            DIR,
            "private-",
            "237",
            "0.875",
            &"a".repeat(64),
            &"b".repeat(64),
            hash,
        ] {
            assert!(
                !sent.contains(private),
                "private experiment data in model context: {private}"
            );
        }
    }
    for bound in claim.captures.values_mut() {
        let capture = &mut bound.capture;
        capture.manifest.as_mut().unwrap().schema_version = 3;
        let split = capture.split_evidence.as_mut().unwrap();
        split.membership_sha256 = Some(membership.clone());
        split.sample_count = Some(2);
        capture.observed_samples = Some(std::collections::BTreeMap::from([(
            "accuracy".into(),
            kagent_core::agent::comparison::ObservedSamples {
                membership_sha256: "f".repeat(64),
                sample_count: 2,
            },
        )]));
    }
    assert_eq!(
        evidence_context(&claim)["comparisons"],
        json!([{"metric":"accuracy", "status":"incompatible", "split_verification":"verified",
                "observation_verification":"different"}])
    );
    for step in &mut claim.steps {
        step.evidence = "metrics.csv · 2 行数据\naccuracy: n=2, mean=0.5, min=0, max=1".into();
    }
    for bound in claim.captures.values_mut() {
        let capture = &mut bound.capture;
        let manifest = capture.manifest.as_mut().unwrap();
        manifest.schema_version = 4;
        manifest.predictions_sha256 = Some("9".repeat(64));
        capture
            .observed_samples
            .as_mut()
            .unwrap()
            .get_mut("accuracy")
            .unwrap()
            .membership_sha256 = membership.clone();
        capture.prediction_evidence = Some(kagent_core::agent::comparison::PredictionEvidence {
            file_sha256: manifest.predictions_sha256.clone(),
            checked_count: Some(2),
            mismatch_count: Some(2),
            issue: None,
        });
    }
    assert_eq!(
        evidence_context(&claim)["comparisons"],
        json!([{"metric":"accuracy", "status":"incompatible", "split_verification":"verified",
                "observation_verification":"verified", "prediction_verification":"different"}])
    );
}

#[tokio::test]
async fn clarification_switch_and_failed_artifact_preserve_evidence_and_rounds() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    reserve(&store, 10).await;
    let select_local = Witness::returning(json!({"action":"plan","steps":[1]}));
    run_one(&store, &select_local).await;
    assert!(store.decision_claim().await.unwrap().is_none());
    let token = store
        .mixed_claim_local(ID.into(), 1)
        .await
        .unwrap()
        .unwrap();
    store
        .mixed_local_result(ID.into(), 1, token, Ok(SOURCE.into()))
        .await
        .unwrap();
    let clarify = Witness::returning(
        json!({"action":"clarify","slot":"metric_definition","question":"How is accuracy defined?"}),
    );
    run_one(&store, &clarify).await;
    assert_eq!(clarify.requests.lock().unwrap()[0].1["citation_count"], 1);
    let reopened = ChatStore::new(tmp.path().into());
    assert!(reopened.decision_claim().await.unwrap().is_none());
    let (_, decision) = reopened
        .mixed_plan_with_decision(ID.into())
        .await
        .unwrap()
        .unwrap();
    let view = decision.unwrap();
    assert_eq!(view.checkpoint.rounds, 2);
    let answered = reopened
        .decision_answer(ID.into(), view.revision, "Macro-average".into())
        .await
        .unwrap();
    reopened
        .decision_select_model(ID.into(), answered.revision, model("planner-b"))
        .await
        .unwrap();
    reopened
        .intervene(
            ID.into(),
            Some(0),
            kagent_core::agent::intervention::ControlAction::Supplement,
            "Report the original units".into(),
            "00000000-0000-4000-8000-000000000099".into(),
        )
        .await
        .unwrap();
    let remote = Witness::returning(json!({"action":"plan","steps":[2]}));
    run_one(&reopened, &remote).await;
    {
        let req = remote.requests.lock().unwrap();
        assert_eq!(req[0].0, model("planner-b"));
        assert_eq!(req[0].1["answers"]["metric_definition"], "Macro-average");
        assert_eq!(req[0].1["citation_count"], 1);
        assert_eq!(
            req[0].1["requirements"],
            json!(["Report the original units"])
        );
    }
    assert!(reopened.decision_claim().await.unwrap().is_none());
    reopened
        .mixed_remote_ready(
            ID.into(),
            2,
            Binding {
                host: "private-host".into(),
                helper: "remote/helper.py".into(),
                fingerprint: "a".repeat(64),
                reason: "private-stderr".into(),
            },
        )
        .await
        .unwrap();
    let job = reopened
        .jobs_for_request(ID.into())
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert!(reopened.claim(job.operation.clone()).await.unwrap());
    reopened
        .reject(job.operation.clone(), "private-stderr".into())
        .await
        .unwrap();
    let finish = Witness::returning(json!({"action":"finish"}));
    run_one(&reopened, &finish).await;
    assert_eq!(
        finish.requests.lock().unwrap()[0].1["steps"][1]["missing_fields"],
        json!(["accuracy"])
    );
    run_one(&reopened, &finish).await;
    assert!(reopened.decision_claim().await.unwrap().is_none());
    let (plan, view) = reopened
        .mixed_plan_with_decision(ID.into())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        view.unwrap().checkpoint.status,
        kagent_core::agent::decision::DecisionStatus::NoProgress
    );
    assert_eq!(plan.steps[0].evidence, SOURCE);
    assert_eq!(
        plan.steps[1].operation.as_deref(),
        Some(job.operation.as_str())
    );
}

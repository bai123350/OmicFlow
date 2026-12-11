use super::*;
use crate::{
    agent::service::DesktopAgent,
    servers::local_console::{LocalConsole, Scope},
};
use kagent_core::{agent::respond, monitor::FleetMonitor};
use serde_json::Value;

fn recipe(output: &str) -> Result<Recipe, String> {
    let mut fields = json!(sample_recipe("/srv/stations", &"a".repeat(64)));
    fields["dataset_output"] = json!(output);
    let value: Recipe = serde_json::from_value(fields).map_err(|e| e.to_string())?;
    value.validate()?;
    Ok(value)
}

#[test]
fn dataset_paths_and_legacy_packets_remain_distinct() {
    let legacy = sample_recipe("/srv/stations", &"a".repeat(64));
    assert!(json!(legacy).get("dataset_output").is_none());
    let packet =
        |r: &Recipe| request_packet(r, "id", "observations", &BTreeMap::new(), 10).unwrap();
    assert!(packet(&legacy)["spec"].get("dataset_output").is_none());
    for suffix in ["csv", "TSV", "pArQuEt", "arrow", "feather", "Rds"] {
        let path = format!("tables/result.{suffix}");
        assert_eq!(
            packet(&recipe(&path).unwrap())["spec"]["dataset_output"],
            path
        );
    }
    assert!(recipe("tables/metrics.csv").is_ok());
    assert!(recipe(&format!("{}/out.csv", "文".repeat(85))).is_ok());
    assert!(recipe(&format!("{}/out.csv", "文".repeat(86))).is_err());
    assert!(recipe(&format!("{}out.csv", "abcdefgh/".repeat(460))).is_err());
    for invalid in [
        "",
        "metrics.csv",
        "Metrics.CSV",
        "/result.csv",
        "../x.tsv",
        ".inputs/a.rds",
        "data/.cache/a.rds",
        "data/.a.csv",
        "data//a.csv",
        "a.pdf",
        "C:\\out.csv",
        "a:b.csv",
        "a\nb.csv",
    ] {
        assert!(recipe(invalid).is_err(), "{invalid}");
    }
}

const OUT: &str = "tables/cleaned.parquet";

fn result(packet: &Value) -> Value {
    json!({
        "run_id":packet["run_id"],"run_dir":format!("/srv/stations/.omicflow-runs/{}",packet["run_id"].as_str().unwrap()),
        "status":"succeeded","script_sha256":packet["spec"]["script_sha256"],"input_sha256":"b".repeat(64),
        "artifacts":[{"name":OUT,"sha256":"c".repeat(64)}],"metrics":{},"stdout_tail":"","stderr_tail":""
    })
}

#[tokio::test]
async fn dataset_chat_runs_a_registered_script_and_reopens_its_verified_output() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let projects = ProjectStore::new(dir.path().into());
    let project = projects.test_project(dir.path(), "stations");
    let form = recipe(OUT).unwrap();
    catalog::save_recipe(&store, &project, form.clone())
        .await
        .unwrap();
    let routes = Dispatcher::default();
    routes
        .subscriptions
        .lock()
        .unwrap()
        .insert(1, ("node-a".into(), "remote/kagent_tmux.py".into()));
    let console = LocalConsole::default();
    let agent = DesktopAgent {
        max_iterations: None,
        progress: None,
        store: &store,
        projects: &projects,
        session_id: Some(1),
        fleet: &FleetMonitor::new(),
        routes: &routes,
        model_selection: None,
        console: Scope {
            console: &console,
            project: Some(&project),
        },
    };
    let id = uuid::Uuid::new_v4().to_string();
    let question = r#"数据集计算：{"name":"station","input":"observations","params":{"subset":"all"},"timeout_seconds":20}"#;
    let turn = transport::TEST_CALL
        .scope(
            |action, packet| {
                assert_eq!(action, "start");
                assert_eq!(packet["spec"]["dataset_output"], OUT);
                Ok(result(packet))
            },
            respond(&agent, question, Some(&id)),
        )
        .await
        .unwrap();
    assert!(
        turn.answer.contains(OUT) && turn.answer.contains(&"c".repeat(64)),
        "{}",
        turn.answer
    );
    let reopened = ChatStore::new(dir.path().into());
    let fresh_agent = DesktopAgent {
        store: &reopened,
        ..agent
    };
    let query = format!("实验结果 {id}");
    let report = transport::TEST_CALL
        .scope(
            |_, _| panic!("finished run contacted SSH"),
            respond(&fresh_agent, &query, None),
        )
        .await
        .unwrap();
    assert!(
        report.answer.contains(OUT) && report.answer.contains(&"c".repeat(64)),
        "{}",
        report.answer
    );
    let run = records::get(&reopened, &project, 1, &id).await.unwrap();
    let receipt = run.receipt.clone().unwrap();
    let mut altered = receipt.clone();
    altered["artifacts"][0]["name"] = json!("other.parquet");
    assert!(transport::validated_receipt(&run, altered).is_err());
    let mut altered = receipt.clone();
    altered["artifacts"][0]["sha256"] = json!("unknown");
    assert!(transport::validated_receipt(&run, altered).is_err());
    let mut metrics = receipt;
    metrics["metrics"] = json!({"total":2});
    assert!(transport::validated_receipt(&run, metrics.clone()).is_err());
    metrics["artifacts"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"metrics.csv","sha256":"d".repeat(64)}));
    assert!(transport::validated_receipt(&run, metrics.clone()).is_ok());
    metrics["metrics"] = json!({});
    assert!(transport::validated_receipt(&run, metrics).is_err());
    let other = recipe("tables/changed.parquet").unwrap();
    assert!(records::baseline_input(
        &run,
        &other,
        "observations",
        &BTreeMap::from([("subset".into(), "paired".into())])
    )
    .is_err());
}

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
        "artifacts":[{"name":packet["spec"]["dataset_output"],"sha256":"c".repeat(64)}],"metrics":{},"stdout_tail":"","stderr_tail":""
    })
}

#[tokio::test]
async fn natural_language_chooses_a_registered_language_and_output_without_sending_paths() {
    use crate::models::{self, catalog::ModelProvider, picker::ModelPicker, ModelSelection};
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let projects = ProjectStore::new(dir.path().into());
    let project = projects.test_project(dir.path(), "catalog");
    let choices = [
        ("Batch 1", "internal/entry.PY", "tables/private.ArRoW", "a"),
        ("Batch 2", "internal/entry.r", "tables/private.FeaTher", "b"),
    ];
    for (name, script, output, hash) in choices {
        let mut form = recipe(output).unwrap();
        form.name = name.into();
        form.script = script.into();
        form.script_sha256 = hash.repeat(64);
        catalog::save_recipe(&store, &project, form).await.unwrap();
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let model = ModelPicker::default()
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
    let planner = std::thread::spawn(move || {
        for _ in 0..3 {
            models::mock_exchange(&listener, "200 OK", |_, wire| {
                let fields: Value =
                    serde_json::from_str(wire["messages"][1]["content"].as_str().unwrap()).unwrap();
                let fields = &fields["context"];
                for private in [
                    "/srv/stations",
                    "internal/entry",
                    "tables/private",
                    "observations.csv",
                    "node-a",
                ] {
                    assert!(!wire.to_string().contains(private), "{private}");
                }
                let question = fields["question"].as_str().unwrap();
                let selected = fields["experiments"].as_array().unwrap().iter().find(|r| {
                    r["language"].as_str().is_some_and(|s| question.contains(s))
                        && r["dataset_format"]
                            .as_str()
                            .is_some_and(|s| question.contains(s))
                });
                let answer = selected.map_or_else(
                    || json!({"clarify":"请选择语言和输出格式。"}),
                    |r| json!({"name":r["name"],"input":r["inputs"][0],"params":{"subset":"all"},"timeout_seconds":10}),
                );
                json!({"choices":[{"message":{"role":"assistant","content":answer.to_string()},"finish_reason":"stop"}]}).to_string()
            });
        }
    });
    let routes = Dispatcher::default();
    routes
        .subscriptions
        .lock()
        .unwrap()
        .insert(1, ("node-a".into(), "remote/kagent_tmux.py".into()));
    let console = LocalConsole::default();
    let agent = DesktopAgent {
        store: &store,
        projects: &projects,
        session_id: Some(1),
        fleet: &FleetMonitor::new(),
        routes: &routes,
        model_selection: Some(&model),
        max_iterations: None,
        progress: None,
        console: Scope {
            console: &console,
            project: Some(&project),
        },
    };

    for ((name, script, output, hash), request) in choices.into_iter().zip([
        "数据集计算：用 Python 生成 arrow 文件",
        "数据集计算：用 R 生成 feather 文件",
    ]) {
        let id = uuid::Uuid::new_v4().to_string();
        let turn = transport::TEST_CALL
            .scope(
                |action, packet| {
                    assert_eq!(action, "start");
                    let spec = &packet["spec"];
                    assert_eq!(spec["input"], "observations.csv");
                    assert!(matches!(
                        (spec["script"].as_str(), spec["dataset_output"].as_str()),
                        (Some("internal/entry.PY"), Some("tables/private.ArRoW"))
                            | (Some("internal/entry.r"), Some("tables/private.FeaTher"))
                    ));
                    Ok(result(packet))
                },
                respond(&agent, request, Some(&id)),
            )
            .await
            .unwrap();
        assert!(turn.answer.contains(output), "{}", turn.answer);
        let run = records::get(&store, &project, 1, &id).await.unwrap();
        assert_eq!(run.recipe.name, name);
        assert_eq!(run.recipe.script, script);
        assert_eq!(run.receipt.unwrap()["script_sha256"], hash.repeat(64));
    }
    let clarify = transport::TEST_CALL
        .scope(
            |_, _| panic!("clarifying a request started a run"),
            respond(
                &agent,
                "数据集计算：按地区汇总",
                Some(&uuid::Uuid::new_v4().to_string()),
            ),
        )
        .await
        .unwrap();
    assert!(
        clarify.answer.contains("请选择语言") && clarify.answer.contains("「数据集计算：」"),
        "{}",
        clarify.answer
    );
    assert_eq!(records::list(&store, &project, 1).await.unwrap().len(), 2);
    planner.join().unwrap();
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

    // Compare independently registered R and Python recipes using only the archived receipts.
    let mut r_recipe = form;
    r_recipe.name = "station-r".into();
    r_recipe.script = "station.R".into();
    r_recipe.script_sha256 = "d".repeat(64);
    catalog::save_recipe(&reopened, &project, r_recipe)
        .await
        .unwrap();
    let second = uuid::Uuid::new_v4().to_string();
    let request = question.replace("\"station\"", "\"station-r\"");
    transport::TEST_CALL
        .scope(
            |action, packet| {
                assert_eq!(action, "start");
                assert_eq!(packet["spec"]["script"], "station.R");
                Ok(result(packet))
            },
            respond(&fresh_agent, &request, Some(&second)),
        )
        .await
        .unwrap();
    let compare = format!("比较数据集 {id} {second}");
    let compared = transport::TEST_CALL
        .scope(
            |_, _| panic!("comparing archived receipts contacted the remote"),
            respond(&fresh_agent, &compare, None),
        )
        .await
        .unwrap();
    assert!(
        compared
            .answer
            .contains("输入文件字节相同，输出数据集字节相同"),
        "{}",
        compared.answer
    );
    for fragment in [id.as_str(), second.as_str(), "station.py", "station.R", OUT] {
        assert!(compared.answer.contains(fragment));
    }
    let variant = uuid::Uuid::new_v4().to_string();
    transport::TEST_CALL
        .scope(
            |action, packet| {
                assert_eq!(action, "start");
                assert_eq!(packet["spec"]["expected_input_sha256"], "b".repeat(64));
                let mut receipt = result(packet);
                receipt["artifacts"][0]["sha256"] = json!("f".repeat(64));
                Ok(receipt)
            },
            respond(
                &fresh_agent,
                "数据集计算：用同一批数据再跑一次对照",
                Some(&variant),
            ),
        )
        .await
        .unwrap();
    let reports = async {
        let report = respond(&fresh_agent, &format!("实验结果 {variant}"), None)
            .await
            .unwrap();
        assert!(
            report.answer.contains("与基线相比，输出数据集字节不同"),
            "{}",
            report.answer
        );
        let different = respond(&fresh_agent, &format!("比较数据集 {id} {variant}"), None)
            .await
            .unwrap();
        assert!(different
            .answer
            .contains("输入文件字节相同，输出数据集字节不同"));
        let identical_id = respond(&fresh_agent, &format!("比较数据集 {id} {id}"), None)
            .await
            .unwrap_err();
        assert!(identical_id.contains("两个不同"));
        let unknown = uuid::Uuid::new_v4();
        assert!(
            respond(&fresh_agent, &format!("比较数据集 {id} {unknown}"), None)
                .await
                .is_err()
        );
    };
    transport::TEST_CALL
        .scope(|_, _| panic!("receipt lookup dispatched a run"), reports)
        .await;
    let other_project = projects.test_project(dir.path(), "other");
    let outside = DesktopAgent {
        console: Scope {
            console: &console,
            project: Some(&other_project),
        },
        ..fresh_agent
    };
    let error = respond(&outside, &compare, None).await.unwrap_err();
    assert!(error.contains("当前项目或会话"), "{error}");
}

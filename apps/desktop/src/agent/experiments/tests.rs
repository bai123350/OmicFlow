use super::*;
mod dataset;
mod dataset_baseline;

#[test]
fn metric_boundaries_preserve_exact_checks_and_reject_overflow() {
    assert!(within_tolerance(f64::MAX, f64::MAX, 0.0));
    assert!(!within_tolerance(1.0 + f64::EPSILON, 1.0, 0.0));
    assert!(!within_tolerance(f64::from_bits(1), 0.0, 0.0));
    assert!(!within_tolerance(f64::MAX, -f64::MAX, f64::MAX));
    assert!(!within_tolerance(f64::INFINITY, 0.0, 1.0));
    assert!(!within_tolerance(1.0, f64::NAN, 1.0));
    assert!(!within_tolerance(1.0, 1.0, f64::INFINITY));
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "requires KAGENT_TEST_WSL_DISTRO with Python 3.8+"]
async fn locked_comparison_replays_and_rejects_changed_inputs_and_receipts() {
    use std::os::windows::process::CommandExt;
    use std::{
        io::{BufRead, BufReader},
        process::{Command, Stdio},
    };
    let distro = std::env::var("KAGENT_TEST_WSL_DISTRO").unwrap();
    let mut fixture = Command::new("wsl.exe")
        .creation_flags(0x08000000)
        .args([
            "-d",
            &distro,
            "--exec",
            "python3",
            "-B",
            "-c",
            r#"
import pathlib, shutil, sys, tempfile
with tempfile.TemporaryDirectory(prefix='omicflow-lock-') as root:
    for name in ('compare.py','matrix.csv','samples.csv'):
        shutil.copy(pathlib.Path('examples/group-comparison') / name, root)
    for name in ('kagent_experiment.py','kagent_environment.py','kagent_comparison.py'):
        shutil.copy(pathlib.Path('remote') / name, root)
    print(root, flush=True)
    sys.stdin.buffer.read()
"#,
        ])
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut root = String::new();
    BufReader::new(fixture.stdout.take().unwrap())
        .read_line(&mut root)
        .unwrap();
    let root = root.trim();
    assert!(root.starts_with("/tmp/omicflow-lock-"));
    transport::TEST_WSL
        .scope(distro, async {
            let routes = Dispatcher::default();
            routes
                .subscriptions
                .lock()
                .unwrap()
                .insert(1, ("node-a".into(), format!("{root}/kagent_tmux.py")));
            let sha = inspect(&routes, "node-a", root, "compare.py")
                .await
                .unwrap();
            let mut recipe = sample_recipe(root, &sha);
            recipe.script = "compare.py".into();
            recipe.inputs = BTreeMap::from([("matrix".into(), "matrix.csv".into())]);
            recipe.companions = BTreeMap::from([("samples".into(), "samples.csv".into())]);
            recipe.parameters.clear();
            recipe.environment_lock = Some(environment::inspect(&routes, &recipe).await.unwrap());
            recipe.validate().unwrap();
            let dir = tempfile::tempdir().unwrap();
            let store = ChatStore::new(dir.path().into());
            catalog::save_recipe(&store, "A", recipe.clone())
                .await
                .unwrap();
            let choice = Choice {
                name: recipe.name.clone(),
                input: "matrix".into(),
                params: BTreeMap::new(),
                timeout_seconds: 30,
            };
            let mut previous: Option<Run> = None;
            let lock = recipe.environment_lock.as_ref().unwrap();
            let matrix = lock.inputs["matrix"].clone();
            let samples = lock.companions["samples"].clone();
            let study = store
                .run(move |conn| {
                    crate::storage::studies::fixture_comparison(&conn, &matrix, &samples)
                })
                .await
                .unwrap();
            let request = |id: String, study| matched::Request {
                spoken: true,
                id,
                study,
                project: "A".into(),
                session: 1,
                matrix: lock.inputs["matrix"].clone(),
                samples: lock.companions["samples"].clone(),
            };
            let test_id = uuid::Uuid::new_v4().to_string();
            assert!(request(test_id.clone(), study + 1)
                .submit(&store, &routes)
                .await
                .is_err());
            assert!(records::find(&store, "A", 1, &test_id)
                .await
                .unwrap()
                .is_none());
            for _ in 0..2 {
                let id = uuid::Uuid::new_v4().to_string();
                let mut run = if previous.is_none() {
                    request(id.clone(), study)
                        .submit(&store, &routes)
                        .await
                        .unwrap()
                } else {
                    start(
                        &store,
                        &routes,
                        "A",
                        1,
                        &id,
                        &choice,
                        None,
                        previous.as_ref().map(|r| r.run_id.as_str()),
                        Some(&recipe),
                    )
                    .await
                    .unwrap()
                };
                for _ in 0..24 {
                    if run
                        .receipt
                        .as_ref()
                        .is_some_and(|r| r["status"] != "running")
                    {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    run = observe(&store, run).await.unwrap();
                }
                let r = run.receipt.as_ref().unwrap();
                assert_eq!(r["status"], "succeeded", "{r}");
                assert_eq!(r["comparison"]["version"], 1);
                let origin = id.clone();
                let archived = store.run(move |db| {
                    let raw: String = db.query_row(
                        "SELECT body FROM desktop_study_versions WHERE study=?1 AND kind='analysis' AND origin=?2 ORDER BY id DESC LIMIT 1",
                        rusqlite::params![study, origin], |row| row.get(0)
                    ).map_err(|err| err.to_string())?;
                    serde_json::from_str::<serde_json::Value>(&raw).map_err(|err|err.to_string())
                }).await.unwrap();
                assert_eq!(archived["evidence"][0]["locator"],"datasets[0]");
                assert_eq!(archived["receipt"]["comparison"],r["comparison"]);
                assert_eq!(archived["receipt"]["environment"],r["environment"]);
                assert_eq!(
                    r["environment"]["sha256"],
                    recipe.environment_lock.as_ref().unwrap().sha256
                );
                if let Some(prior) = previous {
                    assert_eq!(r["metrics"], prior.receipt.unwrap()["metrics"]);
                    assert_eq!(run.baseline_id.as_deref(), Some(prior.run_id.as_str()));
                } else {
                    assert_eq!(
                        request(id, study).submit(&store, &routes).await.unwrap(),
                        run
                    );
                }
                for field in [
                    "/environment/sha256",
                    "/comparison/table_sha256",
                    "/companions/samples/sha256",
                    "/input_sha256",
                ] {
                    let mut bad = r.clone();
                    *bad.pointer_mut(field).unwrap() = json!("0".repeat(64));
                    assert!(transport::validated_receipt(&run, bad).is_err(), "{field}");
                }
                previous = Some(run);
            }
        })
        .await;
    drop(fixture.stdin.take());
    assert!(fixture.wait().unwrap().success());
}

fn sample_recipe(root: &str, hash: &str) -> Recipe {
    Recipe {
        name: "station".into(),
        host: "node-a".into(),
        root: root.into(),
        script: "station.py".into(),
        script_sha256: hash.into(),
        dataset_output: None,
        input_check: None,
        companions: Default::default(),
        environment_lock: None,
        inputs: BTreeMap::from([("observations".into(), "observations.csv".into())]),
        parameters: BTreeMap::from([("subset".into(), vec!["all".into(), "paired".into()])]),
        max_seconds: 60,
    }
}

fn completed_run() -> (Run, serde_json::Value) {
    let recipe = sample_recipe("/srv/stations", &"a".repeat(64));
    let run = Run {
        run_id: "4c00e50f-9fbf-483b-b7e0-d91ff8cf0137".into(),
        project: "project".into(),
        session_id: 1,
        recipe,
        input: "observations".into(),
        params: BTreeMap::new(),
        timeout_seconds: 20,
        helper: "remote/worker".into(),
        question: None,
        baseline_id: None,
        expected_input_sha256: None,
        replication_id: None,
        receipt: None,
    };
    let receipt = json!({"run_id":run.run_id,"run_dir":format!("/srv/stations/.omicflow-runs/{}",run.run_id),
        "status":"succeeded","metrics":{"change":1.0},"artifacts":[{"name":"metrics.csv","sha256":"c".repeat(64)},
        {"name":"figures/result.svg","sha256":"d".repeat(64)}],"stdout_tail":"","stderr_tail":"",
        "input_sha256":"b".repeat(64),"script_sha256":run.recipe.script_sha256});
    (run, receipt)
}

#[test]
fn input_checks_bind_the_sent_spec_and_block_before_launch() {
    use sha2::{Digest, Sha256};
    let (mut run, mut receipt) = completed_run();
    run.recipe.input_check = Some(
        serde_json::from_value(json!({"version":2,"rules":[{
            "name":"height","kind":"number","unit":"m","min":"0","max":"3",
            "missing_pct":0,"unique":false,"outliers":false,"severity":"block"
        }]}))
        .unwrap(),
    );
    run.recipe.validate().unwrap();
    let packet = run_packet(&run).unwrap();
    let encoded = packet["spec"]["input_check"].as_str().unwrap();
    let sha = format!("{:x}", Sha256::digest(encoded.as_bytes()));
    receipt["timeline"] = json!([
        {"stage":"claimed","at_ms":1},{"stage":"script_verified","at_ms":2},
        {"stage":"input_verified","at_ms":3},{"stage":"process_started","at_ms":4},
        {"stage":"process_exited","at_ms":5},{"stage":"collecting_outputs","at_ms":6},
        {"stage":"succeeded","at_ms":7}
    ]);
    receipt["exit_code"] = json!(0);
    assert!(transport::validated_receipt(&run, receipt.clone()).is_err());
    receipt["input_check"] = json!({"version":2,"rules_sha256":sha,
        "input_sha256":receipt["input_sha256"],"rows":2,"issues":[],"blocked":false});
    assert!(transport::validated_receipt(&run, receipt.clone()).is_ok());
    receipt["input_check"]["blocked"] = json!(true);
    receipt["input_check"]["issues"] = json!([{"rule":0,"code":"range","count":2,"first_row":2}]);
    assert!(transport::validated_receipt(&run, receipt.clone()).is_err());
    receipt["timeline"].as_array_mut().unwrap().truncate(3);
    receipt["timeline"][2]["stage"] = json!("failed");
    receipt["status"] = json!("failed");
    receipt["exit_code"] = json!(null);
    receipt["metrics"] = json!({});
    receipt["artifacts"] = json!([]);
    assert!(transport::validated_receipt(&run, receipt).is_ok());
    run.recipe.inputs.insert("other".into(), "data.rds".into());
    assert!(run.recipe.validate().is_err());
}

#[test]
fn completed_measures_require_matching_inputs_and_named_artifacts() {
    let (mut run, mut receipt) = completed_run();
    assert!(transport::validated_receipt(&run, receipt.clone()).is_ok());
    run.expected_input_sha256 = Some("0".repeat(64));
    assert!(transport::validated_receipt(&run, receipt.clone()).is_err());
    run.expected_input_sha256 = None;
    for name in ["../unrelated.svg", r"figures\result.svg"] {
        receipt["artifacts"][1]["name"] = name.into();
        assert!(transport::validated_receipt(&run, receipt.clone()).is_err());
    }
    receipt["artifacts"].as_array_mut().unwrap().pop();
    receipt["script_sha256"] = "e".repeat(64).into();
    assert!(transport::validated_receipt(&run, receipt).is_err());
}

#[test]
fn execution_timeline_survives_validation_without_inventing_legacy_details() {
    let (run, mut receipt) = completed_run();
    let old = transport::validated_receipt(&run, receipt.clone()).unwrap();
    assert!(old.get("timeline").is_none() && old.get("exit_code").is_none());
    receipt["timeline"] = json!([
        {"stage":"claimed", "at_ms":1797000000000_u64},
        {"stage":"script_verified", "at_ms":1797000000010_u64},
        {"stage":"input_verified", "at_ms":1797000000020_u64},
        {"stage":"process_started", "at_ms":1797000000021_u64},
        {"stage":"process_exited", "at_ms":1797000000500_u64},
        {"stage":"collecting_outputs", "at_ms":1797000000500_u64},
        {"stage":"succeeded", "at_ms":1797000000600_u64}
    ]);
    receipt["exit_code"] = 0.into();
    receipt["stdout_bytes"] = 8416.into();
    receipt["stdout_tail"] = "x".repeat(4096).into();
    receipt["stderr_bytes"] = 0.into();
    let accepted = transport::validated_receipt(&run, receipt.clone()).unwrap();
    for field in ["timeline", "exit_code", "stdout_bytes", "stderr_bytes"] {
        assert_eq!(accepted[field], receipt[field]);
    }
    for (path, invalid) in [
        ("/exit_code", json!(7)),
        ("/exit_code", json!(null)),
        ("/timeline", json!([])),
        ("/timeline/0/stage", json!("invented")),
        ("/timeline/4/stage", json!("process_started")),
        ("/timeline/2/at_ms", json!(1797000000001_u64)),
        ("/timeline/6/stage", json!("failed")),
        ("/stdout_bytes", json!(-1)),
        ("/stdout_bytes", json!(0)),
        ("/stdout_tail", json!("short")),
        ("/stderr_bytes", json!(4)),
        ("/stdout_tail", json!("x".repeat(4097))),
    ] {
        let mut changed = receipt.clone();
        *changed.pointer_mut(path).unwrap() = invalid;
        assert!(
            transport::validated_receipt(&run, changed).is_err(),
            "{path}"
        );
    }
    receipt["status"] = "running".into();
    receipt["artifacts"] = json!([]);
    receipt["metrics"] = json!({});
    receipt["exit_code"] = json!(null);
    receipt["timeline"].as_array_mut().unwrap().truncate(4);
    assert!(transport::validated_receipt(&run, receipt.clone()).is_ok());
    receipt["status"] = "failed".into();
    receipt["timeline"]
        .as_array_mut()
        .unwrap()
        .push(json!({"stage":"interrupted", "at_ms":1797000000400_u64}));
    assert!(transport::validated_receipt(&run, receipt.clone()).is_ok());
    receipt["exit_code"] = 0.into();
    assert!(transport::validated_receipt(&run, receipt.clone()).is_err());
    receipt["status"] = "timed_out".into();
    receipt["exit_code"] = (-9).into();
    receipt["timeline"][4]["stage"] = "process_exited".into();
    receipt["timeline"]
        .as_array_mut()
        .unwrap()
        .push(json!({"stage":"timed_out", "at_ms":1797000000500_u64}));
    assert!(transport::validated_receipt(&run, receipt).is_ok());
}

// Use a real Linux filesystem for the detached worker. The fixture owns its
// private directory and cleans it on stdin EOF, including when an assertion fails.
#[cfg(windows)]
#[tokio::test]
#[ignore = "requires KAGENT_TEST_WSL_DISTRO with Python 3"]
async fn registered_station_experiment_replays_from_the_chat_entry() {
    use crate::{
        agent::service::DesktopAgent,
        servers::local_console::{LocalConsole, Scope},
    };
    use kagent_core::{agent::respond, monitor::FleetMonitor};
    use std::os::windows::process::CommandExt;
    use std::{
        io::{BufRead, BufReader},
        process::{Command, Stdio},
        time::Duration,
    };
    let distro = std::env::var("KAGENT_TEST_WSL_DISTRO").unwrap();
    let mut fixture = Command::new("wsl.exe")
        .creation_flags(0x08000000)
        .args([
            "-d",
            &distro,
            "--exec",
            "python3",
            "-B",
            "-c",
            r#"
import pathlib, shutil, sys, tempfile
repo = pathlib.Path.cwd()
with tempfile.TemporaryDirectory(prefix='omicflow-station-') as root:
    for name in ('station.py','observations.csv'):
        shutil.copy(repo / 'examples/station-trend' / name, root)
    shutil.copy(repo / 'remote/kagent_experiment.py', root)
    print(root, flush=True)
    sys.stdin.buffer.read()
"#,
        ])
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut root = String::new();
    BufReader::new(fixture.stdout.take().unwrap())
        .read_line(&mut root)
        .unwrap();
    let root = root.trim();
    assert!(root.starts_with("/tmp/omicflow-station-"), "{root}");
    transport::TEST_WSL.scope(distro,async {
        let temp=tempfile::tempdir().unwrap();
        let database=temp.path().join("app-data");
        let store=ChatStore::new(database.clone());
        let projects=ProjectStore::new(database.clone());
        let project=projects.test_project(temp.path(),"stations");
        let routes=Dispatcher::default();
        routes.subscriptions.lock().unwrap().insert(1,("node-a".into(),format!("{root}/kagent_tmux.py")));
        let sha=inspect(&routes,"node-a",root,"station.py").await.unwrap();
        catalog::save_recipe(&store,&project,sample_recipe(root,&sha)).await.unwrap();
        let fleet=FleetMonitor::new();
        let console=LocalConsole::default();
        let listener=std::net::TcpListener::bind(("127.0.0.1",0)).unwrap();
        crate::models::picker::ModelPicker::default().add(&store,crate::models::ModelSelection{
            provider:crate::models::catalog::ModelProvider::Custom,model:Some("fixture".into()),
            base_url:Some(format!("http://{}/v1/",listener.local_addr().unwrap())),
        }).await.unwrap();
        let planner=std::thread::spawn(move|| {
            let (_, selection_request) = crate::models::mock_exchange(&listener, "200 OK", |_,_| {
                let selected = json!({"name":"station","input":"observations","params":{"subset":"all"},"timeout_seconds":30});
                json!({"choices":[{"message":{"role":"assistant","content":selected.to_string()},"finish_reason":"stop"}]}).to_string()
            });
            let (_, hypothesis_request) = crate::models::mock_exchange(&listener, "200 OK", |_,_| {
                let plan = json!({
                    "explanations": [
                        {"explanation":"原有站点的测量值普遍增加","prediction":"固定站点后涨幅应接近原涨幅",
                          "evidence":[{"id":1,"quote":"今年站点的平均测量值升高"},{"id":3,"quote":"change = 9.0"}]},
                        {"explanation":"新增站点拉高总体均值","prediction":"固定站点后涨幅应接近零",
                          "evidence":[{"id":3,"quote":"change = 9.0"}]}
                    ],
                    "assessments":[{"name":"station","reason":"固定两年共有站点，比较同一指标的涨幅",
                        "test":{"input":"observations","params":{"subset":"paired"},"metric":"change",
                                "ranges":[{"min":7,"max":11},{"min":-2,"max":2}]}}],
                    "missing":[]
                });
                json!({"choices":[{"message":{"role":"assistant","content":plan.to_string()},"finish_reason":"stop"}]}).to_string()
            });
            (selection_request, hypothesis_request)
        });
        let agent=DesktopAgent{store:&store,projects:&projects,session_id:Some(1),fleet:&fleet,routes:&routes,
            model_selection:None,max_iterations:None,progress:None,console:Scope{console:&console,project:Some(&project)}};
        let mut old_hash=None;
        let plan_id = uuid::Uuid::new_v4().to_string();
        for (subset,delta) in [("all",9.0),("paired",1.0)]{
            let id=uuid::Uuid::new_v4().to_string();
            let question=if subset=="all"{"运行实验：用全部站点比较年度均值，最多运行 30 秒。"}else{"用同一批数据再跑一次对照"};
            let turn=respond(&agent,question,Some(&id)).await.unwrap();
            assert!(turn.answer.contains(&id));
            let fresh=ChatStore::new(database.clone());
            let finished=tokio::time::timeout(Duration::from_secs(30),async{
                loop{
                    let run=records::get(&fresh,&project,1,&id).await.unwrap();
                    let run=observe(&fresh,run).await.unwrap();
                    if run.receipt.as_ref().unwrap()["status"]!="running"{break run}
                    tokio::time::sleep(Duration::from_millis(80)).await;
                }
            }).await.unwrap();
            let r=finished.receipt.unwrap();
            assert_eq!(r["status"],"succeeded","{r}");
            assert_eq!(r["timeline"][6]["stage"],"succeeded");
            assert_eq!(r["exit_code"],0);
            assert!(r["stdout_bytes"].as_u64().is_some());
            assert_eq!(records::get(&fresh,&project,1,&id).await.unwrap().receipt.as_ref(),Some(&r));
            assert_eq!(r["metrics"]["change"].as_f64(),Some(delta));
            assert!(r["artifacts"].as_array().unwrap().iter().any(|a|a["name"]=="yearly_means.csv"));
            if let Some(hash)=old_hash.replace(r["input_sha256"].clone()) {assert_eq!(r["input_sha256"],hash);}
            let replay=respond(&agent,question,Some(&id)).await.unwrap();
            assert_eq!(replay.answer,turn.answer);
            let result=respond(&agent,&format!("实验结果 {id}"),None).await.unwrap();
            assert!(result.answer.contains("已完成") && result.answer.contains("change = "));
            if subset == "all" {
                let ask = "提出竞争假设：今年站点的平均测量值升高，是原有站点变化还是新增站点拉高均值？";
                let turn = respond(&agent, ask, Some(&plan_id)).await.unwrap();
                assert_eq!(turn.mode, "hypothesis_plan", "{}", turn.answer);
                let saved = hypotheses::get(&fresh, &project, 1, &plan_id).await.unwrap();
                assert!(saved.explanations[0].evidence.iter().any(|e| e.kind == "experiment" && e.reference == id));
                let choice = saved.selected.unwrap();
                assert_eq!(choice.baseline_id.as_deref(), Some(id.as_str()));
                assert_eq!(choice.params["subset"], "paired");
                assert_eq!(choice.metric, "change");
                assert_eq!(records::list(&fresh, &project, 1).await.unwrap().len(), 1);
            }
            if subset=="paired"{ assert!(result.answer.contains("差值 -8"),"{}",result.answer); }
        }
        let (run_request, plan_request) = planner.join().unwrap();
        let sent=run_request.to_string();
        assert!(sent.contains("station") && sent.contains("paired"));
        assert!(!sent.contains(root) && !sent.contains("observations.csv"));
        assert_eq!(records::list(&store,&project,1).await.unwrap().len(),2);
        let sent = plan_request.to_string();
        assert!(sent.contains("change") && sent.contains("paired") && !sent.contains(root));
        let reopened = ChatStore::new(database);
        assert!(hypothesis_run::confirm(&reopened, &routes, "another-project", 1, &plan_id).await.is_err());
        let original = sample_recipe(root, &sha);
        let mut changed_registration = original.clone();
        changed_registration.max_seconds += 1;
        catalog::save_recipe(&reopened, &project, changed_registration).await.unwrap();
        assert!(hypothesis_run::confirm(&reopened, &routes, &project, 1, &plan_id).await.is_err());
        assert!(records::find(&reopened, &project, 1, &plan_id).await.unwrap().is_none());
        catalog::save_recipe(&reopened, &project, original).await.unwrap();
        let submitted = hypothesis_run::confirm(&reopened, &routes, &project, 1, &plan_id).await.unwrap();
        let measured = tokio::time::timeout(Duration::from_secs(30), async {
            let mut run = submitted;
            while run.receipt.as_ref().unwrap()["status"] == "running" {
                tokio::time::sleep(Duration::from_millis(80)).await;
                run = observe(&reopened, run).await.unwrap();
            }
            run
        }).await.unwrap();
        let receipt = measured.receipt.as_ref().unwrap();
        assert_eq!(receipt["status"], "succeeded", "{receipt}");
        assert_eq!(receipt["metrics"]["change"].as_f64(), Some(1.0));
        assert_eq!(Some(&receipt["input_sha256"]), old_hash.as_ref());
        let replay = hypothesis_run::confirm(&reopened, &routes, &project, 1, &plan_id).await.unwrap();
        assert_eq!(measured, replay);
        assert_eq!(records::list(&reopened, &project, 1).await.unwrap().len(), 3);
    }).await;
    drop(fixture.stdin.take());
    assert!(fixture.wait().unwrap().success());
}

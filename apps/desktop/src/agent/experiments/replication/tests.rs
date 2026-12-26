use super::*;
use serde_json::Value;
use std::cell::RefCell;

fn recipe() -> Recipe {
    Recipe {
        name: "score".into(),
        host: "node-a".into(),
        root: "/srv/model".into(),
        script: "score.py".into(),
        script_sha256: "a".repeat(64),
        dataset_output: None,
        input_check: None,
        companions: Default::default(),
        environment_lock: None,
        inputs: BTreeMap::from([("test".into(), "test.csv".into())]),
        parameters: BTreeMap::from([
            ("seed".into(), vec!["1".into(), "2".into(), "3".into()]),
            ("fold".into(), vec!["test".into()]),
        ]),
        max_seconds: 30,
    }
}
fn selection() -> Repetitions {
    Repetitions {
        input: "test".into(),
        params: BTreeMap::from([("fold".into(), "test".into())]),
        seeds: vec!["1".into(), "2".into(), "3".into()],
        timeout_seconds: 10,
        budget_seconds: 30,
    }
}
#[test]
fn only_registered_distinct_seeds_within_the_total_budget_can_run() {
    let recipe = recipe();
    assert_eq!(selection().selections(&recipe).unwrap().len(), 3);
    for seeds in [vec!["1", "1"], vec!["2", "unregistered"], vec!["3"]] {
        let mut requested = selection();
        requested.seeds = seeds.into_iter().map(str::to_owned).collect();
        assert!(requested.selections(&recipe).is_err());
    }
    let mut requested = selection();
    requested.budget_seconds = 29;
    assert!(requested.selections(&recipe).is_err());
}

#[derive(Default)]
struct Remote {
    packets: Vec<(String, Value)>,
    runs: BTreeMap<String, Value>,
}
tokio::task_local! { static REMOTE: RefCell<Remote>; }
fn reply(action: &str, packet: &Value) -> Result<Value, String> {
    REMOTE.with(|state| state.borrow_mut().reply(action, packet))
}

impl Remote {
    fn reply(&mut self, action: &str, packet: &Value) -> Result<Value, String> {
        self.packets.push((action.into(), packet.clone()));
        if action == "inspect" {
            assert_eq!(
                packet,
                &json!({"root":"/srv/model","script":"score.py","input":"test.csv"})
            );
            return Ok(json!({"script_sha256":"a".repeat(64),"input_sha256":"b".repeat(64)}));
        }
        let id = packet["run_id"].as_str().unwrap();
        if action == "lookup" {
            return Ok(self
                .runs
                .get(id)
                .cloned()
                .unwrap_or_else(|| json!({"run_id":id,"missing":true})));
        }
        assert!(
            !self.runs.contains_key(id),
            "an existing run was submitted twice"
        );
        assert_eq!(action, "start");
        let spec = &packet["spec"];
        assert_eq!(spec["expected_input_sha256"], "b".repeat(64));
        assert_eq!(spec["script_sha256"], "a".repeat(64));
        assert_eq!(spec["input"], "test.csv");
        assert_eq!(spec["params"]["fold"], "test");
        let seed: i32 = spec["params"]["seed"].as_str().unwrap().parse().unwrap();
        let mut result = json!({"run_id":id,"run_dir":format!("/srv/model/.omicflow-runs/{id}"),
            "script_sha256":"a".repeat(64),"input_sha256":"b".repeat(64),"status":"succeeded","stdout_tail":"", "stderr_tail":"",
            "metrics":{"score":2*seed},"artifacts":[{"name":"metrics.csv","sha256":"c".repeat(64)}]});
        if seed == 2 {
            result["status"] = "failed".into();
            result["metrics"] = json!({});
            result["error"] = "seed 2 failed".into();
        }
        self.runs.insert(id.into(), result.clone());
        if seed == 2 {
            return Err("lost acknowledgement".into());
        }
        Ok(result)
    }
}

#[tokio::test]
async fn chat_replays_an_explicit_seed_budget_and_reports_measured_variation() {
    use crate::{
        agent::service::DesktopAgent,
        servers::local_console::{LocalConsole, Scope},
    };
    use kagent_core::{agent::respond, monitor::FleetMonitor};
    let temp = tempfile::tempdir().unwrap();
    let database = temp.path().join("app-data");
    let store = ChatStore::new(database.clone());
    let projects = ProjectStore::new(database);
    let project = projects.test_project(temp.path(), "seeds");
    let recipe = recipe();
    catalog::save_recipe(&store, &project, recipe.clone())
        .await
        .unwrap();
    let routes = Dispatcher::default();
    routes
        .subscriptions
        .lock()
        .unwrap()
        .insert(1, (recipe.host.clone(), "/srv/helper.py".into()));
    let agent = DesktopAgent {
        store: &store,
        projects: &projects,
        session_id: Some(1),
        fleet: &FleetMonitor::new(),
        routes: &routes,
        model_selection: None,
        max_iterations: None,
        progress: None,
        console: Scope {
            console: &LocalConsole::default(),
            project: Some(&project),
        },
    };
    let id = uuid::Uuid::new_v4().to_string();
    let question = r#"运行实验：{"name":"score","input":"test","params":{"fold":"test"},"seeds":["1","2","3"],"timeout_seconds":10,"budget_seconds":30}"#;
    let scenario = async {
        assert!(respond(&agent, question, Some(&id))
            .await
            .unwrap_err()
            .contains("lost acknowledgement"));
        let partial = respond(&agent, &format!("复核结果 {id}"), None)
            .await
            .unwrap();
        assert!(partial.answer.contains("seed 2 · 失败"));
        assert!(partial.answer.contains("seed 3 · 待回执"));
        let missing = records::list(&store, &project, 1)
            .await
            .unwrap()
            .into_iter()
            .find(|r| r.receipt.is_none())
            .unwrap();
        let status = respond(&agent, &format!("实验结果 {}", missing.run_id), None)
            .await
            .unwrap();
        assert!(status.answer.contains("尚未确认远端执行情况"));
        REMOTE.with(|r| {
            let remote = r.borrow();
            assert_eq!(remote.runs.len(), 2);
            assert!(remote.packets[5..].iter().all(|(op, _)| op == "lookup"));
        });
        let finished = respond(&agent, question, Some(&id)).await.unwrap();
        assert!(finished.answer.contains("总运行时限 30 秒"));
        assert!(finished.answer.contains("seed 2 · 失败"));
        assert!(finished.answer.contains("score 最小–最大：2–6（n=2）"));
        let result = respond(&agent, &format!("复核结果 {id}"), None)
            .await
            .unwrap();
        assert_eq!(finished.answer, result.answer);
        REMOTE.with(|r| assert_eq!(r.borrow().runs.len(), 3));
    };
    REMOTE
        .scope(
            RefCell::default(),
            transport::TEST_CALL.scope(reply, scenario),
        )
        .await;
}

#[tokio::test]
async fn reopening_finishes_missing_runs_with_stable_ids_and_per_seed_receipts() {
    let temp = tempfile::tempdir().unwrap();
    let recipe = recipe();
    let selected = selection();
    let id = uuid::Uuid::new_v4().to_string();
    let routes = Dispatcher::default();
    routes
        .subscriptions
        .lock()
        .unwrap()
        .insert(1, (recipe.host.clone(), "/srv/helper.py".into()));
    let store = ChatStore::new(temp.path().into());
    catalog::save_recipe(&store, "project", recipe.clone())
        .await
        .unwrap();
    let exercise = async {
        assert!(
            launch(&store, &routes, "project", 1, &id, &recipe, &selected)
                .await
                .unwrap_err()
                .contains("lost acknowledgement")
        );
        let initial = records::list(&store, "project", 1).await.unwrap();
        assert_eq!(initial.len(), 3);
        assert_eq!(
            initial.iter().filter(|run| run.receipt.is_some()).count(),
            1
        );
        let reopened = ChatStore::new(temp.path().into());
        reopened.clear().await.unwrap();
        let mut later = recipe.clone();
        later.script_sha256 = "d".repeat(64);
        catalog::save_recipe(&reopened, "project", later)
            .await
            .unwrap();
        let runs = launch(&reopened, &routes, "project", 1, &id, &recipe, &selected)
            .await
            .unwrap();
        assert_eq!(runs[0].run_id, id);
        for (run, seed) in runs.iter().zip(&selected.seeds) {
            assert_eq!(&run.params["seed"], seed);
            assert_eq!(
                &records::get(&reopened, "project", 1, &run.run_id)
                    .await
                    .unwrap(),
                run
            );
            assert!(initial.iter().any(|r| r.run_id == run.run_id));
        }
        assert_eq!(runs[0].receipt.as_ref().unwrap()["metrics"]["score"], 2.0);
        assert_eq!(runs[1].receipt.as_ref().unwrap()["status"], "failed");
        assert_eq!(runs[2].receipt.as_ref().unwrap()["metrics"]["score"], 6.0);
        assert_eq!(
            launch(&reopened, &routes, "project", 1, &id, &recipe, &selected)
                .await
                .unwrap(),
            runs
        );
        REMOTE.with(|r| {
            let remote = r.borrow();
            assert_eq!(remote.runs.len(), 3);
            let events = remote
                .packets
                .iter()
                .map(|(op, p)| (op.as_str(), p["spec"]["params"]["seed"].as_str()))
                .collect::<Vec<_>>();
            assert_eq!(
                events,
                [
                    ("inspect", None),
                    ("lookup", Some("1")),
                    ("start", Some("1")),
                    ("lookup", Some("2")),
                    ("start", Some("2")),
                    ("lookup", Some("2")),
                    ("lookup", Some("3")),
                    ("start", Some("3"))
                ]
            );
        });
        reopened.clear().await.unwrap();
        assert!(records::list(&reopened, "project", 1)
            .await
            .unwrap()
            .is_empty());
        assert!(records::find(&reopened, "project", 1, &id).await.is_err());
    };
    REMOTE
        .scope(
            RefCell::default(),
            transport::TEST_CALL.scope(reply, exercise),
        )
        .await;
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "requires KAGENT_TEST_WSL_DISTRO with Python 3"]
async fn linux_seed_replicates_recover_after_a_lost_remote_acknowledgement() {
    use sha2::{Digest, Sha256};
    use std::{
        io::{BufRead, BufReader},
        os::windows::process::CommandExt,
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
with tempfile.TemporaryDirectory(prefix='kagent-seeds-') as directory:
    root = pathlib.Path(directory)
    shutil.copy('remote/kagent_experiment.py', root / 'runner.py')
    (root / 'kagent_experiment.py').write_text('''import pathlib, runner, sys, time
action, token = sys.argv[1:]
packet = runner.request(action, token)
if action == "inspect" and "input" in packet:
    pathlib.Path(__file__).with_name("inspected").touch(exist_ok=False)
    time.sleep(13)
runner.main(sys.argv[1:])
if action == "start" and packet["spec"]["params"]["seed"] == "2":
    sys.exit("lost acknowledgement")
''')
    (root / 'test.csv').write_text('2')
    (root / 'score.py').write_text('''import json, pathlib, sys
seed = int(json.loads(pathlib.Path(sys.argv[2]).read_text())['seed'])
with open('starts', 'a') as counter: counter.write('x')
if seed == 2: raise ValueError('seed 2 failed')
score = seed * int(pathlib.Path(sys.argv[1]).read_text())
pathlib.Path('metrics.csv').write_text(f'score\\n{score}\\n')
''')
    print(root, flush=True)
    sys.stdin.buffer.read()
    runs = list((root / '.omicflow-runs').iterdir())
    assert len(runs) == 3 and all((run / 'starts').read_text() == 'x' for run in runs)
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
    assert!(root.starts_with("/tmp/kagent-seeds-"));
    transport::TEST_WSL
        .scope(distro, async {
            let dir = tempfile::tempdir().unwrap();
            let store = ChatStore::new(dir.path().into());
            let mut recipe = recipe();
            recipe.root = root.into();
            let routes = Dispatcher::default();
            routes
                .subscriptions
                .lock()
                .unwrap()
                .insert(1, (recipe.host.clone(), format!("{root}/kagent_tmux.py")));
            recipe.script_sha256 = super::super::inspect(&routes, &recipe.host, root, "score.py")
                .await
                .unwrap();
            catalog::save_recipe(&store, "demo", recipe.clone())
                .await
                .unwrap();
            let group = uuid::Uuid::new_v4().to_string();
            let selected = selection();
            let (first, ordinary) = tokio::join!(
                launch(&store, &routes, "demo", 1, &group, &recipe, &selected),
                crate::servers::ssh::read_ssh(&recipe.host, "sleep 13", 1024)
            );
            assert!(ordinary.unwrap_err().contains("超时"));
            let error = first.unwrap_err();
            assert!(error.contains("lost acknowledgement"), "{error}");
            let runs = records::list(&store, "demo", 1).await.unwrap();
            assert_eq!(runs.len(), 3);
            let input_hash = format!("{:x}", Sha256::digest(b"2"));
            for run in &runs {
                assert_eq!(run.expected_input_sha256.as_ref(), Some(&input_hash));
            }
            drop(store);
            let reopened = ChatStore::new(dir.path().into());
            let completed = tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    let runs = launch(&reopened, &routes, "demo", 1, &group, &recipe, &selection())
                        .await
                        .unwrap();
                    if runs
                        .iter()
                        .all(|run| run.receipt.as_ref().unwrap()["status"] != "running")
                    {
                        break runs;
                    }
                    tokio::time::sleep(Duration::from_millis(80)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(
                completed[0].receipt.as_ref().unwrap()["metrics"]["score"],
                2.0
            );
            assert_eq!(completed[1].receipt.as_ref().unwrap()["status"], "failed");
            assert_eq!(
                completed[2].receipt.as_ref().unwrap()["metrics"]["score"],
                6.0
            );
            for finalized in completed {
                assert!(runs
                    .iter()
                    .any(|r| r.run_id == finalized.run_id && r.params == finalized.params));
                assert_eq!(finalized.receipt.unwrap()["input_sha256"], input_hash);
            }
        })
        .await;
    drop(fixture.stdin.take());
    assert!(fixture.wait().unwrap().success());
}

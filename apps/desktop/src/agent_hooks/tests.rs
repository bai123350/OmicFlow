use super::*;
use kagent_core::chat::trace::{ExecutionStep, ExecutionTrace, StepSource, StepState};
use std::{fs, io::Write, time::Duration};

fn hook(helper: &str, marker: &Path, event: Event) -> CommandHook {
    CommandHook {
        name: helper.into(),
        event,
        executable: std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        args: vec![
            "--exact".into(),
            format!("agent_hooks::tests::{helper}"),
            "--nocapture".into(),
            "--skip".into(),
            marker.to_string_lossy().into_owned(),
        ],
        timeout: 4,
        enabled: true,
    }
}
fn marker() -> Option<std::path::PathBuf> {
    std::env::var_os("OMICFLOW_HOOK_EVENT")?;
    let mut args = std::env::args();
    args.find(|s| s == "--skip")?;
    args.next().map(Into::into)
}

#[test]
fn helper_accept() {
    let Some(path) = marker() else {
        return;
    };
    assert!(!std::env::vars().any(|(k, _)| k.ends_with("API_KEY")));
    let data: serde_json::Value = serde_json::from_reader(std::io::stdin().lock()).unwrap();
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    writeln!(f, "{data}").unwrap();
}
#[test]
fn helper_block() {
    if marker().is_some() {
        std::process::exit(2);
    }
}
#[test]
fn helper_delayed_write() {
    if let Some(path) = marker() {
        std::thread::sleep(Duration::from_millis(2200));
        fs::write(path, "should be terminated").unwrap();
    }
}
#[test]
fn helper_child() {
    if let Some(path) = marker() {
        let h = hook("helper_delayed_write", &path, Event::Stop);
        let mut process = std::process::Command::new(h.executable)
            .args(h.args)
            .spawn()
            .unwrap();
        fs::write(path.with_extension("started"), "yes").unwrap();
        let _ = process.wait();
    }
}

async fn seed(store: &ChatStore, config: Config) {
    store
        .run(move |conn| {
            conn.execute_batch(SCHEMA).unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO desktop_hook_settings VALUES(1,1,?1)",
                [serde_json::to_string(&config).unwrap()],
            )
            .unwrap();
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn only_approved_project_file_runs_without_chat_text_and_retries_do_not_rerun() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().join("data"));
    let project = tmp.path().join("project");
    fs::create_dir_all(project.join(".kagent")).unwrap();
    let marker = tmp.path().join("events.jsonl");
    let accepted = hook("helper_accept", &marker, Event::UserPromptSubmit);
    let bytes = serde_json::to_vec(&serde_json::json!({"hooks":[accepted]})).unwrap();
    fs::write(project.join(FILE), &bytes).unwrap();
    let project = project.to_string_lossy().into_owned();
    let approved = parse_file(&project).unwrap();
    assert!(!marker.exists());
    TurnHooks::begin(
        &store,
        Some(&project),
        Some(7),
        Some("00000000-0000-0000-0000-000000000001"),
    )
    .await
    .unwrap();
    assert!(!marker.exists());
    let path = project.clone();
    store
        .run(move |conn| {
            conn.execute(
                "INSERT INTO desktop_hook_trust VALUES(?1,?2)",
                params![path, approved.digest],
            )
            .unwrap();
            Ok(())
        })
        .await
        .unwrap();
    for _ in 0..2 {
        TurnHooks::begin(
            &store,
            Some(&project),
            Some(7),
            Some("00000000-0000-0000-0000-000000000002"),
        )
        .await
        .unwrap();
    }
    let events = fs::read_to_string(&marker).unwrap();
    assert_eq!(events.lines().count(), 1);
    let data: serde_json::Value = serde_json::from_str(events.trim()).unwrap();
    assert_eq!(data["hook_event_name"], "UserPromptSubmit");
    assert_eq!(data.as_object().unwrap().len(), 6);
    assert_eq!(data["session_id"], 7);
    let mut changed = bytes;
    changed.push(b'\n');
    fs::write(Path::new(&project).join(FILE), changed).unwrap();
    TurnHooks::begin(
        &store,
        Some(&project),
        Some(7),
        Some("00000000-0000-0000-0000-000000000003"),
    )
    .await
    .unwrap();
    assert_eq!(fs::read_to_string(&marker).unwrap(), events);
    seed(
        &store,
        Config {
            hooks: vec![hook("helper_block", &marker, Event::UserPromptSubmit)],
            ..Default::default()
        },
    )
    .await;
    for _ in 0..2 {
        assert!(TurnHooks::begin(
            &store,
            Some(&project),
            Some(7),
            Some("00000000-0000-0000-0000-000000000004")
        )
        .await
        .is_err());
    }
}

#[tokio::test]
async fn timeout_kills_spawned_descendants() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("late.txt");
    let h = hook("helper_child", &path, Event::Stop);
    let data = EventData {
        hook_event_name: Event::Stop,
        session_id: 1,
        status: "completed",
        completed_tools: 0,
        failed_tools: 0,
        omitted_steps: 0,
    };
    let result = process::run(&h, &data, Duration::from_secs(1)).await;
    assert_eq!(result, process::Outcome::TimedOut);
    assert!(path.with_extension("started").is_file());
    tokio::time::sleep(Duration::from_millis(1600)).await;
    assert!(!path.exists());
}

#[tokio::test]
async fn stop_summary_counts_completed_tools_and_stays_out_of_model_history() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    seed(
        &store,
        Config {
            summary: true,
            min_failures: 1,
            failure_percent: 50,
            ..Default::default()
        },
    )
    .await;
    let step = |source, state| ExecutionStep {
        id: 1,
        label: "private label".into(),
        source: Some(source),
        state,
        output: "private response text".into(),
        dispatch: None,
        started_ms: None,
        finished_ms: None,
    };
    let trace = ExecutionTrace {
        steps: vec![
            step(StepSource::Research, StepState::Failed),
            step(StepSource::Skill, StepState::Succeeded),
            step(StepSource::Model, StepState::Failed),
            step(StepSource::PowerShell, StepState::Stopped),
        ],
        elapsed_ms: 43,
        omitted_steps: 2,
    };
    let turn = TurnHooks::begin(&store, None, Some(1), Some("summary"))
        .await
        .unwrap();
    turn.finish(&store, true, Some(&trace)).await;
    turn.finish(&store, true, Some(&trace)).await;
    let data = store.run(|conn| view(&conn, "")).await.unwrap();
    assert_eq!(data.recent.len(), 1);
    assert!(data.recent[0].note.contains("50%"));
    assert!(!data.recent[0].note.contains("private"));
    assert!(store.load().await.unwrap().1.history().is_empty());
}

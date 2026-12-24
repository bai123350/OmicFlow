//! Receipt-bound, read-only artifact snapshots for historical runs.
use super::{catalog::db, records, transport, Dispatcher, ProjectStore, Run, State};
use crate::{storage::chat::ChatStore, workspace_files};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Action {
    Verify,
    Freeze,
    Offline,
}

fn artifact(run: &Run, name: &str) -> Result<(String, String), String> {
    records::check_id(&run.run_id)?;
    run.recipe.validate()?;
    run.recipe
        .check_selection(&run.input, &run.params, run.timeout_seconds)?;
    let receipt =
        transport::validated_receipt(run, run.receipt.clone().ok_or("尚未取得实验回执。")?)?;
    if receipt["status"] != "succeeded" {
        return Err("只能核验已成功运行的产物。".into());
    }
    let hash = receipt["artifacts"]
        .as_array()
        .and_then(|items| items.iter().find(|a| a["name"] == name))
        .and_then(|item| item["sha256"].as_str())
        .ok_or("该文件不在本次运行的产物清单中。")?;
    let directory = receipt["run_dir"].as_str().ok_or("运行目录缺失。")?;
    Ok((format!("{directory}/{name}"), hash.to_owned()))
}

fn check_run(conn: &Connection, run: &Run) -> Result<(), String> {
    records::check_active(conn, run.session_id)?;
    let saved = records::lookup(conn, &run.project, run.session_id, &run.run_id)?;
    if saved.as_ref() != Some(run) {
        return Err("实验运行记录已变更或清除，请重新打开。".into());
    }
    Ok(())
}

fn check_bytes(bytes: &[u8], expected: &str, label: &str) -> Result<(), String> {
    if bytes.len() > workspace_files::SNAPSHOT_LIMIT
        || format!("{:x}", Sha256::digest(bytes)) != expected
    {
        return Err(format!(
            "{label}与历史回执中的 SHA-256 不符，已停止显示和归档。"
        ));
    }
    if crate::models::contains_provider_key(&String::from_utf8_lossy(bytes)) {
        return Err(format!("{label}含已配置的模型密钥，已停止显示和归档。"));
    }
    Ok(())
}

type Snapshot = (Vec<u8>, Vec<u8>);

fn read_verified(conn: &Connection, run: &Run, name: &str) -> Result<Snapshot, String> {
    check_run(conn, run)?;
    let (_, expected) = artifact(run, name)?;
    let (sha256, payload, script): (String, Vec<u8>, Vec<u8>) = conn
        .query_row(
            "SELECT sha256,payload,script FROM desktop_experiment_artifacts
         WHERE run_id=?1 AND name=?2 AND length(payload)<=?3 AND length(script)<=?3",
            params![run.run_id, name, workspace_files::SNAPSHOT_LIMIT],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(db)?
        .ok_or("尚无可读取的本地归档，请在服务器在线时核验并归档。")?;
    if sha256 != expected {
        return Err("本地归档摘要与历史回执不一致。".into());
    }
    check_bytes(&payload, &expected, "归档产物")?;
    check_bytes(&script, &run.recipe.script_sha256, "归档脚本")?;
    Ok((payload, script))
}

fn freeze(
    conn: &Connection,
    run: &Run,
    name: &str,
    payload: &[u8],
    script: &[u8],
) -> Result<Snapshot, String> {
    check_run(conn, run)?;
    let (_, hash) = artifact(run, name)?;
    check_bytes(payload, &hash, "产物")?;
    check_bytes(script, &run.recipe.script_sha256, "脚本快照")?;
    // Never repair or replace a previous record, including a damaged one.
    conn.execute(
        "INSERT INTO desktop_experiment_artifacts(run_id,name,sha256,payload,script)
         VALUES (?1,?2,?3,?4,?5) ON CONFLICT(run_id,name) DO NOTHING",
        params![run.run_id, name, hash, payload, script],
    )
    .map_err(db)?;
    read_verified(conn, run, name)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn experiment_artifact(
    project_path: String,
    session_id: i64,
    request_id: String,
    name: String,
    action: Action,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
    routes: State<'_, Dispatcher>,
) -> Result<Value, String> {
    projects.registered_name(project_path.clone()).await?;
    store.verify_session(Some(session_id)).await?;
    let run = records::get(&store, &project_path, session_id, &request_id).await?;
    if run.project != project_path || run.session_id != session_id || run.run_id != request_id {
        return Err("实验记录与当前项目、会话或运行编号不符。".into());
    }
    let (path, hash) = artifact(&run, &name)?;
    // Offline never consults the fleet, SSH, or a possibly changed recipe.
    let remote = if action == Action::Offline {
        None
    } else {
        let bytes = workspace_files::remote_snapshot(&routes, &run.recipe.host, &path).await?;
        let script = if action == Action::Freeze {
            let target =
                super::snapshot_target(&store, &project_path, session_id, &request_id).await?;
            Some(workspace_files::remote_snapshot(&routes, &target.host, &target.path).await?)
        } else {
            check_bytes(&bytes, &hash, "远端产物")?;
            None
        };
        Some((bytes, script))
    };
    store
        .run(move |mut conn| {
            let tx = conn.transaction().map_err(db)?;
            let (bytes, script) = match remote {
                Some((bytes, None)) => {
                    check_run(&tx, &run)?;
                    (bytes, None)
                }
                Some((bytes, Some(source))) => {
                    let (data, code) = freeze(&tx, &run, &name, &bytes, &source)?;
                    (data, Some(code))
                }
                None => {
                    let (data, code) = read_verified(&tx, &run, &name)?;
                    (data, Some(code))
                }
            };
            tx.commit().map_err(db)?;
            let code = script.as_deref().and_then(|s| std::str::from_utf8(s).ok());
            Ok(
                json!({"run_id":run.run_id,"name":name,"sha256":hash,"bytes":bytes.len(),
            "preview":workspace_files::preview_bytes(&bytes),"archived":script.is_some(),
            "script":code, "script_sha256":run.recipe.script_sha256}),
            )
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    const FILE: &str = "results/data.csv";
    const BYTES: &[u8] = b"value\r\n42\r\n";
    const SCRIPT: &[u8] = b"\xef\xbb\xbfprint('ok')\n";

    fn history() -> (Connection, Run) {
        let id = "4c00e50f-9fbf-483b-b7e0-d91ff8cf0137";
        let hash = |bytes: &[u8]| format!("{:x}", Sha256::digest(bytes));
        let mut run: Run = serde_json::from_value(json!({
            "project":"p","session_id":1,"run_id":id,"input":"data","params":{},
            "timeout_seconds":10,"helper":"remote/worker","recipe":{
                "name":"test","host":"node-a","root":"/srv/project","script":"src/test.py",
                "script_sha256":hash(SCRIPT),"inputs":{"data":"input.csv"},
                "parameters":{},"dataset_output":FILE,"max_seconds":60
            }
        }))
        .unwrap();
        let receipt = json!({"run_id":id,"status":"succeeded",
            "run_dir":format!("/srv/project/.omicflow-runs/{id}"),
            "artifacts":[{"name":FILE,"sha256":hash(BYTES)}],"metrics":{},
            "stdout_tail":"","stderr_tail":"","script_sha256":hash(SCRIPT),
            "input_sha256":"a".repeat(64)});
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys=ON;
            CREATE TABLE desktop_chat_sessions(id INTEGER,snapshot TEXT);
            INSERT INTO desktop_chat_sessions VALUES (1,NULL);",
        )
        .unwrap();
        records::initialize(&conn).unwrap();
        conn.execute(
            "INSERT INTO desktop_experiment_runs VALUES (?1,'p',1,?2,?3)",
            params![
                id,
                serde_json::to_string(&run).unwrap(),
                receipt.to_string()
            ],
        )
        .unwrap();
        run.receipt = Some(receipt);
        (conn, run)
    }

    #[test]
    fn rejects_unknown_files_wrong_scope_and_mutated_bytes() {
        let (conn, run) = history();
        assert!(artifact(&run, "../data.csv").is_err());
        assert!(artifact(&run, "other.csv").is_err());
        assert!(read_verified(&conn, &run, FILE).is_err());
        assert!(freeze(&conn, &run, FILE, b"changed", SCRIPT).is_err());
        assert!(freeze(&conn, &run, FILE, BYTES, b"changed").is_err());
        for key in ["project", "session_id", "run_id", "receipt"] {
            let mut wrong = run.clone();
            match key {
                "project" => wrong.project = "q".into(),
                "session_id" => wrong.session_id = 2,
                "run_id" => wrong.run_id = uuid::Uuid::new_v4().to_string(),
                _ => wrong.receipt.as_mut().unwrap()["run_dir"] = "/etc".into(),
            }
            assert!(freeze(&conn, &wrong, FILE, BYTES, SCRIPT).is_err());
        }
        assert!(read_verified(&conn, &run, FILE).is_err());
    }

    #[test]
    fn offline_reads_rehash_both_blobs_and_never_replace_corruption() {
        for column in ["payload", "script", "sha256"] {
            let (mut conn, run) = history();
            freeze(&conn, &run, FILE, BYTES, SCRIPT).unwrap();
            freeze(&conn, &run, FILE, BYTES, SCRIPT).unwrap();
            assert_eq!(
                read_verified(&conn, &run, FILE).unwrap(),
                (BYTES.to_vec(), SCRIPT.to_vec())
            );
            conn.execute(
                &format!("UPDATE desktop_experiment_artifacts SET {column}=?1"),
                [b"changed".as_slice()],
            )
            .unwrap();
            assert!(read_verified(&conn, &run, FILE).is_err());
            assert!(freeze(&conn, &run, FILE, BYTES, SCRIPT).is_err());
            let tx = conn.transaction().unwrap();
            records::clear_finished(&tx).unwrap();
            tx.commit().unwrap();
            assert_eq!(
                conn.query_row(
                    "SELECT count(*) FROM desktop_experiment_artifacts",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
                0
            );
            assert!(freeze(&conn, &run, FILE, BYTES, SCRIPT).is_err());
        }
    }
}

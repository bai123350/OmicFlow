//! Explicit, offline package observations. A snapshot predates a launch and
//! must never be promoted to the worker's measured environment lock.
use super::{
    catalog::{self, db},
    records, transport, Dispatcher, ProjectStore, Recipe, Run, State,
};
use crate::storage::chat::ChatStore;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

fn hash(value: &Value) -> String {
    let mut value = value.clone();
    value.sort_all_objects();
    format!("{:x}", Sha256::digest(serde_json::to_vec(&value).unwrap()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    language: String,
    version: String,
    machine: String,
    system: String,
    packages: BTreeMap<String, String>,
}

fn validate(recipe: &Recipe, packet: &Value, rebuild: Option<&str>) -> Result<(), String> {
    let data = &packet["manifest"];
    let manifest: Manifest =
        serde_json::from_value(data.clone()).map_err(|_| "依赖信息不完整。")?;
    let python = recipe.script.to_ascii_lowercase().ends_with(".py");
    let valid = |s: &str| {
        !s.is_empty()
            && s.len() <= 160
            && s.as_bytes()[0].is_ascii_alphanumeric()
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_+.!~-".contains(&c))
    };
    if !packet
        .as_object()
        .is_some_and(|o| o.len() == 3 && o.contains_key("directory"))
        || packet["sha256"] != hash(data)
        || manifest.system != "Linux"
        || manifest.language != if python { "python" } else { "R" }
        || !valid(&manifest.version)
        || !valid(&manifest.machine)
        || manifest.packages.len() > 4096
        || (!python && !manifest.packages.contains_key("base"))
        || manifest
            .packages
            .iter()
            .any(|(name, value)| !valid(name) || !valid(value))
        || crate::models::contains_provider_key(&packet.to_string())
    {
        return Err("依赖清单不完整或 SHA-256 不符。".into());
    }
    if rebuild.is_some_and(|id| packet["sha256"] == id) {
        let base = format!("{}/.omicflow-runs/.environments/", recipe.root);
        let id = packet["directory"]
            .as_str()
            .and_then(|path| path.strip_prefix(&base))
            .ok_or("重建目录与登记项目不符。")?;
        records::check_id(id)?;
    } else if !packet["directory"].is_null() {
        return Err("依赖版本未匹配，无法确认重建目录。".into());
    }
    Ok(())
}

fn diff(before: &Value, after: &Value) -> Vec<Value> {
    let a = &before["manifest"];
    let b = &after["manifest"];
    let mut changes = Vec::new();
    for field in ["version", "machine", "system"] {
        if a[field] != b[field] {
            changes.push(
                json!({"name":format!("runtime.{field}"),"before":a[field],"after":b[field]}),
            );
        }
    }
    let keys = [a, b]
        .into_iter()
        .filter_map(|m| m["packages"].as_object())
        .flat_map(|o| o.keys())
        .collect::<BTreeSet<_>>();
    for key in keys {
        if a["packages"][key] != b["packages"][key] {
            changes
                .push(json!({"name":key,"before":a["packages"][key],"after":b["packages"][key]}));
        }
    }
    changes
}

pub(super) fn initialize(conn: &Connection) -> Result<(), String> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS desktop_experiment_packages(
        id INTEGER PRIMARY KEY AUTOINCREMENT, project TEXT NOT NULL, session_id INTEGER NOT NULL,
        recipe_hash TEXT NOT NULL, profile TEXT NOT NULL, saved INTEGER NOT NULL DEFAULT (unixepoch()));
        CREATE INDEX IF NOT EXISTS desktop_experiment_packages_scope
        ON desktop_experiment_packages(project,session_id,recipe_hash,id);
        CREATE TABLE IF NOT EXISTS desktop_experiment_package_runs(
        run_id TEXT PRIMARY KEY REFERENCES desktop_experiment_runs(run_id) ON DELETE CASCADE,
        profile_id INTEGER NOT NULL REFERENCES desktop_experiment_packages(id));
        CREATE TABLE IF NOT EXISTS desktop_experiment_package_events(
        id INTEGER PRIMARY KEY, profile_id INTEGER NOT NULL REFERENCES desktop_experiment_packages(id) ON DELETE CASCADE,
        action TEXT NOT NULL, observed TEXT NOT NULL, saved INTEGER NOT NULL DEFAULT (unixepoch()));").map_err(db)
}

fn fingerprint(recipe: &Recipe) -> String {
    format!("{:x}", Sha256::digest(serde_json::to_vec(recipe).unwrap()))
}

/// Pin the latest matching observation in the transaction that reserves a run.
/// A retry returns the original run and never rebinds its package versions.
pub(super) fn bind(conn: &Connection, run: &Run) -> Result<(), String> {
    if run.recipe.environment_lock.is_none() {
        conn.execute(
            "INSERT INTO desktop_experiment_package_runs(run_id,profile_id)
            SELECT ?1,id FROM desktop_experiment_packages
            WHERE project=?2 AND session_id=?3 AND recipe_hash=?4 ORDER BY id DESC LIMIT 1",
            params![
                run.run_id,
                run.project,
                run.session_id,
                fingerprint(&run.recipe)
            ],
        )
        .map_err(db)?;
    }
    Ok(())
}

#[derive(Clone)]
struct Target {
    project: String,
    session: i64,
    recipe: Recipe,
    run: Option<String>,
}

impl Target {
    fn new(
        project: String,
        session: i64,
        recipe: Recipe,
        run: Option<String>,
    ) -> Result<Self, String> {
        recipe.validate()?;
        if recipe.environment_lock.is_some() {
            return Err("标准库锁定运行不加载第三方包。".into());
        }
        Ok(Self {
            project,
            session,
            recipe,
            run,
        })
    }

    fn check(&self, conn: &Connection) -> Result<(), String> {
        records::check_active(conn, self.session)?;
        let matches = if let Some(id) = &self.run {
            records::check_id(id)?;
            let run = records::lookup(conn, &self.project, self.session, id)?
                .ok_or("未找到历史实验。")?;
            run.project == self.project
                && run.session_id == self.session
                && run.run_id == *id
                && run.recipe == self.recipe
        } else {
            catalog::lookup(conn, &self.project, &self.recipe.name)? == self.recipe
        };
        if !matches {
            return Err("实验记录已变更，请刷新后重试。".into());
        }
        Ok(())
    }

    fn capture(&self, conn: &Connection, profile: &Value) -> Result<(), String> {
        self.check(conn)?;
        if self.run.is_some() {
            return Err("历史运行不可补录依赖。".into());
        }
        validate(&self.recipe, profile, None)?;
        conn.execute(
            "INSERT INTO desktop_experiment_packages(project,session_id,recipe_hash,profile)
            VALUES(?1,?2,?3,?4)",
            params![
                self.project,
                self.session,
                fingerprint(&self.recipe),
                profile.to_string()
            ],
        )
        .map_err(db)?;
        Ok(())
    }

    fn read(&self, conn: &Connection) -> Result<Value, String> {
        self.check(conn)?;
        let saved:Option<(i64,i64,String)>=conn.query_row(
            "SELECT id,saved,profile FROM desktop_experiment_packages
             WHERE project=?1 AND session_id=?2 AND recipe_hash=?3 AND
             (?4 IS NULL OR id=(SELECT profile_id FROM desktop_experiment_package_runs WHERE run_id=?4))
             ORDER BY id DESC LIMIT 1",
            params![self.project,self.session,fingerprint(&self.recipe),self.run],
            |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(db)?;
        let Some((id, saved, raw)) = saved else {
            return Ok(Value::Null);
        };
        let profile: Value = serde_json::from_str(&raw).map_err(|_| "依赖快照无法读取。")?;
        validate(&self.recipe, &profile, None)?;
        let mut query = conn
            .prepare(
                "SELECT action,observed,saved FROM desktop_experiment_package_events
            WHERE profile_id=?1 ORDER BY id DESC LIMIT 10",
            )
            .map_err(db)?;
        let rows = query
            .query_map([id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
            .map_err(db)?;
        let mut events = Vec::new();
        for row in rows {
            let (action, text, time) = row.map_err(db)?;
            let observed: Value =
                serde_json::from_str(&text).map_err(|_| "依赖比对记录无法读取。")?;
            let rebuild = (action == "rebuild").then_some(profile["sha256"].as_str().unwrap());
            validate(&self.recipe, &observed, rebuild)?;
            events.push(json!({"action":action,"saved":time,"directory":observed["directory"],"sha256":observed["sha256"],"changes":diff(&profile,&observed)}));
        }
        Ok(json!({"id":id,"saved":saved,"profile":profile,"events":events}))
    }

    fn record(
        &self,
        conn: &Connection,
        id: i64,
        action: &str,
        observed: &Value,
    ) -> Result<(), String> {
        let snapshot = self.read(conn)?;
        if snapshot["id"] != id || !matches!(action, "compare" | "rebuild") {
            return Err("依赖快照已改变，请重新核对。".into());
        }
        let rebuild =
            (action == "rebuild").then_some(snapshot["profile"]["sha256"].as_str().unwrap());
        validate(&self.recipe, observed, rebuild)?;
        conn.execute("INSERT INTO desktop_experiment_package_events(profile_id,action,observed) VALUES(?1,?2,?3)",
            params![id,action,observed.to_string()]).map_err(db)?;
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    action: String,
    request_id: Option<String>,
    expected_recipe: Option<Recipe>,
    profile_id: Option<i64>,
    approved: Option<bool>,
}

#[tauri::command]
pub(crate) async fn experiment_packages(
    project_path: String,
    session_id: i64,
    request: Request,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
    routes: State<'_, Dispatcher>,
) -> Result<Value, String> {
    projects.registered_name(project_path.clone()).await?;
    store.verify_session(Some(session_id)).await?;
    let recipe = match (&request.request_id, request.expected_recipe) {
        (Some(id), None) => {
            records::get(&store, &project_path, session_id, id)
                .await?
                .recipe
        }
        (None, Some(recipe)) => recipe,
        _ => return Err("请指定唯一的实验配方或历史运行。".into()),
    };
    let target = Target::new(project_path, session_id, recipe, request.request_id)?;
    let local = target.clone();
    let snapshot = store
        .run(move |conn| {
            records::initialize(&conn)?;
            local.read(&conn)
        })
        .await?;
    let action = request.action;
    let recipe = &target.recipe;
    let mut payload = json!({"root":recipe.root,"script":recipe.script});
    match action.as_str() {
        "load" => return Ok(snapshot),
        "capture" if target.run.is_none() => {}
        "compare" | "rebuild"
            if request.profile_id.is_some() && snapshot["id"].as_i64() == request.profile_id =>
        {
            if action == "rebuild" {
                if request.approved != Some(true) {
                    return Err("请确认离线重建新环境。".into());
                }
                payload["sha256"] = snapshot["profile"]["sha256"].clone();
            }
        }
        _ => return Err("未找到对应的依赖快照，请刷新后核对。".into()),
    }
    let mut path = super::helper(&routes, &recipe.host)?;
    path.truncate(path.len() - "kagent_experiment.py".len());
    path.push_str("kagent_packages.py");
    let command = if action == "rebuild" {
        "rebuild"
    } else {
        "capture"
    };
    let reply = transport::call(&recipe.host, &path, command, payload).await?;
    store
        .run(move |mut conn| {
            let tx = conn.transaction().map_err(db)?;
            if action == "capture" {
                target.capture(&tx, &reply)?;
            } else {
                target.record(
                    &tx,
                    request.profile_id.ok_or("缺少快照编号。")?,
                    &action,
                    &reply,
                )?;
            }
            let result = target.read(&tx)?;
            tx.commit().map_err(db)?;
            Ok(result)
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(name: &str, version: &str) -> Value {
        let manifest = json!({"language":"python","version":"3.11.1","machine":"x86_64",
            "system":"Linux","packages":{name:version}});
        json!({"sha256":hash(&manifest),"manifest":manifest,"directory":null})
    }

    fn recipe() -> Recipe {
        serde_json::from_value(json!({"name":"score","host":"lab","root":"/lab",
            "script":"score.py","script_sha256":"a".repeat(64),"inputs":{"pilot":"input.csv"},
            "parameters":{},"max_seconds":30}))
        .unwrap()
    }

    #[test]
    fn digest_language_and_output_path_are_bound() {
        let recipe = recipe();
        let mut packet = sample("foo", "1.2");
        assert!(validate(&recipe, &packet, None).is_ok());
        assert!(validate(&recipe, &sample("bad\nname", "1"), None).is_err());
        packet["manifest"]["version"] = "3.12".into();
        assert!(validate(&recipe, &packet, None).is_err());
        let mut other = recipe.clone();
        other.script = "score.R".into();
        assert!(validate(&other, &sample("foo", "1.2"), None).is_err());
        let mut created = sample("foo", "1.2");
        created["directory"] = "/tmp/other".into();
        assert!(validate(&recipe, &created, Some(created["sha256"].as_str().unwrap())).is_err());
        created["directory"] =
            format!("/lab/.omicflow-runs/.environments/{}", uuid::Uuid::new_v4()).into();
        assert!(validate(&recipe, &created, Some(created["sha256"].as_str().unwrap())).is_ok());
        assert!(validate(&recipe, &created, Some(&"d".repeat(64))).is_err());
        let changes = diff(&sample("foo", "1.2"), &sample("bar", "2"));
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0]["name"], "bar");
        assert_eq!(changes[1]["after"], Value::Null);
    }

    #[tokio::test]
    async fn binds_only_prior_snapshots_to_the_exact_project_session_and_recipe() {
        let temp = tempfile::tempdir().unwrap();
        let store = ChatStore::new(temp.path().into());
        let form = recipe();
        catalog::save_recipe(&store, "A", form.clone())
            .await
            .unwrap();
        let run = |id: &'static str| {
            let store = &store;
            let form = &form;
            async move {
                records::reserve(
                    store,
                    "A",
                    1,
                    id,
                    &form.name,
                    "pilot",
                    &BTreeMap::new(),
                    10,
                    "remote/kagent_tmux.py",
                    None,
                    None,
                    form,
                )
                .await
                .unwrap()
            }
        };
        let old = run("40fb2867-ac24-4127-879b-ec31f17d69fe").await;
        let key = Target::new("A".into(), 1, form.clone(), None).unwrap();
        let first = key.clone();
        store
            .run(move |conn| {
                first.capture(&conn, &sample("foo", "1.2"))?;
                let historical = Target::new("A".into(), 1, old.recipe, Some(old.run_id))?;
                assert_eq!(historical.read(&conn)?, Value::Null);
                Ok(())
            })
            .await
            .unwrap();
        let saved = run("404fc848-5a17-46a4-833e-dead046fbba4").await;
        store
            .run(move |conn| {
                key.capture(&conn, &sample("foo", "2.0"))?;
                let historical =
                    Target::new("A".into(), 1, saved.recipe, Some(saved.run_id.clone()))?;
                let state = historical.read(&conn)?;
                assert_eq!(state["profile"], sample("foo", "1.2"));
                assert_eq!(key.read(&conn)?["profile"], sample("foo", "2.0"));
                historical.record(
                    &conn,
                    state["id"].as_i64().unwrap(),
                    "compare",
                    &sample("foo", "2.0"),
                )?;
                assert_eq!(
                    historical.read(&conn)?["events"][0]["changes"][0]["after"],
                    "2.0"
                );
                assert!(key
                    .record(
                        &conn,
                        state["id"].as_i64().unwrap(),
                        "compare",
                        &sample("foo", "2.0")
                    )
                    .is_err());
                for (project, session) in [("B", 1), ("A", 2)] {
                    let wrong = Target::new(
                        project.into(),
                        session,
                        form.clone(),
                        Some(saved.run_id.clone()),
                    )?;
                    assert!(wrong.read(&conn).is_err());
                }
                Ok(())
            })
            .await
            .unwrap();
    }
}

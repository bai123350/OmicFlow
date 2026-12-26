//! Imported packages contain data only. Project activation never modifies project files.
mod archive;
mod scopes;
#[cfg(test)]
mod tests;

use crate::research::custom_mcp::imports::Declaration;
use crate::{models::CredentialSnapshot, projects::ProjectStore, storage::chat::ChatStore};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use scopes::Scope;
use serde::{Deserialize, Serialize};
use tauri::State;

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS skill_packages (
    key TEXT PRIMARY KEY, digest TEXT NOT NULL, body TEXT NOT NULL
); CREATE TABLE IF NOT EXISTS project_skill_packages (
    project TEXT NOT NULL, package TEXT NOT NULL, PRIMARY KEY(project,package)
); CREATE TABLE IF NOT EXISTS project_skill_copies (
    project TEXT NOT NULL, package TEXT NOT NULL, digest TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY(project,package)
); CREATE TABLE IF NOT EXISTS global_skill_defaults (
    package TEXT PRIMARY KEY, enabled INTEGER NOT NULL
); CREATE TABLE IF NOT EXISTS skill_project_overrides (
    project TEXT NOT NULL, package TEXT NOT NULL, enabled INTEGER NOT NULL, PRIMARY KEY(project,package)
)";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Skill {
    name: String,
    description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    body: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Package {
    key: String,
    kind: String,
    title: String,
    description: String,
    version: String,
    source: String,
    sha256: String,
    skills: Vec<Skill>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    declarations: Vec<Declaration>,
}
#[derive(Serialize)]
pub(crate) struct Row {
    #[serde(flatten)]
    package: Package,
    enabled: bool,
    blocked: bool,
    scope: Scope,
    preferred: bool,
    global_enabled: bool,
    project_override: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shadowed_by: Option<String>,
}
#[derive(Serialize)]
pub(crate) struct Preview {
    package: Package,
    previous_digest: Option<String>,
    previous_project_digest: Option<String>,
}

fn schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(SCHEMA).map_err(|e| e.to_string())
}

// Generated skills get exactly the same validation and opt-in policy as a
// standalone import. Never replace an existing project or shared package.
pub(crate) fn workflow_package(
    tx: &rusqlite::Transaction<'_>,
    project: &str,
    markdown: &str,
    approved: Option<&str>,
) -> Result<String, String> {
    let package = archive::parse("SKILL.md", markdown.as_bytes())?;
    schema(tx)?;
    if digest(tx, &package.key)?.is_some()
        || scopes::project_digest(tx, Some(project), &package.key)?.is_some()
    {
        return Err("已存在同名技能。请先在技能设置中核对并移除旧版。".into());
    }
    if let Some(expected) = approved {
        if package.sha256 != expected {
            return Err("技能内容已变化，请重新预览。".into());
        }
        scopes::install_project(tx, &package, project, None)?;
    }
    Ok(package.sha256)
}
fn digest(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    conn.query_row(
        "SELECT digest FROM skill_packages WHERE key=?1",
        [key],
        |row| row.get(0),
    )
    .optional()
    .map_err(|e| e.to_string())
}
fn decode(body: &str) -> Result<Package, String> {
    serde_json::from_str(body).map_err(|_| "已保存的技能包格式无效。".into())
}
fn list(conn: &Connection, project: Option<&str>, active: bool) -> Result<Vec<Row>, String> {
    let records = scopes::copies(conn, project, None)?;
    if records.is_empty() {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    let credentials = CredentialSnapshot::read();
    for mut row in records {
        if active && (!row.enabled || !row.preferred) {
            continue;
        }
        let package = &mut row.package;
        // A credential might have been registered after the package was imported.
        let blocked = package.has_credentials(&credentials);
        if blocked {
            if active {
                continue;
            }
            package.key = format!("sha256:{}", package.sha256);
            package.title = "含已登记凭据的技能包".into();
            package.description = "已停止向研究助手提供此包。可卸载后导入移除凭据的版本。".into();
            package.version.clear();
            package.source.clear();
            package.skills.clear();
            package.declarations.clear();
        }
        for skill in &mut package.skills {
            skill.body.clear();
        }
        row.blocked = blocked;
        entries.push(row);
    }
    Ok(entries)
}
impl Package {
    fn has_credentials(&self, snapshot: &CredentialSnapshot) -> bool {
        [
            &self.key,
            &self.title,
            &self.version,
            &self.source,
            &self.description,
        ]
        .into_iter()
        .any(|value| snapshot.contains_key(value))
            || self
                .declarations
                .iter()
                .any(|d| d.contains_secret(snapshot))
            || self.skills.iter().any(|s| {
                [&s.name, &s.description, &s.body]
                    .iter()
                    .any(|field| snapshot.contains_key(field))
            })
    }
}

pub(crate) fn plugin_declarations(
    conn: &Connection,
    key: &str,
    keys: &CredentialSnapshot,
) -> Result<(String, Vec<Declaration>), String> {
    schema(conn)?;
    if !key.starts_with("plugin:") {
        return Err("请选择已安装的插件。".into());
    }
    let body: String = conn
        .query_row("SELECT body FROM skill_packages WHERE key=?1", [key], |r| {
            r.get(0)
        })
        .optional()
        .map_err(|e| e.to_string())?
        .ok_or("插件已卸载，请重新选择。")?;
    let p = decode(&body)?;
    if p.has_credentials(keys) {
        return Err("插件含已登记的凭据，请先核对来源。".into());
    }
    Ok((p.sha256, p.declarations))
}

#[cfg(test)]
fn install(conn: &mut Connection, package: &Package, previous: Option<&str>) -> Result<(), String> {
    scopes::install(conn, package, Scope::Library, None, previous)
}
fn write_shared(
    conn: &Connection,
    package: &Package,
    previous: Option<&str>,
) -> Result<(), String> {
    if digest(conn, &package.key)?.as_deref() != previous {
        return Err("技能包已更改，请重新预览后安装。".into());
    }
    let body = serde_json::to_string(package).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO skill_packages(key,digest,body) VALUES(?1,?2,?3)
        ON CONFLICT(key) DO UPDATE SET digest=excluded.digest, body=excluded.body",
        params![package.key, package.sha256, body],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn activate(
    conn: &mut Connection,
    key: &str,
    expected: &str,
    project: &str,
    enabled: bool,
) -> Result<(), String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    schema(&tx)?;
    if digest(&tx, key)?.as_deref() != Some(expected) {
        return Err("技能包已更改，请刷新后重新设置。".into());
    }
    let query = if enabled {
        "INSERT OR IGNORE INTO project_skill_packages(project,package) VALUES(?1,?2)"
    } else {
        "DELETE FROM project_skill_packages WHERE project=?1 AND package=?2"
    };
    tx.execute(query, params![project, key])
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

fn remove(conn: &mut Connection, key: &str, expected: &str) -> Result<(), String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    schema(&tx)?;
    let original_key: String = tx
        .query_row(
            "DELETE FROM skill_packages WHERE digest=?2 AND (key=?1 OR ?1='sha256:' || digest) RETURNING key",
            params![key, expected],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .ok_or("技能包已更改或移除，请刷新后重试。")?;
    tx.execute(
        "DELETE FROM project_skill_packages WHERE package=?1",
        [&original_key],
    )
    .map_err(|e| e.to_string())?;
    tx.execute(
        "DELETE FROM global_skill_defaults WHERE package=?1",
        [&original_key],
    )
    .map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM skill_project_overrides WHERE package=?1 AND NOT EXISTS (SELECT 1 FROM project_skill_copies c WHERE c.project=skill_project_overrides.project AND c.package=?1)", [&original_key]).map_err(|e|e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn list_skill_packages(
    store: State<'_, ChatStore>,
    project_path: Option<String>,
) -> Result<Vec<Row>, String> {
    scoped_rows(&store, project_path.as_deref(), false).await
}
async fn scoped_rows(
    store: &ChatStore,
    project: Option<&str>,
    active: bool,
) -> Result<Vec<Row>, String> {
    let path = project.map(str::to_owned);
    let mut rows = store
        .run(move |conn| list(&conn, path.as_deref(), active))
        .await?;
    if rows
        .iter()
        .any(|row| row.package.kind == "skill" && !row.blocked)
    {
        let reserved = scopes::reserved(store, project).await?;
        for row in rows
            .iter_mut()
            .filter(|row| row.package.kind == "skill" && !row.blocked)
        {
            if let Some(source) = reserved.get(&row.package.title) {
                row.shadowed_by = Some(source.clone());
                row.preferred = false;
            }
        }
    }
    Ok(rows)
}
#[tauri::command]
pub(crate) async fn preview_skill_package(
    store: State<'_, ChatStore>,
    source: String,
    bytes: Vec<u8>,
    project_path: Option<String>,
) -> Result<Preview, String> {
    store
        .run(move |conn| {
            let package = archive::parse(&source, &bytes)?;
            schema(&conn)?;
            Ok(Preview {
                previous_digest: digest(&conn, &package.key)?,
                previous_project_digest: scopes::project_digest(
                    &conn,
                    project_path.as_deref(),
                    &package.key,
                )?,
                package,
            })
        })
        .await
}
#[tauri::command]
pub(crate) async fn install_skill_package(
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
    source: String,
    bytes: Vec<u8>,
    expected_digest: String,
    previous_digest: Option<String>,
    scope: Option<Scope>,
    project_path: Option<String>,
) -> Result<(), String> {
    let scope = scope.unwrap_or(Scope::Library);
    if scope == Scope::Project {
        projects
            .registered_name(scopes::path(project_path.as_deref())?.to_owned())
            .await?;
    }
    store
        .run(move |mut conn| {
            let package = archive::parse(&source, &bytes)?;
            if package.sha256 != expected_digest {
                return Err("来源文件与刚才的预览不一致。".into());
            }
            scopes::install(
                &mut conn,
                &package,
                scope,
                project_path.as_deref(),
                previous_digest.as_deref(),
            )
        })
        .await
}
#[tauri::command]
pub(crate) async fn set_skill_package_enabled(
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
    key: String,
    expected_digest: String,
    project_path: Option<String>,
    enabled: Option<bool>,
    scope: Option<Scope>,
) -> Result<(), String> {
    let scope = scope.unwrap_or(Scope::Project);
    if scope == Scope::Project {
        projects
            .registered_name(scopes::path(project_path.as_deref())?.to_owned())
            .await?;
    }
    store
        .run(move |mut conn| {
            if key.starts_with("plugin:") && scope == Scope::Project {
                return activate(
                    &mut conn,
                    &key,
                    &expected_digest,
                    scopes::path(project_path.as_deref())?,
                    enabled.ok_or("请选择插件启用状态。")?,
                );
            }
            scopes::configure(
                &mut conn,
                &key,
                &expected_digest,
                scope,
                project_path.as_deref(),
                enabled,
            )
        })
        .await
}
#[tauri::command]
pub(crate) async fn remove_skill_package(
    store: State<'_, ChatStore>,
    key: String,
    expected_digest: String,
    scope: Option<Scope>,
    project_path: Option<String>,
) -> Result<(), String> {
    store
        .run(move |mut conn| {
            if scope == Some(Scope::Project) {
                scopes::remove_local(
                    &mut conn,
                    scopes::path(project_path.as_deref())?,
                    &key,
                    &expected_digest,
                )
            } else {
                remove(&mut conn, &key, &expected_digest)
            }
        })
        .await
}

#[tauri::command]
pub(crate) async fn promote_skill_package(
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
    project_path: String,
    key: String,
    expected_digest: String,
) -> Result<(), String> {
    projects.registered_name(project_path.clone()).await?;
    store
        .run(move |mut conn| scopes::promote(&mut conn, &project_path, &key, &expected_digest))
        .await
}

#[derive(Debug, Clone)]
pub(crate) struct ActiveSkill {
    pub name: String,
    pub description: String,
    package: String,
    skill: String,
    digest: String,
    scope: Scope,
    project: String,
}

pub(crate) async fn active(
    store: &ChatStore,
    project: Option<&str>,
) -> Result<Vec<ActiveSkill>, String> {
    let Some(project) = project.map(str::to_owned) else {
        return Ok(Vec::new());
    };
    let mut items = Vec::new();
    for row in scoped_rows(store, Some(&project), true)
        .await?
        .into_iter()
        .filter(|r| r.preferred)
    {
        let package = row.package;
        for s in package.skills {
            items.push(ActiveSkill {
                name: format!("installed:{}:{}", package.key, s.name),
                description: s.description,
                package: package.key.clone(),
                skill: s.name,
                digest: package.sha256.clone(),
                scope: row.scope,
                project: project.clone(),
            });
        }
    }
    Ok(items)
}

pub(crate) async fn instructions(
    store: &ChatStore,
    project: Option<&str>,
    selected: &ActiveSkill,
) -> Result<(String, String), String> {
    let project = project.ok_or("请打开已启用此技能的项目。")?.to_owned();
    if project != selected.project {
        return Err("此技能选择属于其他项目。".into());
    }
    if selected.package.starts_with("skill:")
        && scopes::reserved(store, Some(&project))
            .await?
            .contains_key(&selected.skill)
    {
        return Err("同名技能的生效来源已更改，请重新发送。".into());
    }
    let selected = selected.clone();
    store
        .run(move |conn| {
            let package = scopes::copies(&conn, Some(&project), Some(&selected.package))?
                .into_iter()
                .find(|row| {
                    row.preferred
                        && row.enabled
                        && row.scope == selected.scope
                        && row.package.sha256 == selected.digest
                })
                .ok_or("此技能已更改、移除或在当前项目关闭。")?
                .package;
            if package.has_credentials(&CredentialSnapshot::read()) {
                return Err("技能包含已登记的凭据。".into());
            }
            let skill = package
                .skills
                .into_iter()
                .find(|s| s.name == selected.skill)
                .ok_or("技能已移除。")?;
            Ok((skill.name, skill.body))
        })
        .await
}

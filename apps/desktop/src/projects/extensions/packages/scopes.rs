use super::{decode, digest, schema, write_shared, Package, Row};
use crate::{
    models::CredentialSnapshot,
    projects::extensions,
    research::{extensions::ExtensionPreferences, paper_skills},
    storage::chat::ChatStore,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Scope {
    Library,
    Global,
    Project,
}

const STALE: &str = "该作用域中的技能已更改，请刷新后重试。";
pub(super) fn path(project: Option<&str>) -> Result<&str, String> {
    project
        .filter(|p| !p.is_empty())
        .ok_or_else(|| "请先打开要配置的项目。".into())
}
pub(super) fn project_digest(
    conn: &Connection,
    project: Option<&str>,
    key: &str,
) -> Result<Option<String>, String> {
    conn.query_row(
        "SELECT digest FROM project_skill_copies WHERE project=?1 AND package=?2",
        params![project, key],
        |r| r.get(0),
    )
    .optional()
    .map_err(|e| e.to_string())
}
pub(super) async fn reserved(
    store: &ChatStore,
    project: Option<&str>,
) -> Result<BTreeMap<String, String>, String> {
    let local = extensions::project_research_skills(project)
        .await
        .unwrap_or_default();
    let mut names: BTreeMap<_, _> = local
        .into_iter()
        .map(|s| {
            (
                s.name.clone(),
                format!(".agents/skills/{}/SKILL.md", s.name),
            )
        })
        .collect();
    let prefs = ExtensionPreferences::load(store).await?;
    for s in paper_skills::all().filter(|s| prefs.enabled(s.name)) {
        names.insert(s.name.into(), "内置技能".into());
    }
    Ok(names)
}

// A library package predates installation scopes and stays opt-in. A project
// copy takes precedence by name even if its effective setting is disabled.
pub(super) fn copies(
    conn: &Connection,
    project: Option<&str>,
    key: Option<&str>,
) -> Result<Vec<Row>, String> {
    schema(conn)?;
    let mut q=conn.prepare("WITH copies(package,body,local) AS (
        SELECT key,body,0 FROM skill_packages WHERE ?2 IS NULL OR key=?2
        UNION ALL SELECT package,body,1 FROM project_skill_copies WHERE project=?1 AND (?2 IS NULL OR package=?2)
    )
    SELECT c.body,c.local,g.enabled,
           COALESCE(o.enabled,CASE WHEN old.package IS NOT NULL THEN 1 END),
           (c.local=1 OR shadow.package IS NULL)
    FROM copies c LEFT JOIN global_skill_defaults g ON g.package=c.package
    LEFT JOIN skill_project_overrides o ON o.project=?1 AND o.package=c.package
    LEFT JOIN project_skill_packages old ON old.project=?1 AND old.package=c.package
    LEFT JOIN project_skill_copies shadow ON shadow.project=?1 AND shadow.package=c.package
    ORDER BY c.package,c.local DESC").map_err(|e|e.to_string())?;
    let mut rows = Vec::new();
    let data = q
        .query_map(params![project, key], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, bool>(1)?,
                r.get::<_, Option<bool>>(2)?,
                r.get::<_, Option<bool>>(3)?,
                r.get::<_, bool>(4)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in data {
        let (body, local, global, project_override, preferred) = row.map_err(|e| e.to_string())?;
        let scope = if local {
            Scope::Project
        } else if global.is_some() {
            Scope::Global
        } else {
            Scope::Library
        };
        rows.push(Row {
            package: decode(&body)?,
            scope,
            global_enabled: global.unwrap_or(false),
            project_override,
            enabled: project_override.or(global).unwrap_or(false),
            preferred,
            blocked: false,
            shadowed_by: (!preferred).then(|| "当前项目的技能副本".into()),
        });
    }
    Ok(rows)
}
fn store_default(conn: &Connection, key: &str, enabled: bool) -> Result<(), String> {
    conn.execute("INSERT INTO global_skill_defaults(package,enabled) VALUES(?1,?2) ON CONFLICT(package) DO UPDATE SET enabled=excluded.enabled",params![key,enabled])
        .map(|_|()).map_err(|e|e.to_string())
}
fn store_override(
    conn: &Connection,
    project: &str,
    key: &str,
    enabled: bool,
) -> Result<(), String> {
    conn.execute("INSERT INTO skill_project_overrides(project,package,enabled) VALUES(?1,?2,?3) ON CONFLICT(project,package) DO UPDATE SET enabled=excluded.enabled",params![project,key,enabled])
        .map(|_|()).map_err(|e|e.to_string())
}
pub(super) fn install_project(
    tx: &rusqlite::Transaction<'_>,
    p: &Package,
    project: &str,
    previous: Option<&str>,
) -> Result<(), String> {
    if project_digest(tx, Some(project), &p.key)?.as_deref() != previous {
        return Err(STALE.into());
    }
    let body = serde_json::to_string(p).map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO project_skill_copies(project,package,digest,body) VALUES(?1,?2,?3,?4)
         ON CONFLICT(project,package) DO UPDATE SET digest=excluded.digest,body=excluded.body",
        params![project, p.key, p.sha256, body],
    )
    .map_err(|e| e.to_string())?;
    if previous.is_none() {
        store_override(tx, project, &p.key, true)?;
    }
    Ok(())
}
pub(super) fn install(
    conn: &mut Connection,
    p: &Package,
    scope: Scope,
    project: Option<&str>,
    previous: Option<&str>,
) -> Result<(), String> {
    if scope != Scope::Library && p.kind != "skill" {
        return Err("插件请从插件设置安装并按项目管理。".into());
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    schema(&tx)?;
    match scope {
        Scope::Project => install_project(&tx, p, path(project)?, previous)?,
        Scope::Library | Scope::Global => {
            write_shared(&tx, p, previous)?;
            if scope == Scope::Global {
                tx.execute(
                    "INSERT OR IGNORE INTO global_skill_defaults(package,enabled) VALUES(?1,1)",
                    [&p.key],
                )
                .map_err(|e| e.to_string())?;
            }
        }
    }
    tx.commit().map_err(|e| e.to_string())
}
pub(super) fn configure(
    conn: &mut Connection,
    key: &str,
    expected: &str,
    scope: Scope,
    project: Option<&str>,
    enabled: Option<bool>,
) -> Result<(), String> {
    if !key.starts_with("skill:") {
        return Err("请在插件设置管理此项。".into());
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    schema(&tx)?;
    match scope {
        Scope::Global => {
            if digest(&tx, key)?.as_deref() != Some(expected) {
                return Err(STALE.into());
            }
            store_default(&tx, key, enabled.ok_or("请选择所有项目的默认状态。")?)?;
        }
        Scope::Project => {
            let project = path(project)?;
            let policy = copies(&tx, Some(project), Some(key))?
                .into_iter()
                .find(|r| r.preferred)
                .ok_or(STALE)?;
            if policy.package.sha256 != expected {
                return Err(STALE.into());
            }
            match enabled {
                Some(value) => store_override(&tx, project, key, value)?,
                None => {
                    tx.execute(
                        "DELETE FROM skill_project_overrides WHERE project=?1 AND package=?2",
                        params![project, key],
                    )
                    .map_err(|e| e.to_string())?;
                    tx.execute(
                        "DELETE FROM project_skill_packages WHERE project=?1 AND package=?2",
                        params![project, key],
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
        }
        Scope::Library => return Err("请选择当前项目或所有项目。".into()),
    }
    tx.commit().map_err(|e| e.to_string())
}
pub(super) fn remove_local(
    conn: &mut Connection,
    project: &str,
    key: &str,
    expected: &str,
) -> Result<(), String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    schema(&tx)?;
    let original:String=tx.query_row("DELETE FROM project_skill_copies WHERE project=?1 AND digest=?2 AND (package=?3 OR ?3='sha256:' || digest) RETURNING package",
        params![project,expected,key],|r|r.get(0)).optional().map_err(|e|e.to_string())?.ok_or(STALE)?;
    tx.execute(
        "DELETE FROM skill_project_overrides WHERE project=?1 AND package=?2",
        params![project, original],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}
pub(super) fn promote(
    conn: &mut Connection,
    project: &str,
    key: &str,
    expected: &str,
) -> Result<(), String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let source = copies(&tx, Some(project), Some(key))?
        .into_iter()
        .find(|r| r.scope == Scope::Project && r.package.sha256 == expected)
        .ok_or(STALE)?
        .package;
    if source.kind != "skill" || source.has_credentials(&CredentialSnapshot::read()) {
        return Err("无法提升此技能。".into());
    }
    match digest(&tx, key)? {
        Some(existing) if existing != expected => {
            return Err("本机已有内容不同的同名技能，已保留原副本。".into())
        }
        Some(_) => {}
        None => write_shared(&tx, &source, None)?,
    };
    tx.execute(
        "INSERT OR IGNORE INTO global_skill_defaults(package,enabled) VALUES(?1,1)",
        [key],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

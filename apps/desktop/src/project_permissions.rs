//! User-configured restrictions on existing desktop execution paths.
use crate::{projects::ProjectStore, storage::chat::ChatStore};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::future::Future;
use tauri::State;

const TABLE: &str = "CREATE TABLE IF NOT EXISTS desktop_capability_settings(
    project TEXT PRIMARY KEY, revision INTEGER NOT NULL, rules TEXT NOT NULL)";

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rules {
    model: Option<bool>,
    acp: Option<bool>,
    powershell: Option<bool>,
    hooks: Option<bool>,
}

#[derive(Clone, Copy, Serialize)]
struct Effective {
    model: bool,
    acp: bool,
    powershell: bool,
    hooks: bool,
}

impl Default for Effective {
    fn default() -> Self {
        Self {
            model: true,
            acp: true,
            powershell: true,
            hooks: true,
        }
    }
}

impl Rules {
    fn apply(self, defaults: Effective) -> Effective {
        Effective {
            model: self.model.unwrap_or(defaults.model),
            acp: self.acp.unwrap_or(defaults.acp),
            powershell: self.powershell.unwrap_or(defaults.powershell),
            hooks: self.hooks.unwrap_or(defaults.hooks),
        }
    }
}

#[derive(Serialize)]
pub(crate) struct View {
    revision: i64,
    rules: Rules,
    defaults: Effective,
    effective: Effective,
}

#[derive(Clone, Copy)]
pub(crate) enum Capability {
    Model,
    Acp,
    PowerShell,
    Hooks,
}

fn read(conn: &Connection, project: &str) -> Result<(i64, Rules), String> {
    let row: Option<(i64, String)> = conn
        .query_row(
            "SELECT revision,rules FROM desktop_capability_settings WHERE project=?1",
            [project],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|_| "读取执行权限失败。")?;
    match row {
        Some((revision, value)) => Ok((
            revision,
            serde_json::from_str(&value).map_err(|_| "已保存的执行权限格式无效。")?,
        )),
        None => Ok((0, Rules::default())),
    }
}

fn view(conn: &Connection, project: &str) -> Result<View, String> {
    let (revision, rules) = read(conn, project)?;
    let defaults = if project.is_empty() {
        Effective::default()
    } else {
        read(conn, "")?.1.apply(Effective::default())
    };
    Ok(View {
        revision,
        rules,
        defaults,
        effective: rules.apply(defaults),
    })
}

pub(crate) fn project_key(path: String) -> String {
    #[cfg(windows)]
    let is_local = kagent_core::agent::research::valid_local_research_path(&path);
    #[cfg(not(windows))]
    let is_local = std::path::Path::new(&path).is_absolute();
    if is_local {
        if let Ok(canonical) = std::fs::canonicalize(&path) {
            if let Some(name) = canonical.to_str() {
                #[cfg(windows)]
                let name = name.strip_prefix(r"\\?\").unwrap_or(name);
                return name.to_owned();
            }
        }
    }
    path
}

async fn settings(
    store: &ChatStore,
    project: Option<&str>,
    update: Option<(i64, Rules)>,
) -> Result<View, String> {
    let project = project.unwrap_or_default().to_owned();
    store.run(move |mut conn| {
        let project = project_key(project);
        let behavior=if update.is_some() {TransactionBehavior::Immediate} else {TransactionBehavior::Deferred};
        let tx = conn.transaction_with_behavior(behavior).map_err(|_| "无法打开权限数据库。")?;
        tx.execute_batch(TABLE).map_err(|_| "无法读取权限设置。")?;
        if let Some((expected,rules))=update {
            let (revision,old)=read(&tx,&project)?;
            if expected!=revision {return Err("权限已被其他窗口更新，请重新读取再保存。".into());}
            if old!=rules {
                tx.execute("INSERT INTO desktop_capability_settings(project,revision,rules) VALUES(?1,?2,?3)
                    ON CONFLICT(project) DO UPDATE SET revision=excluded.revision,rules=excluded.rules",
                    params![project,revision+1,serde_json::to_string(&rules).map_err(|_| "权限格式无效。")?])
                    .map_err(|_| "无法保存权限设置。")?;
            }
        }
        let result=view(&tx,&project)?;
        tx.commit().map_err(|_| "读取或保存权限失败。")?;
        Ok(result)
    }).await
}

pub(crate) async fn ensure(
    store: &ChatStore,
    project: Option<&str>,
    capability: Capability,
) -> Result<(), String> {
    let policy = settings(store, project, None).await?.effective;
    let (allowed, name) = match capability {
        Capability::Model => (policy.model, "对话模型请求"),
        Capability::Acp => (policy.acp, "调用外部 ACP Agent"),
        Capability::PowerShell => (policy.powershell, "项目终端的 PowerShell 操作"),
        Capability::Hooks => (policy.hooks, "执行本机命令钩子"),
    };
    if allowed {
        Ok(())
    } else {
        Err(format!("执行权限已阻止{name}。请在设置的「权限」中检查。"))
    }
}

tokio::task_local! {static SCOPE: (ChatStore,Option<String>);}

pub(crate) async fn scope<F: Future>(
    store: &ChatStore,
    project: Option<&str>,
    work: F,
) -> F::Output {
    SCOPE
        .scope((store.clone(), project.map(str::to_owned)), work)
        .await
}

pub(crate) async fn ensure_scoped_model() -> Result<(), String> {
    if let Ok((store, project)) = SCOPE.try_with(Clone::clone) {
        ensure(&store, project.as_deref(), Capability::Model).await?;
    }
    Ok(())
}

async fn validate_scope(project: &Option<String>, projects: &ProjectStore) -> Result<(), String> {
    if let Some(path) = project {
        projects.registered_name(path.clone()).await?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn get_project_permissions(
    project_path: Option<String>,
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
) -> Result<View, String> {
    validate_scope(&project_path, &projects).await?;
    settings(&store, project_path.as_deref(), None).await
}

#[tauri::command]
pub(crate) async fn save_project_permissions(
    project_path: Option<String>,
    revision: i64,
    rules: Rules,
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
) -> Result<View, String> {
    validate_scope(&project_path, &projects).await?;
    settings(&store, project_path.as_deref(), Some((revision, rules))).await
}

#[cfg(test)]
mod tests;

//! Desktop-configured observers at the submission and final-receipt boundaries.
mod process;
mod runtime;
#[cfg(test)]
mod tests;
pub(crate) use runtime::TurnHooks;

use crate::{models::CredentialSnapshot, projects::ProjectStore, storage::chat::ChatStore};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, io::Read, path::Path};
use tauri::State;

const SCHEMA: &str="CREATE TABLE IF NOT EXISTS desktop_hook_settings(id INTEGER PRIMARY KEY, revision INTEGER NOT NULL, config TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS desktop_hook_trust(project TEXT PRIMARY KEY, digest TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS desktop_hook_events(id INTEGER PRIMARY KEY, project TEXT NOT NULL, session INTEGER NOT NULL,
        request TEXT NOT NULL, event TEXT NOT NULL, state TEXT NOT NULL, note TEXT NOT NULL DEFAULT '', created INTEGER NOT NULL DEFAULT(unixepoch()),
        UNIQUE(project,session,request,event));";
const FILE: &str = ".kagent/hooks.json";
const MAX_HOOKS: usize = 4;

fn db(error: rusqlite::Error) -> String {
    format!("无法访问钩子设置：{error}")
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
enum Event {
    UserPromptSubmit,
    Stop,
}
impl Event {
    fn label(self) -> &'static str {
        match self {
            Self::UserPromptSubmit => "UserPromptSubmit",
            Self::Stop => "Stop",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct CommandHook {
    name: String,
    event: Event,
    executable: String,
    #[serde(default)]
    args: Vec<String>,
    timeout: u8,
    enabled: bool,
}
impl CommandHook {
    fn validate(&self, keys: &CredentialSnapshot) -> Result<(), String> {
        if self.name.trim() != self.name
            || self.name.is_empty()
            || self.name.len() > 100
            || self.name.chars().any(char::is_control)
            || self.executable.len() > 2048
            || self.executable.chars().any(char::is_control)
            || !(1..=10).contains(&self.timeout)
            || self.args.len() > 32
            || self.args.iter().map(String::len).sum::<usize>() > 4096
            || self.args.iter().any(|a| a.chars().any(char::is_control))
        {
            return Err("请核对钩子名称、参数和 1 至 10 秒的超时。".into());
        }
        if [&self.name, &self.executable]
            .into_iter()
            .chain(&self.args)
            .any(|v| keys.contains_key(v))
        {
            return Err("请从钩子配置移除已登记的凭据。".into());
        }
        let p = Path::new(&self.executable);
        if !p.is_absolute() {
            return Err("请输入本机可执行文件的绝对路径。".into());
        }
        #[cfg(windows)]
        if !kagent_core::agent::research::valid_local_research_path(&self.executable)
            || !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe"))
        {
            return Err("Windows 钩子需要本机 .exe 的绝对路径。".into());
        }
        let m = std::fs::symlink_metadata(p).map_err(|_| "找不到指定的钩子可执行文件。")?;
        if !m.is_file() {
            return Err("请选择普通可执行文件。".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if m.permissions().mode() & 0o111 == 0 {
                return Err("钩子文件没有执行权限。".into());
            }
        }
        Ok(())
    }
}

fn validate_hooks(hooks: &[CommandHook]) -> Result<(), String> {
    let keys = CredentialSnapshot::read();
    let mut seen = HashSet::new();
    if hooks.len() > MAX_HOOKS {
        return Err("每个来源最多保存四个可执行钩子。".into());
    }
    for h in hooks {
        h.validate(&keys)?;
        if !seen.insert((&h.name, h.event)) {
            return Err("同一事件的钩子名称需要唯一。".into());
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    summary: bool,
    min_failures: u8,
    failure_percent: u8,
    hooks: Vec<CommandHook>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            summary: false,
            min_failures: 2,
            failure_percent: 50,
            hooks: vec![],
        }
    }
}
impl Config {
    fn validate(&self) -> Result<(), String> {
        if !(1..=64).contains(&self.min_failures) || !(1..=100).contains(&self.failure_percent) {
            return Err("失败次数需为 1–64，比例需为 1–100%。".into());
        }
        validate_hooks(&self.hooks)
    }
}

#[derive(Serialize)]
struct Entry {
    event: String,
    state: String,
    note: String,
    created: i64,
    session: i64,
}
#[derive(Serialize)]
pub(crate) struct View {
    config: Config,
    revision: i64,
    trusted_digest: Option<String>,
    recent: Vec<Entry>,
}
#[derive(Serialize)]
pub(crate) struct Preview {
    digest: String,
    hooks: Vec<CommandHook>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    hooks: Vec<CommandHook>,
}

fn parse_file(project: &str) -> Result<Preview, String> {
    let file = crate::project_context::open_regular_project_file(&Path::new(project).join(FILE))?;
    if !file
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 32768)
    {
        return Err("项目钩子配置应是 32 KiB 以内的普通文件。".into());
    }
    let mut bytes = Vec::new();
    file.take(32769)
        .read_to_end(&mut bytes)
        .map_err(|_| "无法读取项目钩子配置。")?;
    if bytes.len() > 32768 {
        return Err("项目钩子配置超过 32 KiB。".into());
    }
    let manifest: Manifest =
        serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes))
            .map_err(|_| "项目钩子 JSON 格式无效。")?;
    validate_hooks(&manifest.hooks)?;
    Ok(Preview {
        digest: format!("{:x}", Sha256::digest(&bytes)),
        hooks: manifest.hooks,
    })
}

fn latest(conn: &Connection) -> Result<(i64, Config), String> {
    if let Some((revision, data)) = conn
        .query_row(
            "SELECT revision,config FROM desktop_hook_settings WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(db)?
    {
        Ok((
            revision,
            serde_json::from_str(&data).map_err(|_| "已保存的钩子格式无效。")?,
        ))
    } else {
        Ok((0, Config::default()))
    }
}
fn trust(conn: &Connection, project: &str) -> Result<Option<String>, String> {
    conn.query_row(
        "SELECT digest FROM desktop_hook_trust WHERE project=?1",
        [project],
        |r| r.get(0),
    )
    .optional()
    .map_err(db)
}

fn view(conn: &Connection, project: &str) -> Result<View, String> {
    let (revision, mut config) = latest(conn)?;
    let keys = CredentialSnapshot::read();
    for hook in &mut config.hooks {
        for field in [&mut hook.name, &mut hook.executable]
            .into_iter()
            .chain(hook.args.iter_mut())
        {
            if keys.contains_key(field) {
                *field = "（含凭据，已隐藏）".into();
            }
        }
    }
    let mut stmt = conn
        .prepare(
            "SELECT event,state,note,created,session FROM desktop_hook_events
        WHERE project=?1 AND note<>'' ORDER BY id DESC LIMIT 16",
        )
        .map_err(db)?;
    let rows = stmt
        .query_map([project], |r| {
            Ok(Entry {
                event: r.get(0)?,
                state: r.get(1)?,
                note: r.get(2)?,
                created: r.get(3)?,
                session: r.get(4)?,
            })
        })
        .map_err(db)?;
    let mut recent = rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db)?;
    for row in &mut recent {
        if keys.contains_key(&row.note) {
            row.note = "（含凭据，已隐藏）".into();
        }
    }
    Ok(View {
        revision,
        config,
        trusted_digest: trust(conn, project)?,
        recent,
    })
}

async fn checked(path: Option<String>, projects: &ProjectStore) -> Result<String, String> {
    if let Some(p) = path {
        projects.registered_name(p.clone()).await?;
        Ok(p)
    } else {
        Ok(String::new())
    }
}

#[tauri::command]
pub(crate) async fn get_hook_settings(
    project_path: Option<String>,
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
) -> Result<View, String> {
    let project = checked(project_path, &projects).await?;
    store
        .run(move |c| {
            c.execute_batch(SCHEMA).map_err(db)?;
            view(&c, &project)
        })
        .await
}
#[tauri::command]
pub(crate) async fn save_hook_settings(
    project_path: Option<String>,
    revision: i64,
    config: Config,
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
) -> Result<View, String> {
    let project = checked(project_path, &projects).await?;
    store.run(move |mut c| {
        config.validate()?;
        let tx=c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db)?;
        tx.execute_batch(SCHEMA).map_err(db)?;
        if latest(&tx)?.0!=revision{return Err("钩子设置已改变，请重新读取。".into());}
        tx.execute("INSERT INTO desktop_hook_settings(id,revision,config) VALUES(1,?1,?2) ON CONFLICT(id) DO UPDATE SET
            revision=excluded.revision,config=excluded.config",params![revision+1,serde_json::to_string(&config).map_err(|_|"保存钩子格式失败。")?]).map_err(db)?;
        let result=view(&tx,&project)?;tx.commit().map_err(db)?;Ok(result)
    }).await
}
#[tauri::command]
pub(crate) async fn preview_project_hooks(
    project_path: String,
    projects: State<'_, ProjectStore>,
) -> Result<Preview, String> {
    projects.registered_name(project_path.clone()).await?;
    tauri::async_runtime::spawn_blocking(move || parse_file(&project_path))
        .await
        .map_err(|_| "读取项目钩子失败。".to_string())?
}
#[tauri::command]
pub(crate) async fn trust_project_hooks(
    project_path: String,
    digest: Option<String>,
    previous: Option<String>,
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
) -> Result<View, String> {
    projects.registered_name(project_path.clone()).await?;
    store.run(move |mut c| {
        if let Some(d)=&digest {if parse_file(&project_path)?.digest!=*d{return Err("文件已变化，请重新预览后再信任。".into());}}
        let tx=c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db)?;
        tx.execute_batch(SCHEMA).map_err(db)?;
        if trust(&tx,&project_path)?!=previous{return Err("信任状态已改变，请重新读取。".into());}
        match digest {
            Some(d)=>tx.execute("INSERT INTO desktop_hook_trust(project,digest) VALUES(?1,?2) ON CONFLICT(project) DO UPDATE SET digest=excluded.digest",params![project_path,d]),
            None=>tx.execute("DELETE FROM desktop_hook_trust WHERE project=?1",[&project_path]),
        }.map_err(db)?;
        let result=view(&tx,&project_path)?;tx.commit().map_err(db)?;Ok(result)
    }).await
}

#[derive(Serialize)]
struct EventData {
    hook_event_name: Event,
    session_id: i64,
    status: &'static str,
    completed_tools: usize,
    failed_tools: usize,
    omitted_steps: usize,
}

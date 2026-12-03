use crate::storage::{chat::ChatStore, research_settings};
use rusqlite::TransactionBehavior;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::io::AsyncReadExt;

const SECTION: &str = "local_tool_paths";

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Tool {
    Python,
    Rscript,
    Uv,
    Node,
    Npm,
    Npx,
    Pixi,
    Sci,
}

impl Tool {
    const ALL: [Self; 8] = [
        Self::Python,
        Self::Rscript,
        Self::Uv,
        Self::Node,
        Self::Npm,
        Self::Npx,
        Self::Pixi,
        Self::Sci,
    ];

    fn names(self) -> &'static [&'static str] {
        match (cfg!(windows), self) {
            (true, Self::Python) => &["python.exe", "python3.exe"],
            (true, Self::Rscript) => &["Rscript.exe"],
            (true, Self::Uv) => &["uv.exe"],
            (true, Self::Node) => &["node.exe"],
            (true, Self::Npm) => &["npm.cmd", "npm.exe"],
            (true, Self::Npx) => &["npx.cmd", "npx.exe"],
            (true, Self::Pixi) => &["pixi.exe"],
            (true, Self::Sci) => &["sci.exe", "sci.cmd"],
            (false, Self::Python) => &["python3", "python"],
            (false, Self::Rscript) => &["Rscript"],
            (false, Self::Uv) => &["uv"],
            (false, Self::Node) => &["node"],
            (false, Self::Npm) => &["npm"],
            (false, Self::Npx) => &["npx"],
            (false, Self::Pixi) => &["pixi"],
            (false, Self::Sci) => &["sci"],
        }
    }

    fn accepts_script(self) -> bool {
        matches!(self, Self::Npm | Self::Npx | Self::Sci)
    }
}

fn usable(tool: Tool, path: &Path) -> bool {
    let Some(input) = path.to_str() else {
        return false;
    };
    if !path.is_absolute() || input.len() > 2048 || input.chars().any(char::is_control) {
        return false;
    }
    #[cfg(windows)]
    {
        if !kagent_core::agent::research::valid_local_research_path(input) {
            return false;
        }
        let ext = path.extension().and_then(|it| it.to_str()).unwrap_or("");
        if !(ext.eq_ignore_ascii_case("exe")
            || (tool.accepts_script() && ext.eq_ignore_ascii_case("cmd")))
        {
            return false;
        }
    }
    #[cfg(not(windows))]
    let _ = tool;
    let Ok(info) = path.metadata() else {
        return false;
    };
    if !info.is_file() || info.len() == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if info.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    true
}

fn detected(tool: Tool) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| tool.names().iter().map(move |name| dir.join(name)))
        .find(|path| usable(tool, path))
}

type Paths = BTreeMap<Tool, PathBuf>;

#[derive(Serialize)]
pub(crate) struct LocalTool {
    tool: Tool,
    detected: Option<PathBuf>,
    saved: Option<PathBuf>,
    available: bool,
}

fn status(tool: Tool, saved: Option<PathBuf>) -> LocalTool {
    let detected = detected(tool);
    let available = saved
        .as_ref()
        .or(detected.as_ref())
        .is_some_and(|path| usable(tool, path));
    LocalTool {
        tool,
        detected,
        saved,
        available,
    }
}

pub(crate) async fn resolve(store: &ChatStore, tool: Tool) -> Result<Option<PathBuf>, String> {
    store
        .run(move |conn| {
            let paths: Paths = research_settings::read(&conn, SECTION)?;
            match paths.get(&tool) {
                Some(path) if usable(tool, path) => Ok(Some(path.clone())),
                Some(_) => Err("保存的本机工具路径已不可用，请在设置中更新或恢复自动检测。".into()),
                None => Ok(detected(tool)),
            }
        })
        .await
}

#[tauri::command]
pub(crate) async fn list_local_tools(
    store: tauri::State<'_, ChatStore>,
) -> Result<Vec<LocalTool>, String> {
    store
        .run(|conn| {
            let mut paths: Paths = research_settings::read(&conn, SECTION)?;
            Ok(Tool::ALL
                .into_iter()
                .map(|tool| status(tool, paths.remove(&tool)))
                .collect())
        })
        .await
}

fn save(
    conn: &mut rusqlite::Connection,
    tool: Tool,
    path: Option<PathBuf>,
    previous: Option<PathBuf>,
) -> Result<LocalTool, String> {
    if let Some(path) = path.as_ref() {
        if !usable(tool, path) || crate::models::contains_provider_key(path.to_str().unwrap_or(""))
        {
            return Err("请填写本机已安装工具的完整可执行文件路径。".into());
        }
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let mut paths: Paths = research_settings::read(&tx, SECTION)?;
    if paths.get(&tool) != previous.as_ref() {
        return Err("此工具路径已更新，请重新检测后再保存。".into());
    }
    match &path {
        Some(path) => {
            paths.insert(tool, path.clone());
        }
        None => {
            paths.remove(&tool);
        }
    }
    research_settings::write(&tx, SECTION, &paths)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(status(tool, path))
}

#[tauri::command]
pub(crate) async fn save_local_tool_path(
    tool: Tool,
    path: Option<PathBuf>,
    previous: Option<PathBuf>,
    store: tauri::State<'_, ChatStore>,
) -> Result<LocalTool, String> {
    store
        .run(move |mut conn| save(&mut conn, tool, path, previous))
        .await
}

fn version_number(output: &[u8]) -> Option<String> {
    let first_line = std::str::from_utf8(output)
        .ok()?
        .lines()
        .find(|line| !line.trim().is_empty())?;
    for token in first_line.split_whitespace() {
        let token = token.strip_prefix('v').unwrap_or(token);
        let mut parts = token.split('.');
        let numeric =
            |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
        if token.len() <= 30
            && parts.next().is_some_and(numeric)
            && parts.next().is_some_and(numeric)
            && parts.clone().count() <= 2
            && parts.all(numeric)
        {
            return Some(token.to_owned());
        }
    }
    None
}

#[tauri::command]
pub(crate) async fn check_local_tool_version(
    tool: Tool,
    store: tauri::State<'_, ChatStore>,
) -> Result<String, String> {
    let path = resolve(&store, tool)
        .await?
        .ok_or("未检测到此工具，请先设置完整路径。")?;
    let mut command = crate::model_credentials::command_without_model_keys(&path);
    crate::network::load(&store)
        .await?
        .configure_code_process(&mut command);
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    let mut child = command
        .spawn()
        .map_err(|_| "无法启动此工具，请核对路径。")?;
    let mut out = child.stdout.take().ok_or("无法读取版本。")?.take(2048);
    let mut err = child.stderr.take().ok_or("无法读取版本。")?.take(2048);
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let (result, _, _) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::try_join!(
            child.wait(),
            out.read_to_end(&mut stdout),
            err.read_to_end(&mut stderr)
        )
    })
    .await
    .map_err(|_| "版本检测超时。")?
    .map_err(|_| "无法读取工具版本。")?;
    if !result.success() {
        return Err("此工具的版本检测失败。".into());
    }
    version_number(&stdout)
        .or_else(|| version_number(&stderr))
        .ok_or_else(|| "此工具没有返回可识别的版本号。".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_an_explicit_path_until_cleared_and_rejects_stale_edits() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("Fixture Runtime.exe");
        std::fs::write(&path, "a file that detection must never execute").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        let saved = save(&mut conn, Tool::Node, Some(path.clone()), None).unwrap();
        assert_eq!(saved.saved.as_ref(), Some(&path));
        assert!(saved.available);
        assert!(save(&mut conn, Tool::Node, None, None).is_err());
        assert!(save(
            &mut conn,
            Tool::Python,
            Some(PathBuf::from("python.exe")),
            None
        )
        .is_err());
        std::fs::remove_file(&path).unwrap();
        assert!(!status(Tool::Node, Some(path.clone())).available);
        assert!(save(&mut conn, Tool::Node, None, Some(path))
            .unwrap()
            .saved
            .is_none());
    }

    #[test]
    fn recognizes_common_version_outputs_without_returning_the_raw_message() {
        assert_eq!(
            version_number(b"Rscript (R) version 4.5.1 (2025-06-13)"),
            Some("4.5.1".into())
        );
        assert_eq!(version_number(b"v24.0.1"), Some("24.0.1".into()));
        assert_eq!(
            version_number(b"uv 0.9.1 (private path)"),
            Some("0.9.1".into())
        );
        assert_eq!(version_number(b"the command did not run"), None);
    }
}

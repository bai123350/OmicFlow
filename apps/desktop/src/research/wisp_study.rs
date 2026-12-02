//! A user-configured WispStudy process with a fixed, library-scoped tool set.
use super::mcp_stdio::Session;
use crate::{
    models::{catalog::ModelProvider, CredentialSnapshot},
    projects::extensions::wisp_study_library,
};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufRead, AsyncWrite, BufReader},
    process::Command,
};

#[cfg(test)]
mod tests;

const MAX_RESULTS: usize = 5;
const DEADLINE: Duration = Duration::from_secs(20);
const INVALID_REPLY: &str = "WispStudy MCP 返回了无效响应。";

fn study_command(executable: &Path) -> Command {
    let mut command = Command::new(executable);
    // The read-only extension uses its own settings and needs no desktop model credentials.
    for provider in ModelProvider::ALL {
        command.env_remove(provider.key_env());
    }
    command
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Mount {
    executable: PathBuf,
    library: String,
}

pub(crate) struct Evidence {
    pub id: String,
    pub title: String,
    pub text: Option<String>,
    pub page: Option<u32>,
}

impl Mount {
    pub(crate) fn for_project(project: Option<&str>) -> Result<Option<Self>, String> {
        let Some(configured) = std::env::var_os("OMICFLOW_WISP_STUDY").filter(|v| !v.is_empty())
        else {
            return Ok(None);
        };
        let Some(library) = wisp_study_library(project)? else {
            return Ok(None);
        };
        let executable = PathBuf::from(configured);
        #[cfg(windows)]
        if !executable
            .to_str()
            .is_some_and(|path| kagent_core::agent::research::valid_local_research_path(path))
            || !executable
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return Err("请将 OMICFLOW_WISP_STUDY 设置为本机 wisp.exe 的绝对路径。".into());
        }
        if !executable.is_absolute() || !executable.is_file() {
            return Err("请将 OMICFLOW_WISP_STUDY 设置为已安装 WispStudy CLI 的绝对路径。".into());
        }
        Ok(Some(Self {
            executable,
            library,
        }))
    }

    pub(crate) async fn search(&self, query: &str) -> Result<Vec<Evidence>, String> {
        let query = query.trim();
        if query.is_empty() || query.chars().count() > 500 || query.chars().any(char::is_control) {
            return Err("WispStudy 检索词应为 1–500 个字符的单行文本。".into());
        }
        if CredentialSnapshot::read().contains_key(query) {
            return Err("请移除 WispStudy 检索词中的凭据。".into());
        }
        let mut command = study_command(&self.executable);
        command
            .args(["mcp", "--read-only"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        let mut child = command
            .spawn()
            .map_err(|_| "无法启动已配置的 WispStudy MCP。")?;
        let stdin = child.stdin.take().ok_or("WispStudy MCP 缺少输入流。")?;
        let stdout = child.stdout.take().ok_or("WispStudy MCP 缺少输出流。")?;
        let result = tokio::time::timeout(
            DEADLINE,
            search_stream(BufReader::new(stdout), stdin, &self.library, query),
        )
        .await;
        let _ = tokio::time::timeout(Duration::from_secs(2), child.kill()).await;
        result.map_err(|_| "WispStudy MCP 检索超时，请缩短检索词或稍后重试。")?
    }
}

async fn search_stream(
    reader: impl AsyncBufRead + Unpin,
    writer: impl AsyncWrite + Unpin,
    library: &str,
    query: &str,
) -> Result<Vec<Evidence>, String> {
    let mut session = Session::new(reader, writer, "WispStudy MCP");
    session.initialize("wisp-study").await?;
    let catalog = session.request("tools/list", json!({})).await?;
    let tools = catalog["tools"].as_array().ok_or(INVALID_REPLY)?;
    let read_only = |name: &str| {
        tools
            .iter()
            .any(|tool| tool["name"] == name && tool["annotations"]["readOnlyHint"] == true)
    };
    let fulltext = read_only("search_fulltext");
    let papers = read_only("list_papers");
    if !read_only("list_libraries") || !(fulltext || papers) {
        return Err("WispStudy MCP 缺少所需的只读文献工具。".into());
    }
    let catalog = session.call("list_libraries", json!({}), false).await?;
    let libraries = catalog["libraries"].as_array().ok_or(INVALID_REPLY)?;
    // WispStudy also resolves library names. Verify the literal library ID before searching.
    if !libraries
        .iter()
        .any(|entry| entry["id"].as_str() == Some(library))
    {
        return Err("WispStudy 未找到项目绑定的文献库 ID。".into());
    }
    let args = json!({"library":library,"query":query,"limit":MAX_RESULTS});
    let credentials = CredentialSnapshot::read();
    if fulltext {
        let result = session.call("search_fulltext", args.clone(), false).await?;
        let evidence = parse_evidence(&result, true, &credentials)?;
        if !evidence.is_empty() || !papers {
            return Ok(evidence);
        }
    }
    let result = session.call("list_papers", args, false).await?;
    parse_evidence(&result, false, &credentials)
}

fn parse_evidence(
    result: &Value,
    fulltext: bool,
    credentials: &CredentialSnapshot,
) -> Result<Vec<Evidence>, String> {
    let (entries, id_field) = if fulltext {
        ("hits", "paperId")
    } else {
        ("papers", "id")
    };
    let rows = result[entries].as_array().ok_or(INVALID_REPLY)?;
    let mut seen = HashSet::new();
    let mut evidence = Vec::new();
    for row in rows.iter().take(MAX_RESULTS) {
        let id = row[id_field]
            .as_str()
            .filter(|value| {
                (1..=100).contains(&value.len())
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                    && !credentials.contains_key(value)
            })
            .ok_or(INVALID_REPLY)?;
        let page = if fulltext {
            Some(
                row["page"]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|page| *page > 0)
                    .ok_or(INVALID_REPLY)?,
            )
        } else {
            None
        };
        if !seen.insert((id, page)) {
            continue;
        }
        let title = bounded_text(
            row["title"].as_str().ok_or(INVALID_REPLY)?,
            180,
            credentials,
        );
        let text = if fulltext {
            bounded_text(
                row["snippet"].as_str().ok_or(INVALID_REPLY)?,
                700,
                credentials,
            )
        } else {
            None
        };
        evidence.push(Evidence {
            id: id.into(),
            title: title.unwrap_or_else(|| "未提供题名".into()),
            text,
            page,
        });
    }
    Ok(evidence)
}

fn bounded_text(raw: &str, max_chars: usize, credentials: &CredentialSnapshot) -> Option<String> {
    let mut clean = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    clean.retain(|c| !c.is_control() && !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'));
    if clean.is_empty() || credentials.contains_key(raw) || credentials.contains_key(&clean) {
        return None;
    }
    let limited = clean.chars().take(max_chars).collect();
    Some(limited)
}

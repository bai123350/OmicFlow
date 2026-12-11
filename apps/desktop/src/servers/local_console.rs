use crate::models::CredentialSnapshot;
pub use kagent_core::chat::trace::StepSource as Source;
use kagent_core::chat::trace::StepState as Status;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};
use tauri::State;

pub(crate) mod trace;

const MAX_ENTRIES: usize = 96;
const MAX_OUTPUT: usize = 8192;
const TRUNCATED: &str = "\n〔输出已截断〕";

#[derive(Clone, Serialize)]
pub struct Entry {
    id: u64,
    source: Source,
    state: Status,
    command: String,
    output: String,
    #[serde(skip)]
    project: Option<String>,
}

#[derive(Default)]
struct History {
    next_id: u64,
    entries: VecDeque<Entry>,
}

#[derive(Default, Clone)]
pub struct LocalConsole(Arc<Mutex<History>>);

#[derive(Clone, Copy)]
pub struct Scope<'a> {
    pub console: &'a LocalConsole,
    pub project: Option<&'a str>,
}

impl<'a> Scope<'a> {
    pub fn start(self, source: Source, command: &str) -> Result<Activity, String> {
        if self.project.is_some_and(|path| path.len() > 2048) {
            return Err("项目路径过长。".into());
        }
        let credentials = CredentialSnapshot::read();
        let mut history = self.console.0.lock().expect("local console poisoned");
        if history.entries.len() == MAX_ENTRIES {
            let index = history
                .entries
                .iter()
                .position(|e| e.state != Status::Running)
                .ok_or("本机操作已满，请稍后重试。")?;
            history.entries.remove(index);
        }
        history.next_id += 1;
        let id = history.next_id;
        let entry = Entry {
            id,
            project: self.project.map(str::to_owned),
            command: display_text(command, &credentials).into(),
            source,
            state: Status::Running,
            output: String::new(),
        };
        let recorder = trace::current();
        history.entries.push_back(entry.clone());
        drop(history);
        if let Some(recorder) = &recorder {
            recorder.observe(&entry, true);
        }
        Ok(Activity {
            console: self.console.clone(),
            id,
            credentials,
            recorder,
            finished: false,
        })
    }
}

fn display_text<'a>(text: &'a str, credentials: &CredentialSnapshot) -> &'a str {
    if credentials.contains_key(text) {
        "〔已隐藏凭据〕"
    } else {
        text
    }
}

pub struct Activity {
    console: LocalConsole,
    id: u64,
    credentials: Arc<CredentialSnapshot>,
    recorder: Option<Arc<trace::Recorder>>,
    finished: bool,
}

impl Activity {
    fn update(&self, write: impl FnOnce(&mut Entry)) {
        let mut history = self.console.0.lock().expect("local console poisoned");
        if let Some(entry) = history.entries.iter_mut().find(|e| e.id == self.id) {
            write(entry);
            if let Some(recorder) = &self.recorder {
                let updated = entry.clone();
                drop(history);
                recorder.observe(&updated, false);
            }
        }
    }

    pub(crate) fn append(&self, text: &str) {
        let text = display_text(text, &self.credentials);
        self.update(|entry| {
            if text.is_empty() || entry.output.len() > MAX_OUTPUT {
                return;
            }
            if !entry.output.is_empty() && entry.output.len() < MAX_OUTPUT {
                entry.output.push('\n');
            }
            let remaining = MAX_OUTPUT - entry.output.len();
            if text.len() <= remaining {
                entry.output.push_str(text);
            } else {
                let mut end = remaining;
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                entry.output.push_str(&text[..end]);
                entry.output.push_str(TRUNCATED);
            }
        });
    }

    pub fn finish(self, result: Result<&str, &str>) {
        match result {
            Ok(text) => self.complete(Status::Succeeded, text),
            Err(error) => self.complete(Status::Failed, error),
        }
    }

    pub fn no_results(self, message: &str) {
        self.complete(Status::NoResults, message);
    }

    fn complete(mut self, status: Status, text: &str) {
        if status == Status::Failed {
            let reason = display_text(text, &self.credentials);
            self.update(|entry| {
                append_terminal_reason(&mut entry.output, reason);
                entry.state = status;
            });
        } else {
            if !text.is_empty() {
                self.append(text);
            }
            self.update(|entry| entry.state = status);
        }
        self.finished = true;
    }
}

// Reserve room for the terminal diagnostic even when the tool filled its output buffer.
fn append_terminal_reason(output: &mut String, reason: &str) {
    if reason.is_empty() {
        return;
    }
    let detail = crate::research::byte_prefix(reason, MAX_OUTPUT);
    if reason.len() >= MAX_OUTPUT {
        output.clear();
    } else if !output.is_empty() {
        let room = MAX_OUTPUT - detail.len() - 1;
        if output.len() > room {
            let previous = output.strip_suffix(TRUNCATED).unwrap_or(output);
            let retained = crate::research::byte_prefix(previous, room).len();
            output.truncate(retained);
            output.push_str(TRUNCATED);
        }
        output.push('\n');
    }
    output.push_str(detail);
    if detail.len() < reason.len() {
        output.push_str(TRUNCATED);
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        self.update(|entry| {
            if entry.state == Status::Running {
                if crate::agent::research_stop::stopping() {
                    entry.state = Status::Stopped;
                    append_terminal_reason(&mut entry.output, "用户已停止本次调研。");
                } else {
                    entry.state = Status::Failed;
                    append_terminal_reason(&mut entry.output, "操作中断。");
                }
            }
        });
    }
}

impl LocalConsole {
    pub(crate) fn snapshot(&self, project: Option<&str>) -> Vec<Entry> {
        self.0
            .lock()
            .expect("local console poisoned")
            .entries
            .iter()
            .filter(|e| e.project.as_deref() == project)
            .cloned()
            .collect()
    }
}

#[tauri::command]
pub fn local_console_snapshot(
    console: State<'_, LocalConsole>,
    project_path: Option<String>,
) -> Vec<Entry> {
    console.snapshot(project_path.as_deref())
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShellAction {
    Location,
    List,
}

impl ShellAction {
    fn command(self) -> &'static str {
        match self {
            Self::Location => "(Get-Location).Path",
            Self::List => "Get-ChildItem -Name | Select-Object -First 64",
        }
    }
}

#[tauri::command]
pub async fn local_console_run(
    console: State<'_, LocalConsole>,
    store: State<'_, crate::storage::chat::ChatStore>,
    project_path: Option<String>,
    action: ShellAction,
) -> Result<(), String> {
    crate::project_permissions::ensure(
        &store,
        project_path.as_deref(),
        crate::project_permissions::Capability::PowerShell,
    )
    .await?;
    let network = crate::network::load(&store).await?;
    let scope = Scope {
        console: &console,
        project: project_path.as_deref(),
    };
    let activity = scope.start(Source::PowerShell, action.command())?;
    let result = run_shell(scope.project, action, &activity, &network).await;
    activity.finish(result.as_ref().map(|_| "").map_err(String::as_str));
    result
}

#[cfg(not(windows))]
async fn run_shell(
    _: Option<&str>,
    _: ShellAction,
    _: &Activity,
    _: &crate::network::Settings,
) -> Result<(), String> {
    Err("本机 PowerShell 终端需要 Windows 桌面。".into())
}

#[cfg(windows)]
async fn run_shell(
    project: Option<&str>,
    action: ShellAction,
    activity: &Activity,
    network: &crate::network::Settings,
) -> Result<(), String> {
    use std::{path::PathBuf, process::Stdio, time::Duration};
    use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};

    let directory = match project {
        Some(path) => PathBuf::from(path),
        None => std::env::current_dir().map_err(|e| e.to_string())?,
    };
    if !directory
        .to_str()
        .is_some_and(kagent_core::agent::research::valid_local_research_path)
    {
        return Err("请选择带盘符的本机项目目录。".into());
    }
    let path = directory.clone();
    let _handles = tauri::async_runtime::spawn_blocking(move || {
        crate::research::local::hold_local_directories(&path)
    })
    .await
    .map_err(|e| e.to_string())??;
    let system_directory = super::environment::windows_system_directory()?;
    let shell = system_directory.join(super::environment::POWERSHELL);
    // PowerShell can interpret brackets in an inherited working directory as wildcards.
    // Transfer the path as data and explicitly select it in the filesystem provider.
    let script = format!("$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.UTF8Encoding]::new($false); Set-Location -LiteralPath $env:KAGENT_CONSOLE_DIRECTORY; {}", action.command());
    let mut command = crate::model_credentials::command_without_model_keys(shell);
    network.configure_code_process(&mut command);
    let mut child = command
        .current_dir(system_directory)
        .env("KAGENT_CONSOLE_DIRECTORY", directory)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &script,
        ])
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("无法启动 PowerShell：{e}"))?;

    async fn read_lines(
        pipe: impl AsyncRead + Unpin,
        activity: &Activity,
        stderr: bool,
    ) -> std::io::Result<()> {
        let mut lines = BufReader::new(pipe.take(256 * 1024)).lines();
        while let Some(line) = lines.next_line().await? {
            if stderr {
                activity.append(&format!("stderr · {line}"));
            } else {
                activity.append(&line);
            }
        }
        Ok(())
    }
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let (status, _, _) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::try_join!(
            child.wait(),
            read_lines(stdout, activity, false),
            read_lines(stderr, activity, true)
        )
    })
    .await
    .map_err(|_| "PowerShell 命令超时。".to_owned())?
    .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("PowerShell 退出，{status}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_operations_are_scoped_bounded_and_closed_on_drop() {
        let console = LocalConsole::default();
        let a = Scope {
            console: &console,
            project: Some("A"),
        };
        let b = Scope {
            console: &console,
            project: Some("B"),
        };
        let running = a.start(Source::Research, "检索").unwrap();
        let failed = b.start(Source::Research, "读取").unwrap();
        for _ in 0..MAX_ENTRIES {
            a.start(Source::Research, "读取")
                .unwrap()
                .finish(Ok("完成"));
        }
        assert!(console
            .snapshot(Some("A"))
            .iter()
            .any(|e| e.id == running.id && e.state == Status::Running));
        failed.finish(Err("超时"));
        assert!(console.snapshot(Some("B"))[0].state == Status::Failed);
        assert_eq!(console.snapshot(Some("B"))[0].output, "超时");
        assert!(console.snapshot(None).is_empty());
        let long = "研".repeat(MAX_OUTPUT);
        running.finish(Ok(&long));
        assert!(console.snapshot(Some("A"))[0]
            .output
            .ends_with("〔输出已截断〕"));
        drop(b.start(Source::Research, "取消").unwrap());
        assert!(console.snapshot(Some("B")).last().unwrap().state == Status::Failed);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn actual_powershell_uses_literal_project_directory_and_streams_unicode_names() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("资料 [A] '$;B");
        std::fs::create_dir(&directory).unwrap();
        std::fs::write(directory.join("文献 $A.pdf"), "unread file content").unwrap();
        let console = LocalConsole::default();
        let scope = Scope {
            console: &console,
            project: directory.to_str(),
        };
        for action in [ShellAction::Location, ShellAction::List] {
            let activity = scope.start(Source::PowerShell, action.command()).unwrap();
            run_shell(
                scope.project,
                action,
                &activity,
                &crate::network::Settings::default(),
            )
            .await
            .unwrap();
            activity.finish(Ok(""));
        }
        let entries = console.snapshot(scope.project);
        assert_eq!(entries[0].output, directory.to_str().unwrap());
        assert_eq!(entries[1].output, "文献 $A.pdf");
        assert!(entries.iter().all(|entry| entry.state == Status::Succeeded));
    }
}

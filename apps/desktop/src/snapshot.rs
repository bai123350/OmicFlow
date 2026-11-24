use kagent_core::dispatch::JobKind;
use kagent_core::evidence::OutputPage;
use kagent_core::resources::{parse_counters, Counters, LINUX_PROC_PROBE};
use serde::{Deserialize, Serialize};
use std::io;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

#[derive(Deserialize, Serialize)]
pub struct Terminal {
    operation_id: String,
    session: String,
    workdir: String,
    command: String,
    screen: String,
}

pub(super) fn validate_host(host: &str) -> Result<(), String> {
    if host.is_empty()
        || host.len() > 255
        || host.starts_with('-')
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-@:[]".contains(&b))
    {
        return Err("请输入 SSH 别名、主机名或 user@host".into());
    }
    Ok(())
}

pub(super) fn validate_helper(helper: &str) -> Result<(), String> {
    if helper.is_empty() || helper.len() > 4096 || helper.chars().any(char::is_control) {
        return Err("远端程序路径无效".into());
    }
    Ok(())
}

fn helper_command(helper: &str, action: &'static str, args: &[&str]) -> Result<String, String> {
    validate_helper(helper)?;
    // OpenSSH passes a single command through the remote login shell.
    let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let mut command = format!("python3 -B -- {} {action}", quote(helper));
    for value in args {
        if value.is_empty() || value.len() > 4096 || value.chars().any(char::is_control) {
            return Err("远端作业参数无效".into());
        }
        command.push(' ');
        command.push_str(&quote(value));
    }
    Ok(command)
}

fn ssh_args(host: &str, command: &str) -> Result<Vec<String>, String> {
    validate_host(host)?;
    Ok([
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        "ClearAllForwardings=yes",
        "-o",
        "ForwardAgent=no",
        "-o",
        "ConnectTimeout=5",
        "--",
        host,
        command,
    ]
    .into_iter()
    .map(str::to_owned)
    .collect())
}

async fn collect(stream: impl AsyncRead + Unpin, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    stream
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "SSH 输出超过采集上限",
        ));
    }
    Ok(bytes)
}

async fn read_ssh(host: &str, command: &str, limit: usize) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new("ssh");
    cmd.args(ssh_args(host, command)?)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW: one desktop window for all hosts.
    let mut ssh = cmd.spawn().map_err(|e| format!("无法启动 OpenSSH：{e}"))?;
    let stdout = ssh.stdout.take().expect("piped SSH stdout");
    let stderr = ssh.stderr.take().expect("piped SSH stderr");
    let result = tokio::time::timeout(Duration::from_secs(12), async {
        tokio::try_join!(
            ssh.wait(),
            collect(stdout, limit),
            collect(stderr, 64 * 1024)
        )
    })
    .await
    .map_err(|_| "SSH 读取超时".to_owned())?;
    let (status, data, diagnostics) = result.map_err(|e| e.to_string())?;
    if !status.success() {
        let detail = String::from_utf8_lossy(&diagnostics);
        return Err(format!(
            "SSH 或远端程序退出（{status}） {}",
            detail.trim().chars().take(800).collect::<String>()
        ));
    }
    Ok(data)
}

pub async fn read_counters(host: &str) -> Result<Counters, String> {
    let data = read_ssh(host, LINUX_PROC_PROBE, 16 * 1024).await?;
    parse_counters(std::str::from_utf8(&data).map_err(|_| "Linux 探针返回了无效文本")?)
}

pub async fn read(host: &str, helper: &str) -> Result<Vec<Terminal>, String> {
    let data = read_ssh(
        host,
        &helper_command(helper, "terminals", &[])?,
        8 * 1024 * 1024,
    )
    .await?;
    serde_json::from_slice(&data)
        .map_err(|_| "远端返回的终端列表格式无效，请检查辅助程序版本".into())
}

fn kind_arg(kind: JobKind) -> &'static str {
    match kind {
        JobKind::Directory => "directory",
        JobKind::Disk => "disk",
    }
}

pub async fn preflight(
    host: &str,
    helper: &str,
    workdir: &str,
    kind: JobKind,
) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Check {
        ready: bool,
        binding: String,
    }

    let command = helper_command(helper, "preflight", &[kind_arg(kind), workdir])?;
    let response = read_ssh(host, &command, 1024).await?;
    match serde_json::from_slice(&response) {
        Ok(Check {
            ready: true,
            binding,
        }) if valid_binding(&binding) => Ok(binding),
        _ => Err("远端未确认工作目录与作业依赖就绪".into()),
    }
}

fn valid_binding(binding: &str) -> bool {
    binding.len() == 64
        && binding
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Debug)]
pub enum StartError {
    Rejected(String),
    Unknown(String),
}

pub async fn start_job(
    host: &str,
    helper: &str,
    workdir: &str,
    kind: JobKind,
    operation: &str,
    expected: &str,
) -> Result<(), StartError> {
    if !valid_binding(expected) {
        return Err(StartError::Rejected(
            "缺少有效的远端目录身份，请重新预检".into(),
        ));
    }
    let command = helper_command(
        helper,
        "dispatch",
        &[operation, kind_arg(kind), workdir, expected],
    )
    .map_err(StartError::Rejected)?;
    let response = read_ssh(host, &command, 8192)
        .await
        .map_err(StartError::Unknown)?;
    parse_launch(&response, operation)
}

fn parse_launch(response: &[u8], operation: &str) -> Result<(), StartError> {
    #[derive(Deserialize)]
    #[serde(tag = "result", rename_all = "lowercase", deny_unknown_fields)]
    enum Launch {
        Accepted {
            operation_id: String,
            session: String,
            #[serde(rename = "reused")]
            _reused: bool,
        },
        Rejected {
            operation_id: String,
            reason: String,
        },
    }
    match serde_json::from_slice(response) {
        Ok(Launch::Accepted {
            operation_id,
            session,
            ..
        }) if operation_id == operation && session == format!("kagent-{operation}") => Ok(()),
        Ok(Launch::Rejected {
            operation_id,
            reason,
        }) if operation_id == operation && !reason.is_empty() => Err(StartError::Rejected(reason)),
        _ => Err(StartError::Unknown("无法核实远端启动回执".into())),
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct JobObservation {
    pub phase: String,
    pub exit_code: Option<i32>,
    pub output: String,
}

fn parse_observation(bytes: &[u8], operation: &str) -> Result<JobObservation, String> {
    #[derive(Deserialize)]
    struct Record {
        operation_id: String,
        #[serde(flatten)]
        observed: JobObservation,
    }

    let record: Record = serde_json::from_slice(bytes).map_err(|_| "远端作业状态格式无效")?;
    let observed = record.observed;
    let consistent = matches!(
        (observed.phase.as_str(), observed.exit_code),
        ("running" | "unknown", None) | ("succeeded", Some(0)) | ("failed", Some(1..=255))
    );
    if record.operation_id != operation || !consistent {
        return Err("远端状态与操作或退出码不一致".into());
    }
    Ok(observed)
}

pub async fn job_status(
    host: &str,
    helper: &str,
    operation: &str,
) -> Result<JobObservation, String> {
    let command = helper_command(helper, "status", &[operation])?;
    let bytes = read_ssh(host, &command, 32 * 1024).await?;
    parse_observation(&bytes, operation)
}

fn parse_event_page(
    bytes: &[u8],
    operation: &str,
    stdout: u64,
    stderr: u64,
) -> Result<OutputPage, String> {
    let page: OutputPage =
        serde_json::from_slice(bytes).map_err(|_| "远端返回了无效的作业日志分页")?;
    if page.operation_id != operation
        || page.stdout.offset != stdout
        || page.stderr.offset != stderr
    {
        return Err("日志页与所请求的操作或字节偏移不符".into());
    }
    // The evidence scanner validates and decodes the bounded byte slices
    // against the persisted cursor before advancing it.
    Ok(page)
}

pub async fn job_events(
    host: &str,
    helper: &str,
    operation: &str,
    stdout: u64,
    stderr: u64,
) -> Result<OutputPage, String> {
    let command = helper_command(
        helper,
        "events",
        &[operation, &stdout.to_string(), &stderr.to_string()],
    )?;
    // Two 8 KiB streams as base64 plus the operation and byte ranges.
    let data = read_ssh(host, &command, 24 * 1024).await?;
    parse_event_page(&data, operation, stdout, stderr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_page_belongs_to_requested_job_and_cursors() {
        let raw = br#"{"operation_id":"job","stdout":{"offset":2,"end":3,"data":"Cg=="},"stderr":{"offset":0,"end":0,"data":""},"complete":false}"#;
        assert!(parse_event_page(raw, "job", 2, 0).is_ok());
        assert!(parse_event_page(raw, "other", 2, 0).is_err());
        assert!(parse_event_page(raw, "job", 1, 0).is_err());
        assert!(parse_event_page(raw, "job", 2, 5).is_err());
        assert!(parse_event_page(b"{}", "job", 0, 0).is_err());
    }

    #[test]
    fn host_is_one_destination_and_helper_is_a_literal_remote_path() {
        let args = ssh_args(
            "alice@server-a",
            &helper_command("/srv/team's jobs/helper.py", "terminals", &[]).unwrap(),
        )
        .unwrap();
        assert_eq!(
            &args[args.len() - 3..],
            [
                "--",
                "alice@server-a",
                "python3 -B -- '/srv/team'\\''s jobs/helper.py' terminals"
            ]
        );
        for host in ["", "-oProxyCommand=x", "host with space", "a;b"] {
            assert!(ssh_args(host, "helper.py").is_err());
        }
    }

    #[test]
    fn dispatch_uses_literal_arguments_and_observations_belong_to_the_requested_job() {
        let command = helper_command(
            "remote/helper.py",
            "dispatch",
            &["job-1", "directory", "/lab/a'b; cd"],
        )
        .unwrap();
        assert_eq!(
            command,
            "python3 -B -- 'remote/helper.py' dispatch 'job-1' 'directory' '/lab/a'\\''b; cd'"
        );
        assert!(
            helper_command("remote/helper.py", "preflight", &["directory", "/lab/a\nb"]).is_err()
        );
        let ok = br#"{"operation_id":"job-1","phase":"failed","output":"oops","exit_code":4}"#;
        let mismatch =
            br#"{"operation_id":"job-1","phase":"succeeded","output":"no","exit_code":7}"#;
        assert_eq!(parse_observation(ok, "job-1").unwrap().exit_code, Some(4));
        assert!(parse_observation(ok, "job-2").is_err());
        assert!(parse_observation(mismatch, "job-1").is_err());
    }

    #[test]
    fn incomplete_or_conflicting_launch_replies_are_unknown() {
        let rejected = br#"{"result":"rejected","operation_id":"x","reason":"directory changed"}"#;
        assert!(matches!(
            parse_launch(rejected, "x"),
            Err(StartError::Rejected(_))
        ));
        assert!(matches!(
            parse_launch(rejected, "y"),
            Err(StartError::Unknown(_))
        ));
        let ambiguous =
            br#"{"result":"rejected","operation_id":"x","session":"kagent-x","reason":"busy"}"#;
        assert!(matches!(
            parse_launch(ambiguous, "x"),
            Err(StartError::Unknown(_))
        ));
        assert!(matches!(
            parse_launch(b"{", "x"),
            Err(StartError::Unknown(_))
        ));
    }
}

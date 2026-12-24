use kagent_core::agent::execution::{
    CancelReceipt, DispatchError, JobBackend, JobObservation, MetricArtifactReceipt, OperationRef,
    PersistedIntent, Progress, QueryError, Receipt,
};
use kagent_core::dispatch::JobKind;
use kagent_core::evidence::OutputPage;
use kagent_core::resources::{parse_counters, Counters, LINUX_PROC_PROBE};
use serde::{Deserialize, Serialize};
use std::io;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};

#[derive(Deserialize, Serialize)]
pub struct Terminal {
    operation_id: String,
    session: String,
    workdir: String,
    command: String,
    screen: String,
    exit_code: Option<u8>,
}

pub(crate) fn validate_host(host: &str) -> Result<(), String> {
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

pub(crate) fn validate_helper(helper: &str) -> Result<(), String> {
    if helper.is_empty() || helper.len() > 4096 || helper.chars().any(char::is_control) {
        return Err("远端程序路径无效".into());
    }
    Ok(())
}

// OpenSSH passes a single command through the remote login shell.
pub(crate) fn quote_shell_arg(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn helper_command(helper: &str, action: &'static str, args: &[&str]) -> Result<String, String> {
    validate_helper(helper)?;
    let mut command = format!("python3 -B -- {} {action}", quote_shell_arg(helper));
    for value in args {
        if value.is_empty() || value.len() > 4096 || value.chars().any(char::is_control) {
            return Err("远端作业参数无效".into());
        }
        command.push(' ');
        command.push_str(&quote_shell_arg(value));
    }
    Ok(command)
}

pub(crate) fn ssh_args(host: &str, command: &str) -> Result<Vec<String>, String> {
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

#[cfg(all(test, windows))]
tokio::task_local! { pub(crate) static TEST_WSL: String; }

pub(crate) async fn read_ssh(host: &str, command: &str, limit: usize) -> Result<Vec<u8>, String> {
    read_ssh_with_timeout(host, command, limit, Duration::from_secs(12)).await
}

pub(crate) async fn read_ssh_with_timeout(
    host: &str,
    command: &str,
    limit: usize,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let mut cmd = crate::model_credentials::command_without_model_keys("ssh");
    cmd.args(ssh_args(host, command)?);
    // Local Linux fixtures use the same process lifetime and output limits as OpenSSH.
    #[cfg(all(test, windows))]
    if let Ok(distro) = TEST_WSL.try_with(Clone::clone) {
        cmd = crate::model_credentials::command_without_model_keys("wsl.exe");
        cmd.args(["-d", &distro, "--exec", "sh", "-c", command]);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW: one desktop window for all hosts.
    let mut ssh = cmd.spawn().map_err(|e| format!("无法启动 OpenSSH：{e}"))?;
    let stdout = ssh.stdout.take().expect("piped SSH stdout");
    let stderr = ssh.stderr.take().expect("piped SSH stderr");
    let result = tokio::time::timeout(timeout, async {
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

fn terminal_command(helper: &str, recent: &[String]) -> Result<String, String> {
    let command = helper_command(helper, "terminals", &[])?;
    if recent.is_empty() {
        return Ok(command);
    }
    if recent.len() > 8
        || recent.iter().any(|id| {
            id.len() > 64
                || !id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
    {
        return Err("远端操作编号格式无效".into());
    }
    // Older helpers ignore this optional hint and still accept the original argument list.
    Ok(format!(
        "KAGENT_RECENT_OPERATIONS='{}' {command}",
        recent.join(",")
    ))
}

pub async fn read(host: &str, helper: &str, recent: &[String]) -> Result<Vec<Terminal>, String> {
    let data = read_ssh(host, &terminal_command(helper, recent)?, 8 * 1024 * 1024).await?;
    serde_json::from_slice(&data)
        .map_err(|_| "远端返回的终端列表格式无效，请检查辅助程序版本".into())
}

fn kind_arg(kind: JobKind) -> &'static str {
    match kind {
        JobKind::Directory => "directory",
        JobKind::Disk => "disk",
        JobKind::MetricsSummary => "metrics_summary",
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

pub struct SshTmux;

// Bound ASCII-escaped JSON for a 64 KiB summary, a 16 KiB manifest and both log tails.
const METRIC_RECEIPT_BYTES: usize = 512 * 1024;

fn decode_metric_receipt(raw: Option<serde_json::Value>) -> Option<MetricArtifactReceipt> {
    serde_json::from_value(raw?).ok()
}

pub async fn cancel(intent: &PersistedIntent<'_>) -> Result<CancelReceipt, String> {
    if intent.kind != JobKind::MetricsSummary || !valid_binding(intent.fingerprint) {
        return Err("缺少已绑定的研究作业，无法确认取消。".into());
    }
    let command = helper_command(
        intent.operation.helper,
        "cancel",
        &[
            intent.operation.id,
            kind_arg(intent.kind),
            intent.workdir,
            intent.fingerprint,
        ],
    )?;
    let data = read_ssh(intent.operation.host, &command, METRIC_RECEIPT_BYTES).await?;
    cancellation_result(&data, intent)
}

fn cancellation_result(
    bytes: &[u8],
    intent: &PersistedIntent<'_>,
) -> Result<CancelReceipt, String> {
    #[derive(Deserialize)]
    struct Confirmation {
        operation_id: String,
        kind: String,
        workdir: String,
        binding: String,
        phase: String,
        exit_code: Option<i32>,
        output: String,
        experiment: Option<serde_json::Value>,
    }
    let reply: Confirmation = serde_json::from_slice(bytes).map_err(|_| "取消回执格式无效。")?;
    if reply.operation_id != intent.operation.id
        || reply.workdir != intent.workdir
        || reply.kind != kind_arg(intent.kind)
        || reply.binding != intent.fingerprint
    {
        return Err("取消回执与原操作或目录绑定不符。".into());
    }
    let terminal = match (reply.phase.as_str(), reply.exit_code) {
        ("pending", None) => return Err("已请求远端停止，等待原作业的终态回执。".into()),
        ("fenced", None) | ("cancelled", Some(137 | 143)) => "cancelled",
        ("succeeded", Some(0)) => "succeeded",
        ("failed", Some(1..=255)) => "failed",
        _ => return Err("取消回执的作业状态与退出码不一致。".into()),
    };
    Ok(CancelReceipt {
        state: terminal.into(),
        exit_code: reply.exit_code,
        output: reply.output,
        experiment: decode_metric_receipt(reply.experiment),
    })
}

impl JobBackend for SshTmux {
    async fn dispatch(&self, intent: &PersistedIntent<'_>) -> Result<Receipt, DispatchError> {
        let operation = intent.operation;
        validate_host(operation.host).map_err(DispatchError::Rejected)?;
        if !valid_binding(intent.fingerprint) {
            return Err(DispatchError::Rejected(
                "缺少有效的远端目录身份，请重新预检".into(),
            ));
        }
        let command = helper_command(
            operation.helper,
            "dispatch",
            &[
                operation.id,
                kind_arg(intent.kind),
                intent.workdir,
                intent.fingerprint,
            ],
        )
        .map_err(DispatchError::Rejected)?;
        let response = read_ssh(operation.host, &command, 8192)
            .await
            .map_err(DispatchError::Unknown)?;
        parse_launch(&response, operation.id)
    }

    async fn observe(&self, operation: &OperationRef<'_>) -> Result<JobObservation, QueryError> {
        let command = helper_command(operation.helper, "status", &[operation.id])
            .map_err(QueryError::Unavailable)?;
        let bytes = read_ssh(operation.host, &command, METRIC_RECEIPT_BYTES)
            .await
            .map_err(QueryError::Unavailable)?;
        parse_observation(&bytes, operation.id)
    }
}

fn parse_launch(response: &[u8], operation: &str) -> Result<Receipt, DispatchError> {
    #[derive(Deserialize)]
    #[serde(tag = "result", rename_all = "lowercase", deny_unknown_fields)]
    enum Launch {
        Accepted {
            operation_id: String,
            session: String,
            reused: bool,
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
            reused,
        }) => Ok(Receipt {
            operation_id,
            session,
            reused,
        }),
        Ok(Launch::Rejected {
            operation_id,
            reason,
        }) if operation_id == operation && !reason.trim().is_empty() => {
            Err(DispatchError::Rejected(reason))
        }
        _ => Err(DispatchError::Unknown("无法核实远端启动回执".into())),
    }
}

fn parse_observation(bytes: &[u8], operation: &str) -> Result<JobObservation, QueryError> {
    #[derive(Deserialize)]
    struct Record {
        operation_id: String,
        phase: String,
        exit_code: Option<i32>,
        output: String,
        experiment: Option<serde_json::Value>,
    }

    let record: Record = serde_json::from_slice(bytes).map_err(|_| QueryError::InvalidReceipt)?;
    if record.operation_id != operation {
        return Err(QueryError::InvalidReceipt);
    }
    Ok(JobObservation {
        progress: Progress::from_wire(&record.phase, record.exit_code)?,
        output: record.output,
        experiment: decode_metric_receipt(record.experiment),
    })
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
    fn terminal_history_hint_preserves_the_legacy_command_and_accepts_only_operation_ids() {
        let command = terminal_command("ab c.py", &["x-y_2".into(), "old".into()]).unwrap();
        assert_eq!(
            command,
            "KAGENT_RECENT_OPERATIONS='x-y_2,old' python3 -B -- 'ab c.py' terminals"
        );
        assert_eq!(
            terminal_command("h", &[]).unwrap(),
            "python3 -B -- 'h' terminals"
        );
        for invalid in ["", "bad'id", "-opt", "a,b", "../x"] {
            assert!(terminal_command("h", &[invalid.into()]).is_err());
        }
        assert!(terminal_command("h", &vec!["x".into(); 9]).is_err());
        let old = r#"{"operation_id":"a","session":"kagent-a","workdir":"/p","command":"ls","screen":"done"}"#;
        assert_eq!(
            serde_json::from_str::<Terminal>(old).unwrap().exit_code,
            None
        );
    }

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
    fn cancellation_checks_the_original_binding_and_distinguishes_terminal_proof() {
        let fingerprint = "a".repeat(64);
        let intent = PersistedIntent {
            operation: OperationRef {
                id: "original",
                host: "node-a",
                helper: "helper.py",
            },
            kind: JobKind::MetricsSummary,
            workdir: "/lab",
            fingerprint: &fingerprint,
        };
        let mut response = serde_json::json!({"operation_id":"original", "kind":"metrics_summary",
            "workdir":"/lab", "binding":fingerprint, "phase":"pending","exit_code":null, "output":""});
        for (phase, code, state) in [
            ("pending", None, None),
            ("cancelled", Some(0), None),
            ("fenced", Some(1), None),
            ("cancelled", Some(143), Some("cancelled")),
            ("fenced", None, Some("cancelled")),
            ("succeeded", Some(0), Some("succeeded")),
            ("failed", Some(1), Some("failed")),
        ] {
            response["phase"] = serde_json::json!(phase);
            response["exit_code"] = serde_json::json!(code);
            let reply = cancellation_result(&serde_json::to_vec(&response).unwrap(), &intent).ok();
            assert_eq!(reply.as_ref().map(|r| r.state.as_str()), state);
            if let Some(receipt) = reply {
                assert_eq!(receipt.exit_code, code);
            }
        }
        for field in ["operation_id", "kind", "workdir", "binding"] {
            let mut mismatch = response.clone();
            mismatch[field] = serde_json::json!("other");
            assert!(cancellation_result(&serde_json::to_vec(&mismatch).unwrap(), &intent).is_err());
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
        assert_eq!(
            parse_observation(ok, "job-1")
                .unwrap()
                .progress
                .state_and_exit(),
            ("failed", Some(4))
        );
        assert!(parse_observation(ok, "job-2").is_err());
        assert!(parse_observation(mismatch, "job-1").is_err());
    }

    #[test]
    fn incomplete_or_conflicting_launch_replies_are_unknown() {
        let rejected = br#"{"result":"rejected","operation_id":"x","reason":"directory changed"}"#;
        assert!(matches!(
            parse_launch(rejected, "x"),
            Err(DispatchError::Rejected(_))
        ));
        assert!(matches!(
            parse_launch(rejected, "y"),
            Err(DispatchError::Unknown(_))
        ));
        let ambiguous =
            br#"{"result":"rejected","operation_id":"x","session":"kagent-x","reason":"busy"}"#;
        assert!(matches!(
            parse_launch(ambiguous, "x"),
            Err(DispatchError::Unknown(_))
        ));
        assert!(matches!(
            parse_launch(b"{", "x"),
            Err(DispatchError::Unknown(_))
        ));
    }
}

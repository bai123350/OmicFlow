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

fn terminal_command(helper: &str) -> Result<String, String> {
    if helper.is_empty() || helper.len() > 4096 || helper.chars().any(char::is_control) {
        return Err("远端程序路径无效".into());
    }
    // OpenSSH passes the remote command through the login shell.
    let path = helper.replace('\'', "'\\''");
    Ok(format!("python3 -B -- '{path}' terminals"))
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
    let data = read_ssh(host, &terminal_command(helper)?, 8 * 1024 * 1024).await?;
    serde_json::from_slice(&data)
        .map_err(|_| "远端返回的终端列表格式无效，请检查辅助程序版本".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_is_one_destination_and_helper_is_a_literal_remote_path() {
        let args = ssh_args(
            "alice@server-a",
            &terminal_command("/srv/team's jobs/helper.py").unwrap(),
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
}

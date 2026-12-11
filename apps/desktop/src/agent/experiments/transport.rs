use super::records::Run;
use crate::servers::ssh;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[cfg(test)]
tokio::task_local! { pub(super) static TEST_WSL: String; }
#[cfg(test)]
tokio::task_local! { pub(super) static TEST_CALL: fn(&str, &Value) -> Result<Value, String>; }

pub(super) fn command(
    host: &str,
    helper: &str,
    action: &'static str,
    packet: &Value,
) -> Result<String, String> {
    ssh::validate_host(host)?;
    ssh::validate_helper(helper)?;
    let data = URL_SAFE_NO_PAD.encode(serde_json::to_vec(packet).map_err(|e| e.to_string())?);
    let command = format!(
        "python3 -B -- {} {} {}",
        ssh::quote_shell_arg(helper),
        action,
        data
    );
    if command.len() > 24_000 {
        return Err("本次运行的参数超过 SSH 请求长度上限。".into());
    }
    Ok(command)
}

pub(super) async fn call(
    host: &str,
    helper: &str,
    action: &'static str,
    packet: Value,
) -> Result<Value, String> {
    let command = command(host, helper, action, &packet)?;
    #[cfg(test)]
    if let Ok(result) = TEST_CALL.try_with(|reply| reply(action, &packet)) {
        return result;
    }
    #[cfg(test)]
    if let Ok(distro) = TEST_WSL.try_with(Clone::clone) {
        let mut test = tokio::process::Command::new("wsl.exe");
        #[cfg(windows)]
        test.creation_flags(0x08000000);
        let reply = test
            .args(["-d", &distro, "--exec", "sh", "-c", &command])
            .output()
            .await
            .map_err(|e| e.to_string())?;
        if !reply.status.success() {
            return Err(String::from_utf8_lossy(&reply.stderr).into_owned());
        }
        return serde_json::from_slice(&reply.stdout).map_err(|e| e.to_string());
    }
    let data = ssh::read_ssh(host, &command, 256 * 1024).await?;
    serde_json::from_slice(&data)
        .map_err(|_| "服务器返回了无效的实验回执，请检查远端辅助程序版本。".into())
}

#[derive(Serialize, Deserialize)]
struct Artifact {
    name: String,
    sha256: String,
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    run_id: String,
    status: String,
    run_dir: String,
    script_sha256: Option<String>,
    input_sha256: Option<String>,
    metrics: BTreeMap<String, f64>,
    artifacts: Vec<Artifact>,
    stdout_tail: String,
    stderr_tail: String,
    error: Option<String>,
}

pub(super) fn validated_receipt(run: &Run, value: Value) -> Result<Value, String> {
    let r: Receipt = serde_json::from_value(value).map_err(|_| "远端实验回执不完整。")?;
    let dir = format!(
        "{}/.omicflow-runs/{}",
        run.recipe.root.trim_end_matches('/'),
        run.run_id
    );
    if r.run_id != run.run_id
        || r.run_dir != dir
        || !matches!(
            r.status.as_str(),
            "running" | "succeeded" | "failed" | "timed_out"
        )
    {
        return Err("远端回执与已登记的运行目录、编号或状态不符。".into());
    }
    let mut names = BTreeSet::new();
    if r.artifacts.iter().any(|a| {
        a.name.contains('\\')
            || a.name
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
            || a.name.chars().any(char::is_control)
            || !digest(&a.sha256)
            || !names.insert(a.name.as_str())
    }) || r
        .metrics
        .iter()
        .any(|(k, v)| k.trim().is_empty() || !v.is_finite())
    {
        return Err("实验产物清单或数值指标无效。".into());
    }
    if r.status == "succeeded"
        && (r.script_sha256.as_ref() != Some(&run.recipe.script_sha256)
            || !r.input_sha256.as_deref().is_some_and(digest)
            || run
                .expected_input_sha256
                .as_ref()
                .is_some_and(|sha| r.input_sha256.as_ref() != Some(sha)))
    {
        return Err("成功回执缺少与登记版本一致的脚本或输入 SHA-256。".into());
    }
    if r.status == "succeeded" {
        let has_metrics = !r.metrics.is_empty();
        if let Some(output) = &run.recipe.dataset_output {
            if !names.contains(output.as_str()) {
                return Err("成功回执缺少已登记的输出数据集及其 SHA-256。".into());
            }
        } else if !has_metrics {
            return Err("成功回执缺少可核对的 metrics.csv 实测指标。".into());
        }
        if names.contains("metrics.csv") != has_metrics {
            return Err("实测指标与产物清单中的 metrics.csv 不一致。".into());
        }
    }
    serde_json::to_value(r).map_err(|e| e.to_string())
}

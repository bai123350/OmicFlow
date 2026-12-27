use super::{environment, records::Run};
use crate::servers::ssh;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

const RECEIPT_LIMIT: usize = 256 * 1024;
const INPUT_INSPECTION_TIMEOUT: Duration = Duration::from_secs(5 * 60);

pub(super) fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[cfg(all(test, windows))]
pub(super) use ssh::TEST_WSL;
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
    let isolate = if matches!(action, "capture" | "rebuild" | "paired") {
        " -I -S"
    } else {
        ""
    };
    let command = format!(
        "python3{isolate} -B -- {} {} {}",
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
    // Seed groups hash the entire input before reserving any runs. Script
    // previews and run acknowledgements still use the normal SSH deadline.
    let data = if matches!(action, "lock" | "capture" | "rebuild")
        || (action == "inspect" && packet.get("input").is_some())
    {
        ssh::read_ssh_with_timeout(host, &command, RECEIPT_LIMIT, INPUT_INSPECTION_TIMEOUT).await?
    } else {
        ssh::read_ssh(host, &command, RECEIPT_LIMIT).await?
    };
    serde_json::from_slice(&data)
        .map_err(|_| "服务器返回了无效的实验回执，请检查远端辅助程序版本。".into())
}

#[derive(Serialize, Deserialize)]
struct Artifact {
    name: String,
    sha256: String,
}

#[derive(Serialize, Deserialize)]
struct Milestone {
    stage: String,
    at_ms: u64,
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    run_id: String,
    status: String,
    run_dir: String,
    script_sha256: Option<String>,
    input_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    input_check: Option<super::input_check::Report>,
    #[serde(skip_serializing_if = "Option::is_none")]
    environment: Option<environment::Environment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    companions: Option<BTreeMap<String, environment::File>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    comparison: Option<Value>,
    metrics: BTreeMap<String, f64>,
    artifacts: Vec<Artifact>,
    stdout_tail: String,
    stderr_tail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    stdout_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stderr_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timeline: Option<Vec<Milestone>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exit_code: Option<i32>,
    error: Option<String>,
}

fn valid_log(tail: &str, bytes: Option<u64>) -> bool {
    if tail.len() > 4096 {
        return false;
    }
    let Some(size) = bytes else {
        return true; // No byte count in legacy receipts.
    };
    // Invalid UTF-8 expands to replacement characters. After encoding the
    // tail again, the worker may drop up to three bytes at the 4 KiB cut.
    let length = tail.len() as u64;
    size < (1 << 53)
        && length >= size.min(4093)
        && (length <= size || (tail.contains('\u{fffd}') && length <= size * 3))
}

impl Receipt {
    fn valid_timeline(&self, run: &Run) -> bool {
        const STAGES: &[&str] = &[
            "claimed",
            "script_verified",
            "input_verified",
            "process_started",
            "process_exited",
            "collecting_outputs",
        ];
        let Some(events) = &self.timeline else {
            return self.exit_code.is_none(); // Legacy receipt.
        };
        if events.len() > STAGES.len() + 1
            || events
                .iter()
                .any(|e| !(1..=253_402_300_799_999).contains(&e.at_ms))
            || events.windows(2).any(|pair| pair[0].at_ms > pair[1].at_ms)
        {
            return false;
        }
        let mut steps: Vec<_> = events.iter().map(|e| e.stage.as_str()).collect();
        if self.status != "running" {
            match steps.pop() {
                Some("interrupted") if self.status == "failed" => {}
                Some(stage) if stage == self.status => {}
                _ => return false,
            }
        }
        // An interruption or error may follow any observed prefix. A clean
        // process exit and output collection are both required for success.
        if steps.is_empty()
            || !STAGES.starts_with(&steps)
            || (self.status == "succeeded" && steps != STAGES)
            || steps.contains(&"process_exited") != self.exit_code.is_some()
            || self
                .exit_code
                .is_some_and(|code| !(-64..=255).contains(&code))
            || (steps.contains(&"collecting_outputs") && self.exit_code != Some(0))
            || (steps.contains(&"script_verified")
                && self.script_sha256.as_ref() != Some(&run.recipe.script_sha256))
        {
            return false;
        }
        !steps.contains(&"input_verified")
            || (self.input_sha256.as_deref().is_some_and(digest)
                && run
                    .expected_input_sha256
                    .as_ref()
                    .is_none_or(|sha| self.input_sha256.as_ref() == Some(sha)))
    }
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
    if !r.valid_timeline(run)
        || !valid_log(&r.stdout_tail, r.stdout_bytes)
        || !valid_log(&r.stderr_tail, r.stderr_bytes)
    {
        return Err("实验运行过程、退出码或日志长度与回执不符。".into());
    }
    let measured = r.status == "succeeded"
        || r.timeline
            .as_ref()
            .is_some_and(|items| items.iter().any(|m| m.stage == "input_verified"));
    let checked = match (&run.recipe.input_check, &r.input_check) {
        (None, None) => true,
        (Some(_), None) => !measured,
        (Some(rules), Some(report)) => {
            report.matches(rules, r.input_sha256.as_deref())
                && (!report.blocked || (!measured && r.status == "failed"))
        }
        _ => false,
    };
    if !checked || (run.recipe.input_check.is_some() && r.timeline.is_none()) {
        return Err("远端预检回执与输入、规则或执行时间线不符。".into());
    }
    if run.recipe.environment_lock.is_some() && r.timeline.is_none() {
        return Err("锁定运行缺少执行时间线，请更新 Linux 辅助程序。".into());
    }
    environment::verify(
        run,
        r.environment.as_ref(),
        r.companions.as_ref(),
        r.input_sha256.as_deref(),
        measured,
    )?;
    if r.comparison.is_some() || r.metrics.contains_key("comparison_version") {
        let c = r.comparison.as_ref().ok_or("比较结果缺少独立复算回执。")?;
        let samples = r
            .companions
            .as_ref()
            .and_then(|files| files.get("samples"))
            .ok_or("比较结果缺少样本清单。")?;
        if r.status != "succeeded"
            || c["matrix_sha256"].as_str() != r.input_sha256.as_deref()
            || c["samples_sha256"] != samples.sha256
            || !r
                .artifacts
                .iter()
                .any(|a| a.name == "effects.csv" && c["table_sha256"] == a.sha256)
            || !crate::storage::studies::valid_comparison(c, &r.metrics)
        {
            return Err("比较结果与输入、产物或独立复算数值不一致。".into());
        }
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

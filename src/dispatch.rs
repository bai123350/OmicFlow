//! Route explicitly requested, predefined jobs to monitored Linux SSH hosts.
use crate::agent::node::{can_run_remote_jobs, LOCAL_WINDOWS};
use crate::monitor::{Availability, HostStatus};
use crate::resources::Resources;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    Directory,
    Disk,
    MetricsSummary,
}

impl JobKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Directory => "目录巡检",
            Self::Disk => "磁盘用量检查",
            Self::MetricsSummary => "实验指标汇总",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Target {
    Auto,
    Host(String),
    Hosts(Vec<String>),
    Focused,
    All,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct JobRequest {
    pub kind: JobKind,
    pub workdir: String,
    pub target: Target,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Assignment {
    pub host: String,
    pub reason: String,
}

const REQUEST_HELP: &str = "请说明任务和远端绝对工作目录。例如「在 /srv/experiment 汇总实验指标」会统计该目录下 metrics.csv 的数值列；「在所有服务器的 /data 盘点实验文件」会列出各目录的直接条目。含中文、空格或特殊字符的路径请用引号括起。";

impl JobKind {
    pub(crate) fn from_instruction(text: &str) -> Option<Self> {
        let text = text.trim();
        let operation = ["执行", "运行", "进行", "做", "查看", "检查", "列出"]
            .iter()
            .find_map(|verb| text.strip_prefix(verb))
            .map(str::trim);
        match (text, operation) {
            ("盘点实验文件" | "列出实验文件" | "巡检目录", _)
            | (_, Some("目录巡检" | "目录概览" | "目录内容")) => Some(Self::Directory),
            ("汇总实验指标", _) | (_, Some("实验指标汇总")) => {
                Some(Self::MetricsSummary)
            }
            (_, Some("磁盘用量" | "磁盘空间" | "磁盘用量检查" | "磁盘使用情况")) => {
                Some(Self::Disk)
            }
            _ => None,
        }
    }
}

// Consume the entire request. Words outside these slots, including conditions,
// negation, extra commands and alternative hosts, must never trigger a job.
pub fn parse_request(question: &str) -> Result<Option<JobRequest>, String> {
    let text = question
        .trim()
        .trim_end_matches(['。', '！', '!'])
        .trim_end();
    let text = ["请帮我", "麻烦帮我", "帮我", "请"]
        .iter()
        .find_map(|prefix| text.strip_prefix(prefix))
        .unwrap_or(text)
        .trim_start();
    let known_job = [
        "目录巡检",
        "巡检目录",
        "目录概览",
        "目录内容",
        "磁盘用量",
        "磁盘空间",
        "磁盘使用情况",
        "实验文件",
        "实验指标",
    ]
    .iter()
    .any(|word| text.contains(word));
    let dispatch_verb = ["执行", "运行", "分配", "派发", "提交"]
        .iter()
        .any(|word| text.contains(word))
        || text.starts_with('在')
            && text.contains('/')
            && ["训练", "仿真", "分析", "拟合"]
                .iter()
                .any(|word| text.contains(word));
    let inspection_verb = ["查看", "检查", "列出", "巡检", "进行", "做", "盘点", "汇总"]
        .iter()
        .any(|word| text.contains(word));
    if !text.contains('/') && !dispatch_verb && !text.starts_with(['检', '巡', '查', '列']) {
        return if JobKind::from_instruction(text).is_some() {
            Err(REQUEST_HELP.into())
        } else {
            Ok(None)
        };
    }
    if !(dispatch_verb && (known_job || text.starts_with('在')) || known_job && inspection_verb) {
        return Ok(None);
    }
    if text.chars().any(char::is_control) || text.len() > 4096 {
        return Err(REQUEST_HELP.into());
    }
    let (before, path, after) = split_workdir(text).ok_or(REQUEST_HELP)?;
    let after = after.trim();
    let scope = before.trim_end();
    let (kind, scope) = if let Some(kind) =
        JobKind::from_instruction(after.strip_prefix(['下', '中']).unwrap_or(after))
    {
        (kind, scope)
    } else {
        // e.g. “在 node-1 上检查 /data 的磁盘用量”.
        let noun = after.strip_prefix('的').unwrap_or(after).trim();
        ["检查", "查看", "列出", "盘点", "汇总"]
            .iter()
            .find_map(|verb| {
                let prefix = scope.strip_suffix(verb)?;
                let kind = JobKind::from_instruction(&format!("{verb}{noun}"))?;
                Some((kind, prefix.trim_end()))
            })
            .ok_or(REQUEST_HELP)?
    };
    Ok(Some(JobRequest {
        kind,
        workdir: path.to_owned(),
        target: parse_target(scope).ok_or(REQUEST_HELP)?,
    }))
}

pub(crate) fn split_workdir(text: &str) -> Option<(&str, &str, &str)> {
    let (before, rest) = text.split_at(text.find('/')?);
    for (open, close) in [('"', '"'), ('\'', '\''), ('“', '”'), ('`', '`')] {
        if let Some(before) = before.strip_suffix(open) {
            let (path, after) = rest.split_once(close)?;
            return Some((before, path, after));
        }
    }
    // A relative path such as project/logs must not be rebound to /logs.
    if before.ends_with(|c: char| c.is_ascii() && !c.is_ascii_whitespace()) {
        return None;
    }
    // Limit bare paths to characters with unambiguous boundaries in prose.
    // Quote arbitrary Linux paths so their bytes are preserved verbatim.
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || "/._-+".contains(c)))
        .unwrap_or(rest.len());
    Some((before, &rest[..end], &rest[end..]))
}

fn parse_target(text: &str) -> Option<Target> {
    if text.is_empty() {
        return Some(Target::Auto);
    }
    let raw = text.strip_prefix('在')?.trim();
    let raw = raw.strip_suffix("工作目录").unwrap_or(raw).trim_end();
    let target = raw.strip_suffix('的').unwrap_or(raw).trim_end();
    let target = target.strip_suffix('上').unwrap_or(target).trim_end();
    match target {
        "" | "合适的服务器" | "一台合适的服务器" | "自动选择的服务器" => {
            Some(Target::Auto)
        }
        "所有服务器" | "所有主机" | "全部服务器" | "全部主机" | "每台服务器" | "每台主机"
        | "各台服务器" => Some(Target::All),
        "它" | "它所在的服务器" | "这台" | "这台主机" | "这台服务器" | "刚才那台" => {
            Some(Target::Focused)
        }
        _ => {
            let mut names = Vec::new();
            for token in target.split(['、', '，', ',', '和', '与']) {
                let token = token.trim();
                let name = token
                    .strip_prefix("主机")
                    .or_else(|| token.strip_prefix("服务器"))
                    .unwrap_or(token)
                    .trim();
                if name != LOCAL_WINDOWS
                    && (name.len() > 255
                        || !name.bytes().any(|b| b.is_ascii_alphanumeric())
                        || name.starts_with('-')
                        || !name
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._-@:[]".contains(&b)))
                {
                    return None;
                }
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            match names.as_slice() {
                [name] => Some(Target::Host((*name).into())),
                _ => Some(Target::Hosts(names.into_iter().map(String::from).collect())),
            }
        }
    }
}

struct Candidate<'a> {
    name: &'a str,
    resources: &'a Resources,
    active: usize,
}

impl Candidate<'_> {
    fn cpu(&self) -> Option<f64> {
        self.resources
            .cpu_percent
            .filter(|v| (0.0..=100.0).contains(v))
    }

    fn assignment(self, target: &Target) -> Assignment {
        let mode = match target {
            Target::Auto => "自动选机",
            Target::Host(_) | Target::Hosts(_) | Target::Focused => "按指定主机分配",
            Target::All => "分配至全部主机",
        };
        let memory = self
            .resources
            .memory_available_bytes
            .map(|v| format!("{:.2} GiB", v as f64 / 1_073_741_824.0))
            .unwrap_or_else(|| "未采到".into());
        let cpu = self
            .cpu()
            .map(|v| format!("{v:.1}%"))
            .unwrap_or_else(|| "待采样".into());
        Assignment {
            host: self.name.to_owned(),
            reason: format!(
                "{mode}，在途作业 {} 个，可用内存 {memory}，CPU 使用率 {cpu}",
                self.active
            ),
        }
    }
}

/// The caller supplies the enrolled fleet, sampled now, and reserves
/// the selected node before dispatch. In auto mode later entries can be tried
/// when the preferred node fails a read-only directory/capability preflight.
pub fn candidates(
    request: &JobRequest,
    sources: &BTreeMap<String, HostStatus>,
    active: &BTreeMap<String, usize>,
) -> Result<Vec<Assignment>, String> {
    let requested: &[String] = match &request.target {
        Target::Auto | Target::All => &[],
        Target::Host(name) => std::slice::from_ref(name),
        Target::Hosts(names) if !names.is_empty() => names,
        Target::Hosts(_) | Target::Focused => return Err("请指明要分配任务的服务器。".into()),
    };
    if requested.iter().any(|name| !can_run_remote_jobs(name)) {
        return Err("本机仅支持资源监测与资料调研，请选择 Linux 服务器执行远端作业。".into());
    }
    if let Some(name) = requested.iter().find(|name| !sources.contains_key(*name)) {
        return Err(format!("尚未登记服务器 {name}，任务未分配。"));
    }
    let mut unavailable = Vec::new();
    let mut eligible = Vec::new();
    for (name, state) in sources {
        if !can_run_remote_jobs(name) || !requested.is_empty() && !requested.contains(name) {
            continue;
        }
        let sample = state.resources.as_ref().filter(|_| {
            state.status == Availability::Ok && !state.stale && state.last_success_ms.is_some()
        });
        if let Some(resources) = sample {
            eligible.push(Candidate {
                name,
                resources,
                active: active.get(name).copied().unwrap_or(0),
            });
        } else {
            unavailable.push(name.as_str());
        }
    }
    if !unavailable.is_empty() && (request.target != Target::Auto || eligible.is_empty()) {
        return Err(format!(
            "以下主机缺少正常、有效期内的采样，任务未分配：{}",
            unavailable.join("、")
        ));
    }
    if eligible.is_empty() {
        return Err("当前没有可分配的 Linux 服务器，请先添加主机并等待巡查采样。".into());
    }
    if request.target == Target::Auto {
        eligible.sort_by(|a, b| {
            a.active
                .cmp(&b.active)
                .then_with(|| {
                    b.resources
                        .memory_available_bytes
                        .cmp(&a.resources.memory_available_bytes)
                })
                .then_with(|| {
                    a.cpu()
                        .unwrap_or(f64::INFINITY)
                        .total_cmp(&b.cpu().unwrap_or(f64::INFINITY))
                })
                .then_with(|| a.name.cmp(b.name))
        });
    }
    Ok(eligible
        .into_iter()
        .map(|candidate| candidate.assignment(&request.target))
        .collect())
}

//! A bounded research request joins local bibliography and independently bound Linux metrics.
use super::memory::ProjectScope;
use super::research::{self, LocalResearch};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, net::IpAddr};

pub mod bibliography;
mod report;
pub use bibliography::{Bibliography, Database};
pub use report::{
    has_evidence, phase, report, report_with_sources, source_urls, step_state_label,
    verified_complete, verified_metric_labels, verified_metric_stats, MetricStats,
};
#[cfg(test)]
mod tests;

const HELP: &str = "请用分号或换行分隔各项。例如「科研计划：比较实验准确率；文献：图分类评测；数据库：PubMed、Crossref；指标：accuracy；node-a /srv/a；node-b /srv/b」。省略数据库时使用 Crossref。";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RemoteTarget {
    pub host: String,
    pub workdir: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MixedPlan {
    pub goal: String,
    pub query: String,
    #[serde(default = "Database::default_selection")]
    pub databases: Vec<Database>,
    pub required_metrics: Vec<String>,
    pub targets: Vec<RemoteTarget>,
}

/// Stored and presented per-step evidence. Ordinals in dependencies refer to the same plan.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MixedStep {
    pub ordinal: usize,
    pub kind: String,
    pub state: String,
    pub host: String,
    pub helper: String,
    pub workdir: String,
    pub reason: String,
    pub evidence: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bibliography: Option<Bibliography>,
    pub operation: Option<String>,
    pub dependencies: Vec<usize>,
    pub exit_code: Option<i32>,
}

/// Only an explicit command consumes a turn, including malformed command arguments.
pub fn parse(input: &str) -> Option<Result<MixedPlan, String>> {
    let input = input.trim();
    let input = ["请帮我", "帮我", "请"]
        .iter()
        .find_map(|prefix| input.strip_prefix(prefix))
        .unwrap_or(input)
        .trim_start();
    let (rest, has_goal) = if let Some(rest) = input.strip_prefix("科研计划") {
        (rest, true)
    } else {
        (input.strip_prefix("跨节点研究")?, false)
    };
    match rest.trim_start().strip_prefix([':', '：']) {
        Some(arguments) => Some(parse_arguments(arguments, has_goal)),
        None if rest.is_empty() || rest.starts_with(char::is_whitespace) => Some(Err(HELP.into())),
        None => None,
    }
}

fn parse_arguments(arguments: &str, has_goal: bool) -> Result<MixedPlan, String> {
    // Treat CRLF and LF alike before checking field contents for control characters.
    let arguments = arguments.replace("\r\n", "\n");
    if arguments.chars().any(|c| c.is_control() && c != '\n') {
        return Err(HELP.into());
    }
    let mut clauses = arguments
        .trim_start()
        .split([';', '；', '\n'])
        .map(str::trim);
    let first = clauses.next().unwrap_or_default();
    let query = if has_goal {
        if first.is_empty() || first.chars().count() > 512 {
            return Err("请用 1 至 512 个字符说明科研目标。".into());
        }
        clauses
            .next()
            .and_then(|part| part.strip_prefix("文献"))
            .and_then(|part| part.trim_start().strip_prefix([':', '：']))
            .map(str::trim)
            .ok_or("请在科研目标后单独填写「文献：公开检索词」，然后填写服务器和实验目录。")?
    } else {
        first
    };
    let Some(LocalResearch::LiteratureSearch(query)) =
        research::parse(&format!("检索文献：{query}"))
    else {
        return Err(
            "请只填写可发送给 Crossref 的公开书目检索词，服务器和目录写在分号之后。".into(),
        );
    };
    let mut databases = None;
    let mut required_metrics = Vec::new();
    let mut targets = Vec::new();
    let mut hosts = HashSet::new();
    for clause in clauses.filter(|clause| !clause.is_empty()) {
        if let Some((name, value)) = clause.split_once([':', '：']) {
            match name.trim() {
                "数据库" if databases.is_none() => {
                    databases = Some(Database::selection(value)?);
                    continue;
                }
                "指标" if has_goal && required_metrics.is_empty() && targets.is_empty() => {
                    required_metrics = metric_names(value)?;
                    continue;
                }
                "数据库" | "指标" => return Err(HELP.into()),
                _ => {}
            }
        }
        let (host, path) = clause.split_once(char::is_whitespace).ok_or(HELP)?;
        let path = path.trim_start();
        let path = match path.chars().next() {
            Some(quote @ ('"' | '\'' | '“')) => path
                .strip_prefix(quote)
                .and_then(|inner| inner.strip_suffix(if quote == '“' { '”' } else { quote }))
                .ok_or(HELP)?,
            _ => path,
        };
        let scope = ProjectScope::checked(host, path).ok_or(HELP)?;
        if !path.starts_with('/') || path.starts_with("//") || path.contains('\\') {
            return Err("服务器需要 Linux 绝对工作目录。".into());
        }
        if !remote_host(host) {
            return Err("实验指标只能在已登记的 Linux 服务器上读取，请指定远端主机。".into());
        }
        if !hosts.insert(host.to_ascii_lowercase()) {
            return Err(format!(
                "主机 {host} 重复。请为每台服务器指定一个实验目录。"
            ));
        }
        targets.push(RemoteTarget {
            host: scope.host,
            workdir: scope.workdir,
        });
    }
    if targets.is_empty() {
        return Err(HELP.into());
    }
    Ok(MixedPlan {
        goal: first.to_owned(),
        query,
        databases: databases.unwrap_or_else(Database::default_selection),
        required_metrics,
        targets,
    })
}

pub(super) fn metric_names(names: &str) -> Result<Vec<String>, String> {
    let mut metrics = Vec::new();
    for field in names.split([',', '，', '、']).map(str::trim) {
        if field.is_empty() || field.chars().count() > 100 || field.chars().any(char::is_control) {
            return Err("请填写 1 至 16 个实验指标列名，以逗号分隔。".into());
        }
        if !metrics.iter().any(|name| name == field) {
            if metrics.len() == 16 {
                return Err("每项任务最多指定 16 个实验指标列名。".into());
            }
            metrics.push(field.to_owned());
        }
    }
    Ok(metrics)
}

fn remote_host(alias: &str) -> bool {
    let mut parts = alias.split('@');
    let first = parts.next().unwrap_or_default();
    let host = parts.next().unwrap_or(first).to_ascii_lowercase();
    let host = host.trim_end_matches('.');
    if first.is_empty() || parts.next().is_some() || host.is_empty() || host.starts_with('-') {
        return false;
    }
    let lower = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = lower.parse::<IpAddr>() {
        let ip = ip.to_canonical();
        return !ip.is_unspecified() && !ip.is_loopback();
    }
    !matches!(lower, "本机" | "localhost" | "localhost.localdomain")
        && !lower.ends_with(".localhost")
        && !lower.starts_with("127.")
        && lower
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

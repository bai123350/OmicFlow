//! A bounded research request joins local bibliography and independently bound Linux metrics.
use super::memory::ProjectScope;
use super::research::{self, LocalResearch};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, net::IpAddr};

mod report;
pub use report::{phase, report, source_urls};
#[cfg(test)]
mod tests;

const HELP: &str = "请在「跨节点研究：」后写公开文献检索词，再逐项写已登记的 Linux 主机和实验绝对路径，用分号或换行分隔。例如「跨节点研究：图神经网络评测；node-a /srv/a；node-b /srv/b」。";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RemoteTarget {
    pub host: String,
    pub workdir: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MixedPlan {
    pub query: String,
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
    let rest = input.strip_prefix("跨节点研究")?;
    match rest.trim_start().strip_prefix([':', '：']) {
        Some(arguments) => Some(parse_arguments(arguments)),
        None if rest.is_empty() || rest.starts_with(char::is_whitespace) => Some(Err(HELP.into())),
        None => None,
    }
}

fn parse_arguments(arguments: &str) -> Result<MixedPlan, String> {
    // Treat CRLF and LF alike before checking field contents for control characters.
    let arguments = arguments.replace("\r\n", "\n");
    if arguments.chars().any(|c| c.is_control() && c != '\n') {
        return Err(HELP.into());
    }
    let mut clauses = arguments
        .trim_start()
        .split([';', '；', '\n'])
        .map(str::trim);
    let query = clauses.next().unwrap_or_default();
    let Some(LocalResearch::LiteratureSearch(query)) =
        research::parse(&format!("检索文献：{query}"))
    else {
        return Err(
            "请只填写可发送给 Crossref 的公开书目检索词，服务器和目录写在分号之后。".into(),
        );
    };
    let mut targets = Vec::new();
    let mut hosts = HashSet::new();
    for clause in clauses.filter(|clause| !clause.is_empty()) {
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
    Ok(MixedPlan { query, targets })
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

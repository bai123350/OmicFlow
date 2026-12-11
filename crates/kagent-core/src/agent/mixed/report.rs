use super::MixedStep;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;

fn doi_urls(step: &MixedStep) -> impl Iterator<Item = &str> {
    // Crossref formats each record as a numbered title, optional metadata and
    // its verified DOI on the last line. A DOI-looking author is still metadata.
    step.evidence.split("\n\n").filter_map(|record| {
        let mut lines = record.lines();
        let (number, title) = lines.next()?.split_once(". ")?;
        if !number.parse::<usize>().is_ok_and(|n| n > 0) || title.trim().is_empty() {
            return None;
        }
        let url = lines.next_back()?.strip_prefix("DOI：")?;
        (url.starts_with("https://doi.org/") && super::bibliography::verified_url(url))
            .then_some(url)
    })
}

/// Only local bibliography receipts can supply source links.
pub fn source_urls(steps: &[MixedStep]) -> Vec<String> {
    let mut seen = HashSet::new();
    steps
        .iter()
        .filter(|step| step.kind == "literature")
        .flat_map(|step| match &step.bibliography {
            Some(bib) => bib
                .records
                .iter()
                .filter_map(|r| r.urls.first())
                .map(String::as_str)
                .filter(|url| super::bibliography::verified_url(url))
                .collect::<Vec<_>>(),
            None if step.state == "succeeded" => doi_urls(step).collect(),
            None => Vec::new(),
        })
        .filter(|url| seen.insert(*url))
        .map(str::to_owned)
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MetricStats {
    pub n: u64,
    pub mean: f64,
    pub min: f64,
    pub max: f64,
}

/// Accept only a complete metrics helper summary. A bounded log tail can start mid-row.
fn numeric_columns(output: &str) -> Option<BTreeMap<&str, MetricStats>> {
    // The job adapter can combine stderr and stdout and bound each stream's
    // tail. Accept a single untruncated stdout frame or the raw helper output.
    let stdout = output.strip_prefix("[stdout] ").unwrap_or(output);
    let mut lines = stdout.lines();
    let rows = lines
        .next()
        .and_then(|h| h.strip_prefix("metrics.csv · "))
        .and_then(|h| h.strip_suffix(" 行数据"))
        .and_then(|n| n.parse::<u64>().ok())?;
    let mut numeric = BTreeMap::new();
    let mut labels = HashSet::new();
    for line in lines {
        if let Some(skipped) = line.strip_suffix(": 跳过（文本、非有限值或全为空值）")
        {
            if skipped.is_empty() || !labels.insert(skipped) {
                return None;
            }
            continue;
        }
        let (label, rest) = line.rsplit_once(": n=")?;
        let mut fields = rest.split(", ");
        let n = fields.next()?.parse::<u64>().ok()?;
        let mut number = |key| {
            fields
                .next()?
                .strip_prefix(key)?
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
        };
        let (mean, min, max) = (number("mean=")?, number("min=")?, number("max=")?);
        if label.is_empty()
            || !labels.insert(label)
            || n == 0
            || n > rows
            || min > mean
            || mean > max
            || fields.next().is_some()
        {
            return None;
        }
        numeric.insert(label, MetricStats { n, mean, min, max });
    }
    (!numeric.is_empty()).then_some(numeric)
}

pub fn verified_metric_stats(step: &MixedStep) -> Option<BTreeMap<&str, MetricStats>> {
    if step.kind != "metrics"
        || step.state != "succeeded"
        || step.exit_code != Some(0)
        || !step.operation.as_ref().is_some_and(|op| !op.is_empty())
    {
        return None;
    }
    numeric_columns(&step.evidence)
}

pub fn verified_metric_labels(step: &MixedStep) -> Option<HashSet<&str>> {
    Some(verified_metric_stats(step)?.into_keys().collect())
}

pub fn has_evidence(step: &MixedStep) -> bool {
    if step.state != "succeeded" {
        return false;
    }
    match step.kind.as_str() {
        "literature" => !source_urls(std::slice::from_ref(step)).is_empty(),
        "metrics" => verified_metric_labels(step).is_some(),
        _ => false,
    }
}

/// Check that the join actually describes all independent bibliography / metrics steps.
fn branches_and_join(steps: &[MixedStep]) -> Option<(Vec<&MixedStep>, &MixedStep)> {
    let mut ids = HashSet::new();
    let mut branches = Vec::new();
    let mut join = None;
    for step in steps {
        if !ids.insert(step.ordinal) {
            return None;
        }
        match step.kind.as_str() {
            "join" if join.is_none() => join = Some(step),
            "metrics" | "literature" if step.dependencies.is_empty() => branches.push(step),
            _ => return None,
        }
    }
    let join = join?;
    let sources = branches.iter().map(|s| s.ordinal).collect::<HashSet<_>>();
    if branches.len() < 2
        || branches.iter().filter(|s| s.kind == "literature").count() != 1
        || join.dependencies.len() != branches.len()
        || join.dependencies.iter().copied().collect::<HashSet<_>>() != sources
    {
        return None;
    }
    Some((branches, join))
}

/// Execution success and the availability of source evidence are separate decisions.
pub fn verified_complete(steps: &[MixedStep]) -> bool {
    branches_and_join(steps).is_some_and(|(branches, join)| {
        join.state == "succeeded" && branches.iter().all(|step| has_evidence(step))
    })
}

pub fn phase(steps: &[MixedStep]) -> &'static str {
    let Some((branches, join)) = branches_and_join(steps) else {
        return "待核实";
    };
    let mut terminal = 0;
    let mut verified = 0;
    let mut failed = 0;
    for step in &branches {
        match step.state.as_str() {
            "succeeded" => {
                terminal += 1;
                verified += usize::from(has_evidence(step));
            }
            "failed" | "blocked" => {
                terminal += 1;
                failed += 1;
            }
            "waiting" | "queued" | "starting" | "running" => {}
            _ => return "待核实",
        }
    }
    if terminal < branches.len() {
        if join.state != "waiting" {
            return "待核实";
        }
        if branches
            .iter()
            .filter(|s| s.state != "succeeded" && s.state != "failed" && s.state != "blocked")
            .all(|s| s.kind == "metrics" && s.state == "waiting")
        {
            return "等待节点";
        }
        return "执行中";
    }
    if failed > 0 {
        if join.state != "blocked" {
            return "待核实";
        }
        if failed == branches.len() {
            return "失败";
        }
        return if verified > 0 {
            "已汇合 · 部分结果"
        } else {
            "已汇合 · 待补证"
        };
    }
    if join.state != "succeeded" {
        return "待核实";
    }
    if verified < branches.len() {
        return "已汇合 · 待补证";
    }
    "已完成"
}

pub fn step_state_label(state: &str) -> &'static str {
    match state {
        "waiting" => "等待就绪",
        "queued" => "已排队",
        "starting" => "正在启动",
        "running" => "运行中",
        "succeeded" => "已完成",
        "failed" => "失败",
        "blocked" => "受阻",
        _ => "待核实",
    }
}

/// Report the original evidence for each bound step, even when another branch is offline.
pub fn report(task_id: &str, query: &str, steps: &[MixedStep]) -> String {
    report_with_sources(task_id, query, steps).0
}

/// Bind generated headings and verified numeric lines to their original branch
/// while assembling the report. Free text cannot introduce a provenance link.
pub fn report_with_sources(
    task_id: &str,
    query: &str,
    steps: &[MixedStep],
) -> (String, BTreeMap<usize, usize>) {
    let mut text = format!(
        "跨节点研究 · {task_id}\n{query}\n证据采集 · {}",
        phase(steps)
    );
    let mut anchors = BTreeMap::new();
    let mut line = text.matches('\n').count();
    for step in steps {
        let start = text.len();
        match step.kind.as_str() {
            "literature" => {
                let databases = step.bibliography.as_ref().map_or_else(
                    || "Crossref".into(),
                    |b| {
                        b.databases
                            .iter()
                            .map(|db| db.label())
                            .collect::<Vec<_>>()
                            .join("、")
                    },
                );
                write!(text, "\n\n步骤 {} · 本机书目 · {databases}", step.ordinal).unwrap()
            }
            "metrics" => {
                write!(
                    text,
                    "\n\n步骤 {} · {} · {}/metrics.csv",
                    step.ordinal,
                    step.host,
                    step.workdir.trim_end_matches('/')
                )
                .unwrap();
                if let Some(op) = &step.operation {
                    write!(text, "\n操作 {op}").unwrap();
                }
                if let Some(code) = step.exit_code {
                    write!(text, " · 退出码 {code}").unwrap();
                }
            }
            _ => continue,
        }
        anchors.insert(line + 2, step.ordinal);
        write!(text, "\n{}", step_state_label(&step.state)).unwrap();
        if !step.reason.is_empty() {
            write!(text, " · {}", step.reason).unwrap();
        }
        if !step.evidence.is_empty() {
            if let Some(fields) = verified_metric_labels(step) {
                let evidence_line = line + text[start..].matches('\n').count() + 1;
                for (n, row) in step.evidence.lines().enumerate() {
                    if row
                        .rsplit_once(": n=")
                        .is_some_and(|(label, _)| fields.contains(label))
                    {
                        anchors.insert(evidence_line + n, step.ordinal);
                    }
                }
            }
            write!(text, "\n{}", step.evidence.trim_end()).unwrap();
        }
        if step.state == "succeeded" && !has_evidence(step) {
            text.push_str(if step.kind == "literature" {
                "\n待补证 · 此次检索尚无可核对来源链接的书目。"
            } else {
                "\n待补证 · 核对原作业的完整指标输出和退出回执。"
            });
        }
        line += text[start..].matches('\n').count();
    }
    if steps.iter().filter(|step| step.kind == "metrics").count() > 1 {
        text.push_str("\n\n跨机比较需要核对各实验的数据集及版本、划分、指标单位和平均方式。");
    }
    (text, anchors)
}

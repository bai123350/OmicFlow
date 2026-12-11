use crate::storage::evidence::JobEvidence;
use kagent_core::agent::mixed::{self, MixedStep};
use serde::Serialize;
use std::{collections::BTreeMap, fmt::Write};

#[derive(Serialize)]
pub(super) struct Check {
    label: String,
    verified: bool,
}

#[derive(Serialize)]
struct LogFinding {
    stream: String,
    kind: String,
    offset: u64,
    end: u64,
    excerpt: String,
}

#[derive(Serialize)]
pub(super) struct StepProvenance {
    pub ordinal: usize,
    kind: String,
    host: String,
    workdir: String,
    operation: Option<String>,
    exit_code: Option<i32>,
    verified: bool,
    checks: Vec<Check>,
    source_urls: Vec<String>,
    evidence: String,
    findings: Vec<LogFinding>,
    log_status: String,
    log_detail: String,
    dropped: u64,
}

pub(super) fn build(
    steps: &[MixedStep],
    required: &[String],
    mut logs: BTreeMap<String, JobEvidence>,
) -> Vec<StepProvenance> {
    let mut result = Vec::new();
    for step in steps {
        let mut checks = Vec::new();
        let mut check = |label: &str, verified| {
            checks.push(Check {
                label: label.into(),
                verified,
            })
        };
        let source_urls = mixed::source_urls(std::slice::from_ref(step));
        match step.kind.as_str() {
            "literature" => {
                check("书目具备可核对的来源链接", !source_urls.is_empty());
                if let Some(bib) = &step.bibliography {
                    for search in &bib.database_searches {
                        check(
                            &format!("{} 主题检索已完成", search.label),
                            search.status
                                == kagent_core::agent::research_loop::SearchStatus::Succeeded,
                        );
                    }
                }
            }
            "metrics" => {
                check(
                    "原作业匹配主机与目录，退出码为 0",
                    step.state == "succeeded"
                        && step.operation.is_some()
                        && step.exit_code == Some(0),
                );
                let labels = mixed::verified_metric_labels(step);
                check("metrics.csv 返回完整的数值统计", labels.is_some());
                for field in required {
                    check(
                        &format!("必需数值列 · {field}"),
                        labels
                            .as_ref()
                            .is_some_and(|cols| cols.contains(field.as_str())),
                    );
                }
            }
            "join" => {
                check(
                    "书目与所有绑定节点的回执齐全",
                    mixed::verified_complete(steps),
                );
                for other in steps.iter().filter(|s| s.kind == "metrics") {
                    let labels = mixed::verified_metric_labels(other);
                    for field in required {
                        check(
                            &format!("步骤 {} · {field}", other.ordinal),
                            labels
                                .as_ref()
                                .is_some_and(|cols| cols.contains(field.as_str())),
                        );
                    }
                }
            }
            _ => check("可核对的研究步骤", false),
        }
        let log = step.operation.as_ref().and_then(|id| logs.remove(id));
        let (log_status, log_detail, dropped, findings) = match log {
            Some(log) => (
                log.status,
                log.detail,
                log.dropped,
                log.findings
                    .into_iter()
                    .map(|f| LogFinding {
                        stream: f.stream,
                        kind: f.kind,
                        offset: f.offset,
                        end: f.end,
                        excerpt: f.text,
                    })
                    .collect(),
            ),
            None if step.operation.is_some() => (
                "unavailable".into(),
                "尚无与该步骤绑定匹配的日志索引。".into(),
                0,
                vec![],
            ),
            None => (String::new(), String::new(), 0, vec![]),
        };
        result.push(StepProvenance {
            ordinal: step.ordinal,
            kind: step.kind.clone(),
            host: step.host.clone(),
            workdir: step.workdir.clone(),
            operation: step.operation.clone(),
            exit_code: step.exit_code,
            verified: checks.iter().all(|c| c.verified),
            checks,
            source_urls,
            evidence: step.evidence.clone(),
            findings,
            log_status,
            log_detail,
            dropped,
        });
    }
    result
}

pub(super) fn trace(
    steps: &[StepProvenance],
    ordinal: Option<usize>,
) -> Result<(String, Vec<String>), String> {
    let mut blocks = Vec::new();
    let mut urls = Vec::new();
    for s in steps
        .iter()
        .filter(|s| ordinal.is_none() || ordinal == Some(s.ordinal))
    {
        let title = match s.kind.as_str() {
            "literature" => "本机书目",
            "metrics" => "远端实验指标",
            _ => "证据汇合",
        };
        let mut block = format!("步骤 {} · {title}", s.ordinal);
        if !s.workdir.is_empty() {
            write!(
                block,
                "\n{} · {}",
                if s.host.is_empty() { "本机" } else { &s.host },
                s.workdir
            )
            .unwrap();
        }
        if let Some(op) = &s.operation {
            write!(block, "\n操作 {op}").unwrap();
        }
        if let Some(code) = s.exit_code {
            write!(block, " · 退出码 {code}").unwrap();
        }
        for check in &s.checks {
            write!(
                block,
                "\n{} · {}",
                if check.verified {
                    "已核验"
                } else {
                    "待核验"
                },
                check.label
            )
            .unwrap();
        }
        if !s.evidence.is_empty() {
            write!(block, "\n{}", s.evidence.trim_end()).unwrap();
        }
        if let Some(last) = s.findings.last() {
            write!(
                block,
                "\n最近关键日志 · {} [{}..{}] {}",
                last.stream, last.offset, last.end, last.excerpt
            )
            .unwrap();
        }
        if !s.log_detail.is_empty() {
            write!(block, "\n日志 · {}", s.log_detail).unwrap();
        }
        urls.extend(s.source_urls.iter().cloned());
        blocks.push(block);
    }
    if blocks.is_empty() {
        return Err("计划中没有该步骤，请核对步骤序号。".into());
    }
    Ok((blocks.join("\n\n"), urls))
}

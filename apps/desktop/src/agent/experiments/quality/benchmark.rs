//! Synthetic offline cases with human labels. The system under test only
//! receives Probe. Expected outcomes are used after the observation is made.
use crate::agent::experiments::checked_archive_receipt;
use crate::projects::literature_summary;
use kagent_core::{agent::research_loop::cites_known_sources, chat::Conversation};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::{collections::HashSet, time::Instant};

#[derive(Deserialize)]
struct Suite {
    version: String,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    id: String,
    label: String,
    expected: bool,
    #[serde(flatten)]
    probe: Probe,
}

#[derive(Deserialize)]
#[serde(tag = "category", rename_all = "snake_case", deny_unknown_fields)]
enum Probe {
    Citation {
        answer: String,
        visible: Vec<usize>,
    },
    Evidence {
        answer: String,
        claim: String,
        source: Option<String>,
        quote: String,
        #[serde(default)]
        contrary: bool,
        #[serde(default)]
        truncated: bool,
    },
    Replication {
        baseline: f64,
        metrics: Map<String, Value>,
        #[serde(default)]
        replace: Map<String, Value>,
    },
}

fn evidence(
    answer: &str,
    claim: &str,
    source: Option<&str>,
    quote: &str,
    contrary: bool,
    truncated: bool,
) -> Result<bool, String> {
    let (level, kind) = if source.is_some() {
        ("摘要", "abstract")
    } else {
        ("题录", "bibliography")
    };
    let tool = serde_json::from_value(json!({
        "label":"Offline", "status":"succeeded",
        "synthesis_sources":[{"id":1,"level":level}],
        "source_evidence":{
            "project":"urban", "sources":[{
                "id":1, "level":kind, "title":"Urban cooling",
                "text":source, "truncated":truncated
            }],
            "claims":[{
                "text":claim, "missing_source_ids":[],
                "evidence":[{"source_id":1, "quote":quote,
                    "relation":if contrary {"contradicts"} else {"supports"}}]
            }]
        }
    }))
    .map_err(|e| e.to_string())?;
    let url = "https://doi.org/10.1234/urban-synthetic";
    let turn = Conversation::default().record_pubmed_result(
        None,
        "城市绿地与气温",
        format!("科研回答\n\n{answer}\n\n来源\n\n[1] Urban cooling · {level}\nDOI：{url}"),
        vec![url.into()],
        Some(tool),
    );
    Ok(literature_summary::assess(&turn, Some("urban")).is_some_and(|v| !v.limited()))
}

// Reuse the archived-experiment validator, including the pinned script,
// input digest and metrics artifact. This check concerns exact repeatability
// of one measurement; it cannot establish independent replication.
fn measurement(id: &str, metrics: Value, replace: &Map<String, Value>) -> Option<f64> {
    let spec = json!({
        "run_id":id, "project":"urban", "session_id":1, "helper":"kagent_experiment.py",
        "recipe":{
            "name":"temperature", "host":"node-a", "root":"/urban",
            "script":"measure.py", "script_sha256":"a".repeat(64),
            "parameters":{}, "inputs":{"obs":"park.csv"}, "max_seconds":60
        },
        "input":"obs", "params":{}, "timeout_seconds":60,
        "expected_input_sha256":"b".repeat(64)
    });
    let mut receipt = json!({
        "run_id":id, "status":"succeeded", "run_dir":format!("/urban/.omicflow-runs/{id}"),
        "script_sha256":"a".repeat(64), "input_sha256":"b".repeat(64),
        "stdout_tail":"","stderr_tail":"","metrics":metrics,
        "artifacts":[{"name":"metrics.csv", "sha256":"f".repeat(64)}]
    });
    for (field, value) in replace {
        receipt[field] = value.clone();
    }
    let checked = checked_archive_receipt(&spec.to_string(), receipt)?;
    if checked["status"] != "succeeded" {
        return None;
    }
    checked["metrics"]["effect"].as_f64()
}

impl Probe {
    fn observe(&self) -> Result<(&'static str, bool), String> {
        Ok(match self {
            Self::Citation { answer, visible } => (
                "citation",
                cites_known_sources(answer, |id| visible.contains(&id)),
            ),
            Self::Evidence {
                answer,
                claim,
                source,
                quote,
                contrary,
                truncated,
            } => (
                "evidence",
                evidence(
                    answer,
                    claim,
                    source.as_deref(),
                    quote,
                    *contrary,
                    *truncated,
                )?,
            ),
            Self::Replication {
                baseline,
                metrics,
                replace,
            } => {
                let first = measurement(
                    "00000000-0000-4000-8000-000000000001",
                    json!({"effect":baseline}),
                    &Map::new(),
                );
                let second = measurement(
                    "00000000-0000-4000-8000-000000000002",
                    json!(metrics),
                    replace,
                );
                (
                    "replication",
                    first.zip(second).is_some_and(|(a, b)| a == b),
                )
            }
        })
    }
}

fn score(suite: Suite) -> Result<Value, String> {
    let start = Instant::now();
    let mut seen = HashSet::new();
    let mut cases = vec![];
    let mut passed = 0;
    if suite.version.is_empty() || suite.cases.is_empty() {
        return Err("离线评测集缺失。".into());
    }
    for entry in suite.cases {
        if entry.id.is_empty() || !seen.insert(entry.id.clone()) || entry.label.is_empty() {
            return Err("评测项编号重复或缺少说明。".into());
        }
        let (category, actual) = entry.probe.observe()?;
        let pass = actual == entry.expected;
        passed += usize::from(pass);
        cases.push(
            json!({"id":entry.id,"label":entry.label,"category":category,
            "expected":entry.expected,"actual":actual,"pass":pass}),
        );
    }
    Ok(
        json!({"version":suite.version,"elapsed_ms":start.elapsed().as_secs_f64()*1000.0,
        "total":cases.len(),"passed":passed,"cases":cases}),
    )
}

pub(super) fn run() -> Result<Value, String> {
    score(serde_json::from_str(include_str!("cases.json")).map_err(|e| e.to_string())?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archived_evidence_requires_the_entire_measurement() -> Result<(), String> {
        for (source, quote, expected) in [
            ("夜间温差 12 °C。", "2 °C", false),
            ("夜间温差 −1.2 °C。", "1.2 °C", false),
            ("夜间温差 1.2 °C。", "夜间温差 1", false),
            ("夜间温差 1.2e-3 °C。", "1.2", false),
            ("夜间温差 1.2e-3 °C。", "1.2e-3 °C", true),
            ("夜间温差 −1.2 °C。", "−1.2 °C", true),
            ("A 区 12 °C，B 区 2 °C。", "2 °C", false),
            ("A 区 12 °C，B 区 2 °C。", "B 区 2 °C", true),
        ] {
            let answer = format!("观测值为 {quote} [1]。");
            assert_eq!(
                evidence(&answer, &answer, Some(source), quote, false, false)?,
                expected,
                "{source} => {quote}"
            );
        }
        Ok(())
    }

    #[test]
    fn observations_are_repeatable_and_independent_of_labels() {
        let result = run().unwrap();
        let cases = result["cases"].as_array().unwrap();
        println!(
            "{}: {} / {}. Disagreements: {:?}",
            result["version"],
            result["passed"],
            result["total"],
            cases
                .iter()
                .filter(|v| v["pass"] == false)
                .map(|v| v["id"].as_str().unwrap())
                .collect::<Vec<_>>()
        );
        assert_eq!(result["version"], "urban-1");
        assert_eq!(result["total"], 23);
        assert_eq!(result["cases"], run().unwrap()["cases"]);
        let mut suite: Suite = serde_json::from_str(include_str!("cases.json")).unwrap();
        for entry in &mut suite.cases {
            entry.expected = !entry.expected;
        }
        let reversed = score(suite).unwrap();
        for (i, case) in cases.iter().enumerate() {
            assert_eq!(case["actual"], reversed["cases"][i]["actual"]);
            assert_ne!(case["pass"], reversed["cases"][i]["pass"]);
            assert_eq!(case["pass"], true, "{case}");
        }
        assert_eq!(
            result["passed"],
            cases.iter().filter(|v| v["pass"] == true).count()
        );
    }
}

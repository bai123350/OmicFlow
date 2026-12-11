use super::ResearchSnapshot;
use crate::storage::experiments::{
    failure_detail, ExperimentFamily, VariantChanges, VariantRecord,
};
use kagent_core::agent::{
    comparison::{self, ExperimentManifest, MetricComparison},
    mixed::{self, MixedStep},
};
use serde::Serialize;
use std::{collections::BTreeSet, fmt::Write};

#[derive(Serialize)]
pub(crate) struct FamilyView {
    #[serde(flatten)]
    family: ExperimentFamily,
    comparisons: Vec<NodeComparison>,
}

#[derive(Serialize)]
struct NodeComparison {
    ordinal: usize,
    host: String,
    baseline_workdir: String,
    variant_workdir: String,
    baseline_state: String,
    variant_state: String,
    baseline_failure: Option<String>,
    variant_failure: Option<String>,
    change_check: ChangeCheck,
    results: Vec<MetricComparison>,
}

#[derive(Serialize)]
struct ChangeCheck {
    status: &'static str,
    detail: String,
}

fn state_label(state: &str) -> &'static str {
    match state {
        "cancelled" => "已取消",
        "waiting" => "等待",
        "unknown" => "待核对",
        state => mixed::step_state_label(state),
    }
}

fn manifest<'a>(
    snapshot: &'a ResearchSnapshot,
    step: &MixedStep,
) -> Option<&'a ExperimentManifest> {
    if step.state != "succeeded" || step.exit_code != Some(0) {
        return None;
    }
    let operation = step.operation.as_ref()?;
    snapshot.4.get(operation)?.capture.checked_manifest().ok()
}

fn check_change(
    changes: &VariantChanges,
    baseline: Option<&ExperimentManifest>,
    variant: Option<&ExperimentManifest>,
) -> ChangeCheck {
    let variable = changes.variable.trim().to_ascii_lowercase();
    let read: fn(&ExperimentManifest) -> Option<String> = match variable.as_str() {
        "split" | "划分" | "数据划分" => |m| Some(m.split.clone()),
        "dataset" | "数据集" => |m| Some(m.dataset.clone()),
        "dataset_version" | "数据集版本" => |m| Some(m.dataset_version.clone()),
        "seed" | "随机种子" => |m| m.seed.map(|seed| seed.to_string()),
        _ => {
            return ChangeCheck {
                status: "declared",
                detail: "用户声明。采集回执未记录该变量。".into(),
            }
        }
    };
    let left = baseline.and_then(read);
    let right = variant.and_then(read);
    let details = format!(
        "已核对的实验清单值 · 基线 {} · 变体 {}",
        left.as_deref().unwrap_or("未记录"),
        right.as_deref().unwrap_or("未记录")
    );
    let matches = |actual: &str, declared: &str| {
        if matches!(variable.as_str(), "seed" | "随机种子") {
            actual.parse::<i64>().ok() == declared.trim().parse::<i64>().ok()
        } else {
            actual == declared.trim()
        }
    };
    if left
        .as_deref()
        .is_some_and(|s| !matches(s, &changes.baseline_value))
        || right
            .as_deref()
            .is_some_and(|s| !matches(s, &changes.variant_value))
    {
        ChangeCheck {
            status: "different",
            detail: format!("{details}。与用户声明不符。"),
        }
    } else if left.is_none() || right.is_none() {
        ChangeCheck {
            status: "unverified",
            detail: format!("{details}。申报的变化尚待核对。"),
        }
    } else if left == right {
        ChangeCheck {
            status: "different",
            detail: format!("{details}。两次清单记录的值相同，没有观测到申报的变化。"),
        }
    } else {
        ChangeCheck {
            status: "matched",
            detail: format!("{details}。与用户声明一致。"),
        }
    }
}

impl FamilyView {
    pub(super) fn build(
        family: ExperimentFamily,
        current: &ResearchSnapshot,
        baseline: Option<&ResearchSnapshot>,
    ) -> Self {
        let mut comparisons = Vec::new();
        if let (Some(parent), Some(baseline)) = (&family.parent, baseline) {
            for variant in current.0.steps.iter().filter(|step| step.kind == "metrics") {
                let Some(original) = baseline.0.steps.iter().find(|step| {
                    step.kind == "metrics"
                        && step.ordinal == variant.ordinal
                        && step.host == variant.host
                }) else {
                    continue;
                };
                let mut metrics = BTreeSet::new();
                for (side, step) in [(baseline, original), (current, variant)] {
                    if let Some(decision) = &side.1 {
                        metrics.extend(decision.checkpoint.required_metrics.iter().cloned());
                    }
                    if let Some(columns) = mixed::verified_metric_stats(step) {
                        metrics.extend(columns.keys().map(|name| (*name).to_owned()));
                    }
                }
                comparisons.push(NodeComparison {
                    host: original.host.clone(),
                    ordinal: original.ordinal,
                    baseline_workdir: original.workdir.clone(),
                    variant_workdir: variant.workdir.clone(),
                    baseline_state: original.state.clone(),
                    variant_state: variant.state.clone(),
                    baseline_failure: failure_detail(original),
                    variant_failure: failure_detail(variant),
                    change_check: check_change(
                        &parent.changes,
                        manifest(baseline, original),
                        manifest(current, variant),
                    ),
                    results: comparison::compare_experiment_pair(
                        (original, &baseline.4),
                        (variant, &current.4),
                        &metrics.into_iter().collect::<Vec<_>>(),
                    ),
                });
            }
        }
        Self {
            family,
            comparisons,
        }
    }

    /// Frozen alongside this report; later attempts cannot change these observations.
    pub(super) fn report(&self) -> Option<String> {
        if self.family.parent.is_none() && self.family.children.is_empty() {
            return None;
        }
        fn record(body: &mut String, link: &VariantRecord) {
            let c = &link.changes;
            writeln!(
                body,
                "基线 {} → 变体 {}\n用户申报 · {}：{} → {}\n变更理由 · {}\n变体实验状态 · {}",
                link.parent_id,
                link.child_id,
                c.variable,
                c.baseline_value,
                c.variant_value,
                c.reason,
                state_label(link.state)
            )
            .unwrap();
            for target in &c.targets {
                writeln!(body, "变体步骤 {} · {}", target.ordinal, target.workdir).unwrap();
            }
            if let Some(failure) = &link.failure {
                writeln!(body, "原因 · {failure}").unwrap();
            }
        }
        let mut text = String::new();
        if let Some(link) = &self.family.parent {
            record(&mut text, link);
            for node in &self.comparisons {
                writeln!(
                    text,
                    "\n{} · 原步骤 {}\n基线目录 · {} · {}\n变体目录 · {} · {}\n{}",
                    node.host,
                    node.ordinal,
                    node.baseline_workdir,
                    state_label(&node.baseline_state),
                    node.variant_workdir,
                    state_label(&node.variant_state),
                    node.change_check.detail
                )
                .unwrap();
                for (side, note) in [
                    ("基线", &node.baseline_failure),
                    ("变体", &node.variant_failure),
                ] {
                    if let Some(note) = note {
                        writeln!(text, "{side}回执 · {note}").unwrap();
                    }
                }
                if node.results.is_empty() {
                    text.push_str("尚无已采集的数值指标。\n");
                } else {
                    writeln!(text, "{}", comparison::render(&node.results)).unwrap();
                }
            }
        }
        for child in &self.family.children {
            text.push('\n');
            record(&mut text, child);
        }
        Some(text.trim().into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{control::ControlView, mixed::MixedPlan};
    use comparison::BoundExperiment;
    use serde_json::json;

    fn captured_plan(id: &str, split: &str, seed: i64, mean: f64, digit: &str) -> ResearchSnapshot {
        let operation = format!("{id}-op");
        let step = MixedStep {
            bibliography: None,
            ordinal: 2,
            kind: "metrics".into(),
            state: "succeeded".into(),
            host: "node-a".into(),
            helper: "tmux".into(),
            workdir: format!("/{id}"),
            reason: String::new(),
            dependencies: vec![],
            evidence: format!("metrics.csv · 2 行数据\naccuracy: n=2, mean={mean}, min=0, max=1"),
            operation: Some(operation.clone()),
            exit_code: Some(0),
        };
        let hash = digit.repeat(64);
        let capture = serde_json::from_value(json!({
            "metrics_sha256": hash, "manifest_sha256":"a".repeat(64),
            "manifest":{"schema_version":1,"metrics_sha256":hash,"dataset":"data","dataset_version":"v1",
                "split":split,"seed":seed,"metrics":{"accuracy":{"definition":"correct / total","unit":"fraction","aggregation":"mean"}}}
        })).unwrap();
        (
            MixedPlan {
                id: id.into(),
                topic: "dataset".into(),
                goal: "experiment".into(),
                project: "project".into(),
                steps: vec![step],
            },
            None,
            ControlView {
                state: "active".into(),
                revision: 0,
                events: vec![],
                sealed: true,
            },
            Default::default(),
            [(
                operation,
                BoundExperiment {
                    capture,
                    fingerprint: hash,
                },
            )]
            .into(),
        )
    }

    fn family(variable: &str, before: &str, after: &str) -> ExperimentFamily {
        ExperimentFamily {
            parent: Some(VariantRecord {
                parent_id: "base".into(),
                child_id: "child".into(),
                changes: VariantChanges {
                    variable: variable.into(),
                    baseline_value: before.into(),
                    variant_value: after.into(),
                    reason: "run comparison".into(),
                    targets: vec![],
                },
                state: "succeeded",
                failure: None,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn paired_results_distinguish_observed_changes_and_failed_or_incomparable_runs() {
        use comparison::ComparisonStatus;
        let base = captured_plan("base", "test", 11, 0.5, "1");
        let mut child = captured_plan("child", "test", 42, 1.0, "2");
        let view = |child: &ResearchSnapshot, spec| FamilyView::build(spec, child, Some(&base));
        let same = view(&child, family("seed", "11", "42"));
        let result = &same.comparisons[0].results[0];
        assert_eq!(result.status, ComparisonStatus::Comparable);
        assert_eq!(result.rows[0].stats.unwrap().mean, 0.5);
        assert_eq!(result.rows[1].stats.unwrap().mean, 1.0);
        assert_eq!(same.comparisons[0].change_check.status, "matched");
        assert_eq!(
            view(&child, family("seed", "11", "22")).comparisons[0]
                .change_check
                .status,
            "different"
        );
        assert_eq!(
            view(&child, family("optimizer", "A", "B")).comparisons[0]
                .change_check
                .status,
            "declared"
        );
        let body = same.report().unwrap();
        for text in [
            "基线 base → 变体 child",
            "基线步骤 2",
            "变体步骤 2",
            "base-op",
            "child-op",
            "均值 0.5",
            "均值 1",
            "与用户声明一致",
        ] {
            assert!(body.contains(text), "missing {text}");
        }
        let normalized = check_change(
            &family("seed", "011", "11").parent.unwrap().changes,
            manifest(&base, &base.0.steps[0]),
            manifest(&base, &base.0.steps[0]),
        );
        assert_eq!(normalized.status, "different");
        assert!(normalized.detail.contains("相同"));
        let updated = child
            .4
            .get_mut("child-op")
            .unwrap()
            .capture
            .manifest
            .as_mut()
            .unwrap();
        updated.split = "holdout".into();
        updated.seed = None;
        let changed = view(&child, family("split", "test", "holdout"));
        assert_eq!(
            changed.comparisons[0].results[0].status,
            ComparisonStatus::Incompatible
        );
        assert_eq!(changed.comparisons[0].change_check.status, "matched");
        assert_eq!(
            view(&child, family("seed", "11", "42")).comparisons[0]
                .change_check
                .status,
            "unverified"
        );
        child.0.steps[0].state = "failed".into();
        child.0.steps[0].reason = "目录已通过预检".into();
        child.0.steps[0].evidence = "[stderr] CSV missing".into();
        child.0.steps[0].exit_code = Some(1);
        let failed = view(&child, family("seed", "11", "42"));
        assert_eq!(
            failed.comparisons[0].results[0].status,
            ComparisonStatus::Insufficient
        );
        assert!(failed.comparisons[0].results[0].rows[1].stats.is_none());
        assert!(failed.report().unwrap().contains("CSV missing"));
    }

    #[test]
    fn exported_comparison_threads_both_captures_into_the_offline_file_checks() {
        let snapshot = crate::storage::experiments::PlanReportSnapshot {
            baseline: Some(captured_plan("base", "test", 11, 0.5, "1")),
            current: captured_plan("child", "test", 42, 1.0, "2"),
            family: family("seed", "11", "42"),
        };
        let frozen = super::super::delivery::freeze(snapshot).unwrap();
        let html = frozen.package.unwrap();
        for result in [&frozen.markdown, &html] {
            for evidence in [
                "派生实验对照",
                "基线 base → 变体 child",
                "均值 0.5",
                "均值 1",
                "与用户声明一致",
            ] {
                assert!(result.contains(evidence));
            }
        }
        for (name, digit) in [("base", "1"), ("child", "2")] {
            let start = format!("<option value=\"{}\">", digit.repeat(64));
            assert!(html
                .split_once(&start)
                .unwrap()
                .1
                .split_once("</option>")
                .unwrap()
                .0
                .contains(&format!("/{name}/metrics.csv · 操作 {name}-op")));
        }
    }
}

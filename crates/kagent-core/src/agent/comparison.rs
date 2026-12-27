//! Compare declared experimental methods only after verifying the original metric receipts.
use super::mixed::{verified_metric_stats, MetricStats, MixedStep};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fmt::Write,
};

mod observations;
mod predictions;
mod split;
#[cfg(test)]
mod tests;
pub use observations::{ObservationVerification, ObservedSamples};
pub use predictions::{PredictionEvidence, PredictionVerification};
pub use split::{SplitEvidence, SplitVerification};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricDefinition {
    pub definition: String,
    pub unit: String,
    pub aggregation: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_rate"
    )]
    pub rate: Option<RateDefinition>,
}

/// Declared semantics of a custom rate. These describe, but do not verify,
/// the quantities used by the experiment to compute each reported value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RateDefinition {
    pub numerator: String,
    pub denominator: String,
    pub grouping: String,
    pub missing: String,
}

impl RateDefinition {
    pub fn description(&self) -> String {
        format!(
            "分子 {} · 分母 {} · 分组 {} · 空值处理 {}",
            self.numerator, self.denominator, self.grouping, self.missing
        )
    }
}

fn read_rate<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<RateDefinition>, D::Error> {
    RateDefinition::deserialize(de).map(Some)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentManifest {
    pub schema_version: u32,
    pub metrics_sha256: String,
    pub dataset: String,
    pub dataset_version: String,
    pub split: String,
    /// Random seed declared by this run's experiment manifest, when recorded.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_seed"
    )]
    pub seed: Option<i64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_declared_digest"
    )]
    pub split_file_sha256: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_declared_digest"
    )]
    pub predictions_sha256: Option<String>,
    pub metrics: BTreeMap<String, MetricDefinition>,
}

fn read_seed<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<i64>, D::Error> {
    i64::deserialize(de).map(Some)
}

fn valid_text(text: &str, limit: usize) -> bool {
    !text.is_empty()
        && text.trim() == text
        && text.chars().count() <= limit
        && !text.chars().any(char::is_control)
}

fn digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

// A missing key is valid only for v1. An explicit null or other invalid type is
// retained as an invalid declaration so it cannot be mistaken for an omitted key.
fn read_declared_digest<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(Some(match value {
        serde_json::Value::String(value) => value,
        _ => String::new(),
    }))
}

impl ExperimentManifest {
    pub fn validate(&self) -> Result<(), String> {
        match (self.schema_version, self.split_file_sha256.as_deref()) {
            (1, None) => (),
            (2..=4, Some(hash)) if digest(hash) => (),
            (1, _) => return Err("第 1 版清单不接受 split_file_sha256。".into()),
            (2, _) => return Err("第 2 版清单需要有效的 split_file_sha256。".into()),
            (3, _) => return Err("第 3 版清单需要有效的 split_file_sha256。".into()),
            (4, _) => return Err("第 4 版清单需要有效的 split_file_sha256。".into()),
            _ => return Err("experiment.json 的 schema_version 须为 1 至 4。".into()),
        }
        if self.schema_version == 4 {
            if !self.predictions_sha256.as_deref().is_some_and(digest) {
                return Err("第 4 版清单需要有效的 predictions_sha256。".into());
            }
            if self
                .metrics
                .get("accuracy")
                .is_none_or(|field| field.unit != "fraction")
            {
                return Err("第 4 版清单需声明 accuracy 指标，单位为 fraction。".into());
            }
        } else if self.predictions_sha256.is_some() {
            return Err("predictions_sha256 仅可出现在第 4 版清单。".into());
        }
        if !digest(&self.metrics_sha256) {
            return Err("experiment.json 的 metrics_sha256 无效。".into());
        }
        if [&self.dataset, &self.dataset_version, &self.split]
            .iter()
            .any(|v| !valid_text(v, 256))
        {
            return Err("experiment.json 需填写有效的数据集名称、版本与划分。".into());
        }
        if self.metrics.is_empty() || self.metrics.len() > 64 {
            return Err("experiment.json 需声明 1 至 64 个指标。".into());
        }
        for (name, field) in &self.metrics {
            if self.schema_version >= 3 && name == "sample_id" {
                return Err(format!(
                    "第 {} 版清单的 sample_id 列用于标识样本。",
                    self.schema_version
                ));
            }
            if !valid_text(name, 100)
                || [&field.definition, &field.unit, &field.aggregation]
                    .iter()
                    .any(|v| !valid_text(v, 256))
            {
                return Err("experiment.json 存在无效的指标名称、定义、单位或汇总方式。".into());
            }
            if let Some(rate) = &field.rate {
                if self.schema_version == 4 && name == "accuracy" {
                    return Err("第 4 版逐样本 accuracy 不能覆写为自定义比率。".into());
                }
                if [
                    &rate.numerator,
                    &rate.denominator,
                    &rate.grouping,
                    &rate.missing,
                ]
                .iter()
                .any(|s| !valid_text(s, 256))
                {
                    return Err("自定义比率须说明分子、分母、分组和空值处理。".into());
                }
            }
        }
        Ok(())
    }
}

/// Captured in the same remote run as the numeric summary; old operations may lack this record.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CapturedExperiment {
    pub metrics_sha256: String,
    pub manifest_sha256: Option<String>,
    pub manifest: Option<ExperimentManifest>,
    pub issue: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "split::read_evidence"
    )]
    pub split_evidence: Option<SplitEvidence>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "observations::read_evidence"
    )]
    pub observed_samples: Option<BTreeMap<String, ObservedSamples>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "predictions::read_evidence"
    )]
    pub prediction_evidence: Option<PredictionEvidence>,
}

/// Retrieved only after the job, metric step and recorded artifact agree on their binding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundExperiment {
    pub fingerprint: String,
    pub capture: CapturedExperiment,
}

impl CapturedExperiment {
    /// Retain only recognized, bounded evidence tied to this metrics observation.
    pub fn sanitize_for_storage(&mut self) {
        if self.manifest_sha256.as_ref().is_some_and(|s| !digest(s)) {
            self.manifest_sha256 = None;
        }
        if let Some(m) = &self.manifest {
            if m.validate().is_err() || self.manifest_sha256.is_none() {
                self.manifest = None;
                self.issue = Some("manifest_invalid".into());
            } else if !m.metrics_sha256.eq_ignore_ascii_case(&self.metrics_sha256) {
                self.issue = Some("metrics_digest_mismatch".into());
            }
        }
        if !matches!(
            self.issue.as_deref(),
            None | Some("manifest_missing" | "manifest_invalid" | "metrics_digest_mismatch")
        ) {
            self.issue = Some("manifest_invalid".into());
        }
        let declared = self
            .manifest
            .as_ref()
            .filter(|m| self.issue.is_none() && (2..=4).contains(&m.schema_version))
            .and_then(|m| m.split_file_sha256.as_deref());
        if let (Some(declared), Some(proof)) = (declared, &mut self.split_evidence) {
            proof.sanitize(Some(declared));
        } else {
            self.split_evidence = None;
        }
        let observation_manifest = self
            .manifest
            .as_ref()
            .filter(|m| self.issue.is_none() && matches!(m.schema_version, 3 | 4));
        self.observed_samples = self.observed_samples.take().and_then(|mut proofs| {
            let manifest = observation_manifest?;
            proofs.retain(|name, proof| manifest.metrics.contains_key(name) && proof.valid());
            (!proofs.is_empty()).then_some(proofs)
        });
        let predictions_sha256 = observation_manifest.and_then(|m| m.predictions_sha256.as_deref());
        if let (Some(declared), Some(proof)) = (predictions_sha256, &mut self.prediction_evidence) {
            proof.sanitize(Some(declared));
        } else {
            self.prediction_evidence = None;
        }
    }

    pub fn checked_manifest(&self) -> Result<&ExperimentManifest, String> {
        if let Some(issue) = &self.issue {
            let reason = match issue.as_str() {
                "manifest_missing" => "本次作业没有 experiment.json。",
                "manifest_invalid" => "本次读取的 experiment.json 格式或内容无效。",
                "metrics_digest_mismatch" => {
                    "experiment.json 中的 metrics_sha256 与作业实际读取的 metrics.csv 不一致。"
                }
                _ => "实验清单读取失败。",
            };
            return Err(reason.into());
        }
        let manifest = self
            .manifest
            .as_ref()
            .ok_or("本次作业没有取得 experiment.json。")?;
        if !digest(&self.metrics_sha256) || !self.manifest_sha256.as_deref().is_some_and(digest) {
            return Err("本次读取缺少有效的 CSV 或清单文件摘要。".into());
        }
        manifest.validate()?;
        if !manifest
            .metrics_sha256
            .eq_ignore_ascii_case(&self.metrics_sha256)
        {
            return Err(
                "experiment.json 中的 metrics_sha256 与作业实际读取的 metrics.csv 不一致。".into(),
            );
        }
        Ok(manifest)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ComparisonStatus {
    Comparable,
    Incompatible,
    Insufficient,
}

impl ComparisonStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Comparable => "口径一致",
            Self::Incompatible => "口径不一致",
            Self::Insufficient => "证据不足",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ComparisonRow {
    #[serde(skip)]
    role: Option<&'static str>,
    pub ordinal: usize,
    pub host: String,
    pub workdir: String,
    pub operation: Option<String>,
    pub stats: Option<MetricStats>,
    pub dataset: Option<String>,
    pub dataset_version: Option<String>,
    pub split: Option<String>,
    pub definition: Option<String>,
    pub unit: Option<String>,
    pub aggregation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate: Option<RateDefinition>,
    pub metrics_sha256: Option<String>,
    pub manifest_sha256: Option<String>,
    pub split_file_sha256: Option<String>,
    pub membership_sha256: Option<String>,
    pub sample_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed_membership_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed_sample_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub predictions_file_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prediction_checked_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prediction_mismatch_count: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct MetricComparison {
    pub metric: String,
    pub status: ComparisonStatus,
    pub split_verification: SplitVerification,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observation_verification: Option<ObservationVerification>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prediction_verification: Option<PredictionVerification>,
    pub reasons: Vec<String>,
    pub rows: Vec<ComparisonRow>,
}

struct Branch<'a> {
    step: &'a MixedStep,
    role: Option<&'static str>,
    columns: Option<BTreeMap<&'a str, MetricStats>>,
    binding: Option<&'a BoundExperiment>,
    manifest: Result<&'a ExperimentManifest, String>,
    split: split::SplitObservation<'a>,
}

impl<'a> Branch<'a> {
    fn read(
        step: &'a MixedStep,
        captures: &'a BTreeMap<String, BoundExperiment>,
        role: Option<&'static str>,
    ) -> Self {
        let succeeded = step.state == "succeeded"
            && step.exit_code == Some(0)
            && !step.host.is_empty()
            && !step.workdir.is_empty()
            && step.operation.as_deref().is_some_and(|op| !op.is_empty());
        let binding = step
            .operation
            .as_ref()
            .filter(|_| succeeded)
            .and_then(|id| captures.get(id));
        let manifest = if succeeded {
            binding
                .ok_or_else(|| "原作业未保存实验清单与 CSV 摘要。".to_owned())
                .and_then(|bound| bound.capture.checked_manifest())
        } else {
            Err("尚无匹配节点和目录的成功作业回执。".into())
        };
        let split = split::SplitObservation::read(manifest.as_ref().ok().copied(), binding);
        Self {
            step,
            role,
            columns: if succeeded {
                verified_metric_stats(step)
            } else {
                None
            },
            binding,
            manifest,
            split,
        }
    }

    fn row(&self, metric: &str, reasons: &mut Vec<String>) -> ComparisonRow {
        let step = self.step;
        let prefix = format!("{}（{}）", step_label(step.ordinal, self.role), step.host);
        let stats = self
            .columns
            .as_ref()
            .and_then(|values| values.get(metric))
            .copied();
        if stats.is_none() {
            reasons.push(format!("{prefix}缺少 {metric} 的完整数值统计。"));
        }
        let manifest = match &self.manifest {
            Ok(manifest) => Some(*manifest),
            Err(problem) => {
                reasons.push(format!("{prefix}：{problem}"));
                None
            }
        };
        let field = manifest.and_then(|m| m.metrics.get(metric));
        if manifest.is_some() && field.is_none() {
            reasons.push(format!("{prefix}的 experiment.json 没有声明 {metric}。"));
        }
        let observed = self
            .binding
            .filter(|_| manifest.is_some_and(|m| m.schema_version >= 3) && field.is_some())
            .and_then(|bound| bound.capture.observed_samples.as_ref())
            .and_then(|proofs| proofs.get(metric))
            .filter(|proof| proof.valid());
        ComparisonRow {
            role: self.role,
            ordinal: step.ordinal,
            host: step.host.clone(),
            workdir: step.workdir.clone(),
            operation: step.operation.clone(),
            stats,
            dataset: manifest.map(|m| m.dataset.clone()),
            dataset_version: manifest.map(|m| m.dataset_version.clone()),
            split: manifest.map(|m| m.split.clone()),
            definition: field.map(|f| f.definition.clone()),
            unit: field.map(|f| f.unit.clone()),
            aggregation: field.map(|f| f.aggregation.clone()),
            rate: field.and_then(|f| f.rate.clone()),
            metrics_sha256: self
                .binding
                .map(|b| &b.capture.metrics_sha256)
                .filter(|s| digest(s))
                .cloned(),
            manifest_sha256: self
                .binding
                .and_then(|b| b.capture.manifest_sha256.as_ref())
                .filter(|s| digest(s))
                .cloned(),
            split_file_sha256: self.split.file_sha256.map(str::to_owned),
            membership_sha256: self.split.membership.map(|(hash, _)| hash.to_owned()),
            sample_count: self.split.membership.map(|(_, n)| n),
            observed_membership_sha256: observed.map(|p| p.membership_sha256.clone()),
            observed_sample_count: observed.map(|p| p.sample_count),
            predictions_file_sha256: None,
            prediction_checked_count: None,
            prediction_mismatch_count: None,
        }
    }
}

fn step_label(ordinal: usize, role: Option<&str>) -> String {
    role.map_or_else(
        || format!("步骤 {ordinal}"),
        |role| format!("{role}步骤 {ordinal}"),
    )
}

/// Compare the same bound step in two experiments, preserving each original job's
/// artifact lookup and sample/manifest validation. The two result rows are ordered
/// baseline, variant; repeated host and ordinal are expected for this pairing.
pub fn compare_experiment_pair(
    baseline: (&MixedStep, &BTreeMap<String, BoundExperiment>),
    variant: (&MixedStep, &BTreeMap<String, BoundExperiment>),
    metrics: &[String],
) -> Vec<MetricComparison> {
    let branches = [
        Branch::read(baseline.0, baseline.1, Some("基线")),
        Branch::read(variant.0, variant.1, Some("变体")),
    ];
    let mut reasons = Vec::new();
    if baseline.0.host != variant.0.host
        || baseline.0.ordinal != variant.0.ordinal
        || baseline.0.workdir == variant.0.workdir
        || baseline
            .0
            .operation
            .as_ref()
            .is_some_and(|id| Some(id) == variant.0.operation.as_ref())
    {
        reasons.push("基线与变体需要同一节点、同一步骤及各自独立的作业和目录。".into());
    }
    compare_branches(&branches, metrics, reasons)
}

/// Always display observations in their original step order. Different nodes can legitimately
/// have different CSV digests. Each digest must match its own manifest, never another node's.
pub fn compare(
    steps: &[MixedStep],
    required: &[String],
    captures: &BTreeMap<String, BoundExperiment>,
) -> Vec<MetricComparison> {
    if required.is_empty() {
        return vec![];
    }
    let branches: Vec<_> = steps
        .iter()
        .filter(|s| s.kind == "metrics")
        .map(|s| Branch::read(s, captures, None))
        .collect();
    let mut hosts = HashSet::new();
    let mut operations = HashSet::new();
    let mut ordinals = HashSet::new();
    let unique = branches.iter().all(|b| {
        hosts.insert(b.step.host.to_ascii_lowercase())
            && ordinals.insert(b.step.ordinal)
            && b.step
                .operation
                .as_ref()
                .is_none_or(|id| operations.insert(id))
    });
    let mut reasons = Vec::new();
    if branches.len() < 2 {
        reasons.push("跨机比较需要至少两台已绑定的实验节点。".into());
    }
    if !unique {
        reasons.push("实验节点、步骤或原作业编号重复，请核对原任务绑定。".into());
    }
    compare_branches(&branches, required, reasons)
}

fn compare_branches(
    branches: &[Branch<'_>],
    required: &[String],
    mut reasons: Vec<String>,
) -> Vec<MetricComparison> {
    let mut directories = HashSet::new();
    for branch in branches {
        if let Some(bound) = branch.binding {
            if !digest(&bound.fingerprint) {
                reasons.push(format!(
                    "{} 缺少有效的实验目录指纹。",
                    step_label(branch.step.ordinal, branch.role)
                ));
            } else if !directories.insert(bound.fingerprint.to_ascii_lowercase()) {
                reasons.push(format!(
                    "{} 与{}绑定到同一实验目录。",
                    step_label(branch.step.ordinal, branch.role),
                    if branch.role.is_some() {
                        "另一实验"
                    } else {
                        "其他节点"
                    }
                ));
            }
        }
    }
    let proof_version = branches
        .iter()
        .filter_map(|b| {
            b.binding?
                .capture
                .manifest
                .as_ref()
                .map(|m| m.schema_version)
        })
        .filter(|version| (2..=4).contains(version))
        .max()
        .unwrap_or(1);
    let (split_verification, split_reasons) =
        split::compare(branches, reasons.is_empty(), proof_version);
    required
        .iter()
        .map(|metric| {
            compare_metric(
                branches,
                metric,
                reasons.clone(),
                split_verification,
                &split_reasons,
                proof_version,
            )
        })
        .collect()
}

fn compare_metric(
    branches: &[Branch<'_>],
    metric: &str,
    mut reasons: Vec<String>,
    split_verification: SplitVerification,
    split_reasons: &[String],
    proof_version: u32,
) -> MetricComparison {
    let independent = reasons.is_empty();
    let mut rows: Vec<_> = branches
        .iter()
        .map(|branch| branch.row(metric, &mut reasons))
        .collect();
    // A fraction is also used for e.g. an F1 score. Do not infer a
    // custom rate from that unit or the metric's name alone.
    let rate_required = rows.iter().any(|r| r.rate.is_some())
        || (!rows.is_empty()
            && rows.iter().all(|row| {
                row.unit.as_ref().is_some_and(|u| {
                    matches!(
                        u.to_ascii_lowercase().as_str(),
                        "rate" | "ratio" | "比率" | "百分比" | "percent" | "%"
                    )
                })
            }));
    if rate_required && rows.iter().any(|r| r.rate.is_none()) {
        reasons.push("比率口径待核，部分清单缺少分子、分母、分组或空值处理声明。".into());
    }
    let incomplete_rows = !reasons.is_empty();
    let observation_verification = (proof_version >= 3)
        .then(|| observations::compare(&rows, metric, proof_version, &mut reasons));
    let prediction_verification = (proof_version == 4 && metric == "accuracy")
        .then(|| predictions::compare(branches, &mut rows, independent, &mut reasons));
    let insufficient = incomplete_rows
        || split_verification == SplitVerification::Insufficient
        || observation_verification == Some(ObservationVerification::Insufficient)
        || prediction_verification == Some(PredictionVerification::Insufficient);
    reasons.extend_from_slice(split_reasons);
    let mut declared = rows.iter().filter(|row| row.definition.is_some());
    if let Some(first) = declared.next() {
        for next in declared {
            let fields = [
                ("数据集", &first.dataset, &next.dataset),
                ("数据集版本", &first.dataset_version, &next.dataset_version),
                ("数据划分", &first.split, &next.split),
                ("指标定义", &first.definition, &next.definition),
                ("指标单位", &first.unit, &next.unit),
                ("汇总方式", &first.aggregation, &next.aggregation),
            ];
            let mut differences: Vec<_> = fields
                .into_iter()
                .filter_map(|(label, a, b)| (a != b).then_some(label))
                .collect();
            if let (Some(a), Some(b)) = (&first.rate, &next.rate) {
                for (label, left, right) in [
                    ("比率分子", &a.numerator, &b.numerator),
                    ("比率分母", &a.denominator, &b.denominator),
                    ("比率分组", &a.grouping, &b.grouping),
                    ("空值处理", &a.missing, &b.missing),
                ] {
                    if left != right {
                        differences.push(label);
                    }
                }
            }
            if !differences.is_empty() {
                reasons.push(format!(
                    "{} 与{} 的{}不一致。",
                    step_label(first.ordinal, first.role),
                    step_label(next.ordinal, next.role),
                    differences.join("、")
                ));
            }
        }
    }
    let status = if insufficient {
        ComparisonStatus::Insufficient
    } else if reasons.is_empty() {
        let scope = if branches.iter().any(|b| b.role.is_some()) {
            "基线和变体"
        } else {
            "各节点"
        };
        reasons.push(format!(
            "{scope}清单均匹配本次 CSV，且声明的数据集、版本、划分、指标定义、单位和汇总方式一致。"
        ));
        ComparisonStatus::Comparable
    } else {
        ComparisonStatus::Incompatible
    };
    MetricComparison {
        metric: metric.into(),
        status,
        split_verification,
        observation_verification,
        prediction_verification,
        reasons,
        rows,
    }
}

/// A portable, plain-text comparison also used by chat and report export.
pub fn render(comparisons: &[MetricComparison]) -> String {
    if comparisons.is_empty() {
        return "未指定需跨机核对的指标列。已有观测可在各步骤的原始证据中查看。".into();
    }
    let mut sections = Vec::new();
    for comparison in comparisons {
        let mut section = format!("{} · {}", comparison.metric, comparison.status.label());
        if comparison.split_verification != SplitVerification::DeclarationOnly
            || comparison.rows.iter().any(|row| row.split.is_some())
        {
            write!(section, "\n{}", comparison.split_verification.label()).unwrap();
        }
        if let Some(verification) = comparison.observation_verification {
            write!(section, "\n{}", verification.label()).unwrap();
        }
        if let Some(verification) = comparison.prediction_verification {
            write!(section, "\n{}", verification.label()).unwrap();
        }
        for reason in &comparison.reasons {
            write!(section, "\n{reason}").unwrap();
        }
        for row in &comparison.rows {
            write!(
                section,
                "\n{} · {} · {}/metrics.csv",
                step_label(row.ordinal, row.role),
                row.host,
                row.workdir.trim_end_matches('/')
            )
            .unwrap();
            if let Some(op) = &row.operation {
                write!(section, " · 操作 {op}").unwrap();
            }
            if let Some(s) = row.stats {
                write!(
                    section,
                    "\n{} · n={}，均值 {}，最小 {}，最大 {}",
                    comparison.metric, s.n, s.mean, s.min, s.max
                )
                .unwrap();
                if let Some(unit) = &row.unit {
                    write!(section, " · 单位 {unit}").unwrap();
                }
            }
            if let (Some(dataset), Some(version), Some(split)) =
                (&row.dataset, &row.dataset_version, &row.split)
            {
                write!(
                    section,
                    "\n数据集 {dataset} · 版本 {version} · 划分 {split}"
                )
                .unwrap();
            }
            if let (Some(definition), Some(unit), Some(aggregation)) =
                (&row.definition, &row.unit, &row.aggregation)
            {
                write!(
                    section,
                    "\n定义 {definition} · 单位 {unit} · 汇总方式 {aggregation}"
                )
                .unwrap();
            }
            if let Some(hash) = &row.metrics_sha256 {
                if let Some(rate) = &row.rate {
                    write!(section, "\n{}", rate.description()).unwrap();
                }
                write!(section, "\nmetrics.csv SHA-256 {hash}").unwrap();
            }
            if let Some(hash) = &row.manifest_sha256 {
                write!(section, "\nexperiment.json SHA-256 {hash}").unwrap();
            }
            if let Some(hash) = &row.split_file_sha256 {
                write!(section, "\nsplit.csv SHA-256 {hash}").unwrap();
            }
            if let (Some(n), Some(hash)) = (row.sample_count, &row.membership_sha256) {
                write!(section, "\n划分样本数 {n} · 样本集合 SHA-256 {hash}").unwrap();
            }
            if let (Some(n), Some(hash)) =
                (row.observed_sample_count, &row.observed_membership_sha256)
            {
                write!(section, "\n指标样本数 {n} · 指标样本集合 SHA-256 {hash}").unwrap();
            }
            if let Some(hash) = &row.predictions_file_sha256 {
                write!(section, "\npredictions.csv SHA-256 {hash}").unwrap();
            }
            if let (Some(n), Some(different)) =
                (row.prediction_checked_count, row.prediction_mismatch_count)
            {
                write!(section, "\n逐样本核验数 {n} · 不一致数 {different}").unwrap();
            }
        }
        sections.push(section);
    }
    sections.join("\n\n")
}

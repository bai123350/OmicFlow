//! Check the per-sample accuracy receipt from each node's bound predictions file.
use super::{digest, Branch, ComparisonRow, MetricStats};
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PredictionEvidence {
    pub file_sha256: Option<String>,
    pub checked_count: Option<u64>,
    pub mismatch_count: Option<u64>,
    pub issue: Option<String>,
}

pub(super) fn read_evidence<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<PredictionEvidence>, D::Error> {
    let Some(value) = Option::<serde_json::Value>::deserialize(deserializer)? else {
        return Ok(None);
    };
    let mut proof = serde_json::from_value::<PredictionEvidence>(value).unwrap_or_default();
    proof.sanitize(None);
    Ok(Some(proof))
}

impl PredictionEvidence {
    fn counts(&self, declared: Option<&str>) -> Result<(u64, u64), &'static str> {
        if let Some(issue) = self.issue.as_deref() {
            return Err(match issue {
                "accuracy_invalid" => "accuracy_invalid",
                "predictions_missing" => "predictions_missing",
                "predictions_digest_mismatch" => "predictions_digest_mismatch",
                "predictions_samples_mismatch" => "predictions_samples_mismatch",
                _ => "predictions_invalid",
            });
        }
        let hash = self
            .file_sha256
            .as_deref()
            .filter(|s| digest(s))
            .ok_or("predictions_invalid")?;
        if declared.is_some_and(|expected| !expected.eq_ignore_ascii_case(hash)) {
            return Err("predictions_digest_mismatch");
        }
        self.checked_count
            .zip(self.mismatch_count)
            .filter(|(n, different)| (1..=100_000).contains(n) && different <= n)
            .ok_or("predictions_invalid")
    }

    pub(super) fn sanitize(&mut self, declared: Option<&str>) {
        self.file_sha256 = self.file_sha256.take().filter(|hash| digest(hash));
        if let Err(code) = self.counts(declared) {
            self.checked_count = None;
            self.mismatch_count = None;
            self.issue = Some(code.into());
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PredictionVerification {
    Verified,
    Different,
    Insufficient,
}

impl PredictionVerification {
    pub fn label(self) -> &'static str {
        match self {
            Self::Verified => "预测与准确率逐样本一致",
            Self::Different => "预测与准确率逐样本不同",
            Self::Insufficient => "预测证据待核验",
        }
    }
}

// The helper prints twelve significant digits. Allow that rounding when recovering
// the integer number of correct predictions from the mean of binary observations.
fn binary_summary(stats: MetricStats) -> bool {
    let n = stats.n as f64;
    let correct = (stats.mean * n).round();
    (0.0..=n).contains(&correct)
        && (stats.mean - correct / n).abs() <= 1e-12
        && stats.min == f64::from(correct == n)
        && stats.max == f64::from(correct > 0.0)
}

fn check_row(branch: &Branch<'_>, row: &mut ComparisonRow) -> Result<u64, &'static str> {
    let declared = branch
        .manifest
        .as_ref()
        .ok()
        .and_then(|m| m.predictions_sha256.as_deref())
        .ok_or("缺少与原作业匹配的第 4 版实验清单。")?;
    let proof = branch
        .binding
        .and_then(|bound| bound.capture.prediction_evidence.as_ref())
        .ok_or("原作业未取得 predictions.csv 核验回执。")?;
    row.predictions_file_sha256 = proof.file_sha256.as_ref().filter(|s| digest(s)).cloned();
    let (checked, different) = proof.counts(Some(declared)).map_err(|code| match code {
        "accuracy_invalid" => "accuracy 列缺少有效的逐样本 0/1 记录。",
        "predictions_missing" => "原作业未找到 predictions.csv。",
        "predictions_digest_mismatch" => "predictions.csv 的实读摘要与清单声明不匹配。",
        "predictions_samples_mismatch" => "predictions.csv 与 accuracy 的样本编号无法逐一对应。",
        _ => "predictions.csv 格式或逐样本核验回执无效。",
    })?;
    if row.observed_sample_count != Some(checked)
        || row.observed_membership_sha256.is_none()
        || row.stats.is_none_or(|s| s.n != checked)
    {
        return Err("预测核验数无法与 accuracy 原作业的观测数及指标样本集合核对。");
    }
    if row.stats.is_some_and(|s| !binary_summary(s)) {
        return Err("accuracy 原作业的均值或范围与逐样本 0/1 记录不符。");
    }
    row.prediction_checked_count = Some(checked);
    row.prediction_mismatch_count = Some(different);
    Ok(different)
}

pub(super) fn compare(
    branches: &[Branch<'_>],
    rows: &mut [ComparisonRow],
    independent: bool,
    reasons: &mut Vec<String>,
) -> PredictionVerification {
    let mut complete = independent;
    let mut all_match = true;
    for (branch, row) in branches.iter().zip(rows) {
        let prefix = format!(
            "{}（{}）",
            super::step_label(row.ordinal, row.role),
            row.host
        );
        match check_row(branch, row) {
            Ok(0) => (),
            Ok(n) => {
                all_match = false;
                reasons.push(format!(
                    "{prefix} 有 {n} 个样本的预测核验结果与 accuracy 不一致。"
                ));
            }
            Err(why) => {
                complete = false;
                reasons.push(format!("{prefix}：{why}"));
            }
        }
    }
    if !complete {
        PredictionVerification::Insufficient
    } else if all_match {
        PredictionVerification::Verified
    } else {
        PredictionVerification::Different
    }
}

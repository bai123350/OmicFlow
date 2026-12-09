//! Compare the IDs of numeric observations to the declared split on the same node.
use super::{digest, valid_text, ComparisonRow};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ObservedSamples {
    pub membership_sha256: String,
    pub sample_count: u64,
}

impl ObservedSamples {
    pub(super) fn valid(&self) -> bool {
        digest(&self.membership_sha256) && (1..=100_000).contains(&self.sample_count)
    }
}

// Preserve independent columns when a helper returns invalid evidence for one metric.
pub(super) fn read_evidence<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<BTreeMap<String, ObservedSamples>>, D::Error> {
    let serde_json::Value::Object(fields) = serde_json::Value::deserialize(deserializer)? else {
        return Ok(None);
    };
    if fields.len() > 64 {
        return Ok(None);
    }
    let evidence = fields
        .into_iter()
        .filter_map(|(name, value)| {
            let proof = serde_json::from_value::<ObservedSamples>(value).ok()?;
            (valid_text(&name, 100) && proof.valid()).then_some((name, proof))
        })
        .collect();
    Ok(Some(evidence))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservationVerification {
    Verified,
    Different,
    Insufficient,
}

impl ObservationVerification {
    pub fn label(self) -> &'static str {
        match self {
            Self::Verified => "指标样本与划分一致",
            Self::Different => "指标样本与划分不同",
            Self::Insufficient => "指标样本待核验",
        }
    }
}

pub(super) fn compare(
    rows: &[ComparisonRow],
    metric: &str,
    proof_version: u32,
    reasons: &mut Vec<String>,
) -> ObservationVerification {
    let mut complete = reasons.is_empty();
    let mut matches_split = true;
    for row in rows {
        let prefix = format!(
            "{}（{}）的 {metric}",
            super::step_label(row.ordinal, row.role),
            row.host
        );
        let Some((observed, n)) = row
            .observed_membership_sha256
            .as_ref()
            .zip(row.observed_sample_count)
        else {
            if proof_version == 3 {
                reasons.push(format!("{prefix} 缺少第 3 版清单对应的指标样本证据。"));
            } else {
                reasons.push(format!("{prefix} 缺少与原作业清单匹配的指标样本证据。"));
            }
            complete = false;
            continue;
        };
        if row.stats.is_none_or(|stats| stats.n != n) {
            reasons.push(format!(
                "{prefix} 的指标样本数无法与原作业统计的观测数核对。"
            ));
            complete = false;
            continue;
        }
        let Some((split, count)) = row.membership_sha256.as_ref().zip(row.sample_count) else {
            complete = false;
            continue;
        };
        if !observed.eq_ignore_ascii_case(split) || n != count {
            reasons.push(format!(
                "{prefix} 有效观测的样本集合与该节点划分不同（指标样本 {n}，划分样本 {count}）。"
            ));
            matches_split = false;
        }
    }
    if !complete {
        ObservationVerification::Insufficient
    } else if matches_split {
        ObservationVerification::Verified
    } else {
        ObservationVerification::Different
    }
}

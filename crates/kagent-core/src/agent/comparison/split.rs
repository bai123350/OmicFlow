//! Independent evidence for the sample IDs assigned to the declared split.
use super::{digest, BoundExperiment, Branch, ExperimentManifest};
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SplitEvidence {
    pub file_sha256: Option<String>,
    pub membership_sha256: Option<String>,
    pub sample_count: Option<u64>,
    pub issue: Option<String>,
}

// The metric summary and manifest can still be used when the optional proof is malformed.
// Only known issue codes, valid digests and bounded counts may enter the local database.
pub(super) fn read_evidence<'de, D>(deserializer: D) -> Result<Option<SplitEvidence>, D::Error>
where
    D: Deserializer<'de>,
{
    let Some(value) = Option::<serde_json::Value>::deserialize(deserializer)? else {
        return Ok(None);
    };
    let mut proof: SplitEvidence =
        serde_json::from_value(value).unwrap_or_else(|_| SplitEvidence {
            file_sha256: None,
            membership_sha256: None,
            sample_count: None,
            issue: Some("split_invalid".into()),
        });
    proof.sanitize(None);
    Ok(Some(proof))
}

impl SplitEvidence {
    pub(super) fn sanitize(&mut self, declared: Option<&str>) {
        self.file_sha256 = self.file_sha256.take().filter(|s| digest(s));
        if self.issue.is_none()
            && self
                .file_sha256
                .as_deref()
                .zip(declared)
                .is_some_and(|(actual, expected)| !actual.eq_ignore_ascii_case(expected))
        {
            self.issue = Some("split_digest_mismatch".into());
        }
        if self.issue.is_some() || self.members().is_none() || self.file_sha256.is_none() {
            self.membership_sha256 = None;
            self.sample_count = None;
            if !matches!(
                self.issue.as_deref(),
                Some("split_digest_mismatch" | "split_missing")
            ) {
                self.issue = Some("split_invalid".into());
            }
        }
    }

    fn members(&self) -> Option<(&str, u64)> {
        let hash = self.membership_sha256.as_deref().filter(|s| digest(s))?;
        let count = self.sample_count.filter(|n| (1..=100_000).contains(n))?;
        Some((hash, count))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitVerification {
    DeclarationOnly,
    Verified,
    Different,
    Insufficient,
}

impl SplitVerification {
    pub fn label(self) -> &'static str {
        match self {
            Self::DeclarationOnly => "仅有划分声明",
            Self::Verified => "样本集合一致",
            Self::Different => "样本集合不同",
            Self::Insufficient => "样本集合待核验",
        }
    }
}

#[derive(Default)]
pub(super) struct SplitObservation<'a> {
    pub file_sha256: Option<&'a str>,
    pub membership: Option<(&'a str, u64)>,
    issue: Option<&'static str>,
}

impl<'a> SplitObservation<'a> {
    pub fn read(
        manifest: Option<&ExperimentManifest>,
        binding: Option<&'a BoundExperiment>,
    ) -> Self {
        let mut observation = Self::default();
        let Some(declared) = manifest.and_then(|m| m.split_file_sha256.as_deref()) else {
            return observation;
        };
        let Some(proof) = binding.and_then(|b| b.capture.split_evidence.as_ref()) else {
            observation.issue = Some("原作业未取得 split.csv 的样本集合证据。");
            return observation;
        };
        observation.file_sha256 = proof.file_sha256.as_deref().filter(|s| digest(s));
        observation.issue = match proof.issue.as_deref() {
            Some("split_missing") => Some("原作业未找到 split.csv。"),
            Some("split_digest_mismatch") => Some("split.csv 的实读摘要与清单声明不匹配。"),
            Some(_) => Some("split.csv 格式或样本集合证据无效。"),
            None if observation.file_sha256.is_none() => Some("缺少有效的 split.csv 文件摘要。"),
            None if !observation
                .file_sha256
                .is_some_and(|s| s.eq_ignore_ascii_case(declared)) =>
            {
                Some("split.csv 的实读摘要与清单声明不匹配。")
            }
            None => {
                observation.membership = proof.members();
                observation
                    .membership
                    .is_none()
                    .then_some("样本数量或样本集合摘要无效。")
            }
        };
        observation
    }
}

pub(super) fn compare(
    branches: &[Branch<'_>],
    independent: bool,
) -> (SplitVerification, Vec<String>) {
    // For all-legacy runs preserve the original report text and comparison outcome.
    if !branches.iter().any(|b| {
        b.binding.is_some_and(|bound| {
            bound
                .capture
                .manifest
                .as_ref()
                .is_some_and(|m| m.schema_version == 2)
        })
    }) {
        return (SplitVerification::DeclarationOnly, Vec::new());
    }
    let mut reasons = Vec::new();
    let mut complete = independent;
    let mut first: Option<(usize, &str, u64)> = None;
    for branch in branches {
        let ordinal = branch.step.ordinal;
        let Some((hash, count)) = branch.split.membership else {
            let reason = branch
                .split
                .issue
                .unwrap_or("缺少与原指标作业匹配的第 2 版实验清单。");
            reasons.push(format!("步骤 {ordinal}（{}）：{reason}", branch.step.host));
            complete = false;
            continue;
        };
        if let Some((reference, reference_hash, reference_count)) = first {
            if !hash.eq_ignore_ascii_case(reference_hash) || count != reference_count {
                reasons.push(format!("步骤 {reference} 与步骤 {ordinal} 的划分样本集合不同（样本数 {reference_count} 和 {count}）。"));
            }
        } else {
            first = Some((ordinal, hash, count));
        }
    }
    let status = if !complete {
        SplitVerification::Insufficient
    } else if reasons.is_empty() {
        SplitVerification::Verified
    } else {
        SplitVerification::Different
    };
    (status, reasons)
}

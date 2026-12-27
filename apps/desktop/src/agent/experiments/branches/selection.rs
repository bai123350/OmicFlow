//! Immutable gates for the experiment tree. The interactive Pareto filters
//! are deliberately not inputs to a dispatch decision.
use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Limit {
    metric: String,
    min: Option<f64>,
    max: Option<f64>,
}

impl Limit {
    pub(super) fn met(&self, run: &Run) -> bool {
        metric(run, &self.metric).is_some_and(|v| {
            self.min.is_none_or(|min| v >= min) && self.max.is_none_or(|max| v <= max)
        })
    }

    fn valid(&self, base: &Run) -> bool {
        metric(base, &self.metric).is_some()
            && (self.min.is_some() || self.max.is_some())
            && self.min.is_none_or(f64::is_finite)
            && self.max.is_none_or(f64::is_finite)
            && self.min.zip(self.max).is_none_or(|(l, h)| l <= h)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rate {
    aggregation: Aggregation,
    missing: Missing,
    groups: Vec<Counts>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Aggregation {
    Macro,
    Pooled,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Missing {
    Reject,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Counts {
    name: String,
    numerator: String,
    denominator: String,
}

fn valid_label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.trim() == s
        && !s.chars().any(char::is_control)
        && !crate::models::contains_provider_key(s)
}

impl Rate {
    fn valid(&self) -> bool {
        let mut names = BTreeSet::new();
        let mut keys = BTreeSet::new();
        (1..=16).contains(&self.groups.len())
            && self.groups.iter().all(|g| {
                valid_label(&g.name)
                    && names.insert(&g.name)
                    && keys.insert(&g.numerator)
                    && keys.insert(&g.denominator)
            })
    }

    fn value(&self, run: &Run) -> Option<f64> {
        // Use integer counts from the validated receipt. Refuse fractional
        // counts and loss of integer precision at the JSON number boundary.
        const MAX: u64 = (1 << 53) - 1;
        let count = |key: &str| {
            metric(run, key)
                .filter(|&v| v >= 0. && v <= MAX as f64 && v.fract() == 0.)
                .map(|v| v as u64)
        };
        let (mut successes, mut total, mut rates) = (0, 0, 0.);
        for g in &self.groups {
            let (n, d) = (count(&g.numerator)?, count(&g.denominator)?);
            if d == 0 || n > d {
                return None;
            }
            successes += n;
            total += d;
            rates += n as f64 / d as f64;
        }
        match self.aggregation {
            Aggregation::Macro => Some(rates / self.groups.len() as f64),
            Aggregation::Pooled if total <= MAX => Some(successes as f64 / total as f64),
            Aggregation::Pooled => None,
        }
    }
}

impl Plan {
    pub(super) fn score(&self, run: &Run) -> Option<f64> {
        match &self.rate {
            // A new raw column must not silently replace a derived value.
            Some(rate) if metric(run, &self.metric).is_none() => rate.value(run),
            Some(_) => None,
            None => metric(run, &self.metric),
        }
    }

    pub(super) fn validate_selection(&self, base: &Run) -> Result<f64, String> {
        let mut keys = BTreeSet::new();
        if self.limits.len() > 16
            || !self
                .limits
                .iter()
                .all(|v| v.valid(base) && keys.insert(&v.metric))
        {
            return Err("最多锁定 16 项基线已报告的指标。每个指标仅限一组有效上下限。".into());
        }
        if let Some(rate) = &self.rate {
            if !valid_label(&self.metric) || !rate.valid() {
                return Err(
                    "请填写比率名称与 1 至 16 个不同分组，各组须使用独立的分子和分母列。".into(),
                );
            }
            return self.score(base).ok_or_else(|| {
                "自定义比率不能与已有列重名。请提供完整整数计数，分母为正，分子在零和分母之间。"
                    .into()
            });
        }
        self.score(base)
            .ok_or_else(|| "请选择基线已报告的指标。".into())
    }
}

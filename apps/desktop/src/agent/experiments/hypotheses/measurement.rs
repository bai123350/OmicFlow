//! User declarations apply to one named reading across comparable recipes.
//! They stay on the desktop, so a model cannot invent a resolving power.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Instrument {
    metric: String,
    step: f64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Limits {
    instrument: Option<Instrument>,
    pub(crate) max_seconds: Option<u32>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Resolution {
    Unknown,
    Distinct,
    Overlap,
    Unreliable,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Assessment {
    pub(crate) metric: String,
    pub(crate) resolution: Resolution,
    pub(crate) step: Option<f64>,
    pub(crate) over_budget: bool,
    pub(crate) predictions: [String; 2],
}

impl Assessment {
    pub(super) fn eligible(&self) -> bool {
        !self.over_budget && matches!(self.resolution, Resolution::Distinct | Resolution::Unknown)
    }
    pub(crate) fn description(&self) -> &'static str {
        match self.resolution {
            Resolution::Unknown => "读数精度未知，需人工核对",
            Resolution::Distinct => "按所填步长舍入后仍可区分",
            Resolution::Overlap => "舍入后两项预测可能得到相同读数",
            Resolution::Unreliable => "数值超出可靠的步长比较范围",
        }
    }
}

impl Limits {
    pub(super) fn binding(&self) -> Result<Option<String>, String> {
        if self.max_seconds == Some(0) {
            return Err("实验时限上限必须为正整数秒。".into());
        }
        if let Some(s) = &self.instrument {
            if s.metric.is_empty()
                || s.metric.len() > 256
                || s.metric != s.metric.trim()
                || s.metric.chars().any(char::is_control)
                || models::contains_provider_key(&s.metric)
                || !s.step.is_finite()
                || s.step <= 0.0
            {
                return Err("请选择已测指标，填写有限且大于零的读数步长。".into());
            }
        }
        if self == &Self::default() {
            Ok(None)
        } else {
            serde_json::to_string(self)
                .map(Some)
                .map_err(|e| e.to_string())
        }
    }

    pub(super) fn validate(&self, m: &Material) -> Result<(), String> {
        if self
            .instrument
            .as_ref()
            .is_some_and(|s| !m.metrics.values().any(|set| set.contains(&s.metric)))
        {
            return Err("所选分辨率指标没有当前登记脚本和输入的有效测量记录。".into());
        }
        Ok(())
    }

    pub(super) fn assess(&self, choice: &Selection) -> Assessment {
        let instrument = self
            .instrument
            .as_ref()
            .filter(|s| s.metric == choice.metric);
        Assessment {
            metric: choice.metric.clone(),
            resolution: instrument
                .map(|s| compare(&choice.ranges, s.step))
                .unwrap_or(Resolution::Unknown),
            step: instrument.map(|s| s.step),
            over_budget: self
                .max_seconds
                .is_some_and(|cap| choice.timeout_seconds > cap),
            predictions: choice.expectations.clone(),
        }
    }
}

// Only the nearest endpoints can collide on the same zero-based rounding
// grid. At half a step allow both ties, with room for division roundoff.
// Neither forecast nor the eventual observed value is rounded in storage.
fn compare(ranges: &[Interval; 2], step: f64) -> Resolution {
    let [a, b] = ranges;
    let (left, right) = match (a.max, b.min, b.max, a.min) {
        (Some(x), Some(y), _, _) if x < y => (x, y),
        (_, _, Some(x), Some(y)) if x < y => (x, y),
        _ => return Resolution::Unreliable,
    };
    let (x, y) = (left / step, right / step);
    if !x.is_finite() || !y.is_finite() || x.abs().max(y.abs()) >= 2_f64.powi(49) {
        return Resolution::Unreliable;
    }
    let roundoff = |q: f64| 4.0 * f64::EPSILON * q.abs().max(1.0);
    let high = (x + 0.5 + roundoff(x)).floor();
    let low = (y - 0.5 - roundoff(y)).ceil();
    if high >= low {
        Resolution::Overlap
    } else {
        Resolution::Distinct
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_readings_are_checked_in_both_orders_and_ties_are_conservative() {
        for (a, b, result) in [
            (1.0, 1.02, Resolution::Overlap),
            (1.0, 1.4, Resolution::Distinct),
            (1.04, 1.06, Resolution::Distinct),
            (-1.05, -1.0, Resolution::Overlap),
            (-0.04, 0.04, Resolution::Overlap),
            (-0.06, 0.06, Resolution::Distinct),
            (1e29, 2e29, Resolution::Unreliable),
        ] {
            let mut pair = [
                Interval {
                    min: None,
                    max: Some(a),
                },
                Interval {
                    min: Some(b),
                    max: None,
                },
            ];
            assert_eq!(compare(&pair, 0.10), result);
            pair.reverse();
            assert_eq!(compare(&pair, 0.10), result);
        }
    }
}

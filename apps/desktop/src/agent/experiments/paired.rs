//! Join two fixed prediction files on one explicitly selected, enrolled Linux host.
use super::{catalog, transport, ChatStore, Dispatcher, ProjectStore};
use kagent_core::agent::comparison::{
    self, ComparisonStatus, ObservationVerification, PredictionVerification, SplitVerification,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::State;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    host: String,
    roots: [String; 2],
    ordinals: [usize; 2],
    hashes: [String; 2],
    labels: Vec<String>,
    authorized: bool,
    independent: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    hashes: [String; 2],
    coverage: u64,
    conflicts: u64,
    counts: Option<[u64; 4]>,
}

const INVALID: &str = "配对回执与固定版本或原始指标不符。";

fn summarize(
    reply: Value,
    hashes: &[String; 2],
    n: u64,
    correct: [u64; 2],
    independent: bool,
) -> Result<Value, String> {
    if let Some(reason) = reply.get("issue").and_then(Value::as_str) {
        return Err(match reason {
            "missing" => "所选节点无法读取两份原件，请检查路径与权限。",
            "changed" => "原件摘要不同或读取期间发生变化。",
            "encoding" => "真值或预测含有声明范围外的标签。",
            "invalid" => "原件格式错误、样本键重复或超过限制。",
            _ => INVALID,
        }
        .into());
    }
    let r: Receipt = serde_json::from_value(reply).map_err(|_| INVALID)?;
    if &r.hashes != hashes
        || !(1..=100_000).contains(&n)
        || r.coverage > n
        || r.conflicts > r.coverage
        || r.counts.is_some() != (r.coverage == n && r.conflicts == 0)
    {
        return Err(INVALID.into());
    }
    let mut result = json!({"hashes":hashes,"n":n,"coverage":r.coverage,"conflicts":r.conflicts});
    if let Some([both, a, b, neither]) = r.counts {
        let counts = [both, a, b, neither];
        if counts.iter().any(|x| *x > n)
            || both + a + b + neither != n
            || [both + a, both + b] != correct
        {
            return Err(INVALID.into());
        }
        result["counts"] = json!(counts);
        if independent && n > 1 {
            result["bounds"] = json!(percentile_interval(n, a, b));
        }
    }
    Ok(result)
}

type Complex = (f64, f64);
fn mul((x, y): Complex, (a, b): Complex) -> Complex {
    (x * a - y * b, x * b + y * a)
}

// Invert the characteristic function of the n-fold empirical resampling law.
// One draw adds 0,1,2 to (B-A)+1. At least 2n+1 bins avoid circular aliasing.
// Return integer count differences; convert to percentage points only for display.
fn percentile_interval(n: u64, a: u64, b: u64) -> [i64; 2] {
    let size = (2 * n as usize + 1).next_power_of_two();
    let root = |i: usize| {
        let (s, c) = (std::f64::consts::TAU * i as f64 / size as f64).sin_cos();
        (c, s)
    };
    let mut law = vec![(0.0, 0.0); size];
    for i in 0..size {
        let z = root(i);
        let z2 = mul(z, z);
        let tie = (n - a - b) as f64;
        let mut base = (
            (a as f64 + tie * z.0 + b as f64 * z2.0) / n as f64,
            (tie * z.1 + b as f64 * z2.1) / n as f64,
        );
        let mut value = (1., 0.);
        let mut power = n;
        while power > 0 {
            if power & 1 == 1 {
                value = mul(value, base);
            }
            base = mul(base, base);
            power >>= 1;
        }
        law[i.reverse_bits() >> (usize::BITS - size.trailing_zeros())] = value;
    }
    let mut width = 2;
    while width <= size {
        for group in law.chunks_exact_mut(width) {
            let (left, right) = group.split_at_mut(width / 2);
            for (k, (x, y)) in left.iter_mut().zip(right).enumerate() {
                let (c, s) = root(k * (size / width));
                let (u, v) = mul(*y, (c, -s));
                *y = (x.0 - u, x.1 - v);
                *x = (x.0 + u, x.1 + v);
            }
        }
        width *= 2;
    }
    [0.025, 0.975].map(|q| {
        let mut cdf = 0.0;
        let index = law
            .iter()
            .position(|v| {
                cdf += v.0 / size as f64;
                cdf >= q
            })
            .unwrap_or(2 * n as usize);
        index as i64 - n as i64
    })
}

#[tauri::command]
pub(crate) async fn research_paired_predictions(
    project_path: String,
    session_id: i64,
    task_id: String,
    request: Request,
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
    routes: State<'_, Dispatcher>,
) -> Result<Value, String> {
    if !request.authorized
        || request.ordinals[0] == request.ordinals[1]
        || request.roots[0] == request.roots[1]
    {
        return Err("请确认有权联查两个不同节点的固定预测文件，且标签含义相同。".into());
    }
    if request.labels.len() < 2
        || request.labels.len() > 256
        || request.labels.iter().any(|s| {
            s.trim() != s
                || s.is_empty()
                || s.chars().count() > 256
                || s.chars().any(char::is_control)
        })
        || request
            .labels
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
            != request.labels.len()
    {
        return Err("请提供 2 至 256 个互不重复的有效标签编码。".into());
    }
    for root in &request.roots {
        catalog::validate_script(root, "kagent_pairing.py")?;
    }
    projects.registered_name(project_path.clone()).await?;
    let _guard = store.session_gate.read().await;
    let snapshot = store
        .plan_report_snapshot(task_id, session_id, project_path)
        .await?
        .ok_or("该计划不属于当前项目或对话。")?;
    let (plan, decision, _, _, captures) = snapshot.current;
    let required = decision
        .as_ref()
        .map_or(&[][..], |d| d.checkpoint.required_metrics.as_slice());
    let metric = comparison::compare(&plan.steps, required, &captures)
        .into_iter()
        .find(|m| {
            m.metric == "accuracy"
                && m.status == ComparisonStatus::Comparable
                && m.split_verification == SplitVerification::Verified
                && m.observation_verification == Some(ObservationVerification::Verified)
                && m.prediction_verification == Some(PredictionVerification::Verified)
        })
        .ok_or("需先完成同一数据、划分及指标定义下的逐节点预测核验。")?;
    let mut expected = [0; 2];
    let mut n = 0;
    for (i, ordinal) in request.ordinals.iter().enumerate() {
        let row = metric
            .rows
            .iter()
            .find(|row| row.ordinal == *ordinal)
            .ok_or(INVALID)?;
        let stats = row.stats.as_ref().ok_or(INVALID)?;
        if row.predictions_file_sha256.as_ref() != Some(&request.hashes[i])
            || row.prediction_checked_count != Some(stats.n)
            || row.prediction_mismatch_count != Some(0)
            || (i == 1 && stats.n != n)
        {
            return Err(INVALID.into());
        }
        n = stats.n;
        expected[i] = (stats.mean * n as f64).round() as u64;
    }
    let path = super::helper(&routes, &request.host)?;
    let helper = format!(
        "{}kagent_pairing.py",
        path.trim_end_matches("kagent_experiment.py")
    );
    let reply = transport::call(
        &request.host,
        &helper,
        "paired",
        json!({
            "roots":request.roots,"hashes":request.hashes,"labels":request.labels
        }),
    )
    .await?;
    summarize(reply, &request.hashes, n, expected, request.independent)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empirical_quantiles_depend_on_discordance() {
        assert_eq!(percentile_interval(100, 0, 5), [1, 10]);
        assert_eq!(percentile_interval(100, 15, 20), [-7, 17]);
        assert_eq!(percentile_interval(100, 20, 15), [-17, 7]);
        assert_eq!(percentile_interval(100, 0, 0), [0, 0]);
        assert_eq!(percentile_interval(2, 0, 2), [2, 2]);
    }
    #[test]
    fn descriptive_only_or_refuse_inconsistent_receipts() {
        let hashes = ["a".into(), "b".into()];
        let mut reply = json!({"hashes":hashes,"coverage":100,"conflicts":0,"counts":[80,0,5,15]});
        let check = |r: Value| summarize(r, &hashes, 100, [80, 85], false);
        assert!(check(reply.clone()).unwrap().get("bounds").is_none());
        reply["counts"] = json!([80, 0, 4, 16]);
        assert!(check(reply.clone()).is_err());
        reply["conflicts"] = json!(1);
        assert!(check(reply.clone()).is_err());
        reply["counts"] = Value::Null;
        assert!(check(reply.clone()).unwrap().get("counts").is_none());
        reply["hashes"] = json!(["a", "c"]);
        assert!(check(reply).is_err());
    }
}

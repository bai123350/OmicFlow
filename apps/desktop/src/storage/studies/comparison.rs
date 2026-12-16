use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Comparison {
    version: u8,
    groups: [String; 2],
    unit: String,
    sizes: [u32; 2],
    batches: u32,
    matrix_sha256: String,
    samples_sha256: String,
    table_sha256: String,
    points: Vec<Point>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Point {
    row: usize,
    feature: String,
    means: [f64; 2],
    variances: [f64; 2],
    effect: f64,
    se: f64,
}

fn label(s: &str) -> bool {
    !s.is_empty() && s.trim() == s && s.chars().count() <= 128 && !s.chars().any(char::is_control)
}

fn close(a: f64, b: f64) -> bool {
    a.is_finite() && b.is_finite() && (a - b).abs() <= 1e-10_f64.max(1e-9 * a.abs().max(b.abs()))
}

// The Linux helper independently re-reads both CSV files. Check the returned
// sufficient statistics and the exact mapping to metrics.csv before plotting.
pub(crate) fn valid_comparison(data: &Value, metrics: &BTreeMap<String, f64>) -> bool {
    let Ok(c) = serde_json::from_value::<Comparison>(data.clone()) else {
        return false;
    };
    let [a, b] = c.sizes;
    let mut features = BTreeSet::new();
    if c.version != 1
        || !label(&c.unit)
        || c.groups[0] >= c.groups[1]
        || !c.groups.iter().all(|s| label(s))
        || a.min(b) < 2
        || u64::from(a) + u64::from(b) > 4096
        || !(1..=a.min(b)).contains(&c.batches)
        || !(1..=16).contains(&c.points.len())
        || [&c.matrix_sha256, &c.samples_sha256, &c.table_sha256]
            .iter()
            .any(|s| {
                s.len() != 64
                    || !s
                        .bytes()
                        .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
            })
    {
        return false;
    }
    for (i, p) in c.points.iter().enumerate() {
        if p.row != i + 2
            || !label(&p.feature)
            || !features.insert(&p.feature)
            || p.variances.iter().any(|v| !v.is_finite() || *v < 0.)
            || !close(p.means[1] - p.means[0], p.effect)
            || p.se < 0.
            || !close(
                (p.variances[0] / a as f64 + p.variances[1] / b as f64).sqrt(),
                p.se,
            )
        {
            return false;
        }
    }
    let expected = [
        ("comparison_version", 1.),
        ("features", c.points.len() as f64),
        ("n_a", a as f64),
        ("n_b", b as f64),
        ("effect", c.points[0].effect),
        ("se", c.points[0].se),
    ];
    expected.len() == metrics.len()
        && expected
            .iter()
            .all(|(k, v)| metrics.get(*k).is_some_and(|n| close(*n, *v)))
}

#[test]
fn chart_has_a_verified_row_direction_and_denominator() {
    use serde_json::json;
    let mut c = json!({"version":1,"unit":"C","sizes":[2,2],"batches":1,"groups":["A","B"],
        "matrix_sha256":"a".repeat(64),"samples_sha256":"b".repeat(64),"table_sha256":"c".repeat(64),
        "points":[{"feature":"day","row":2,"means":[2,5],"variances":[1,1],"effect":3,"se":1}]});
    let m = serde_json::from_value(
        json!({"comparison_version":1,"features":1,"n_a":2,"n_b":2,"effect":3,"se":1}),
    )
    .unwrap();
    assert!(valid_comparison(&c, &m));
    for (field, value) in [
        ("row", json!(3)),
        ("effect", json!(-3)),
        ("se", json!(0)),
        ("means", json!([5, 2])),
    ] {
        let mut bad = c.clone();
        bad["points"][0][field] = value;
        assert!(!valid_comparison(&bad, &m));
    }
    c["sizes"] = json!([2, 3]);
    assert!(!valid_comparison(&c, &m));
}

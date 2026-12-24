//! Translate a researcher's transcription of an example into exact assertions.
//! No repository is fetched. A commit and the registered entry script's digest
//! are separate pieces of provenance that the researcher must compare.
use super::*;
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Case {
    pub input: String,
    pub expected: String,
    pub sha256: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Input {
    paper: String,
    pub(super) repository: String,
    pub(super) commit: String,
    dependencies: String,
    pub recipe: Recipe,
    pub params: BTreeMap<String, String>,
    pub timeout_seconds: u32,
    pub(super) sample: Case,
    pub(super) trial: Option<Case>,
}

#[derive(Serialize)]
pub(super) struct Assertion {
    pub name: String,
    target: f64,
    tolerance: f64,
    unit: String,
}

fn line(s: &str, max: usize) -> bool {
    !s.is_empty() && s.trim() == s && s.len() <= max && !s.chars().any(char::is_control)
}

fn github(s: &str) -> bool {
    let Some((owner, repo)) = s
        .strip_prefix("https://github.com/")
        .and_then(|v| v.split_once('/'))
    else {
        return false;
    };
    let valid = |c: u8| c.is_ascii_alphanumeric() || c == b'-';
    !owner.is_empty()
        && owner.len() <= 39
        && !owner.starts_with('-')
        && !owner.ends_with('-')
        && owner.bytes().all(valid)
        && !matches!(repo, "" | "." | "..")
        && repo.len() <= 100
        && repo.bytes().all(|c| valid(c) || b"._".contains(&c))
}

pub(super) fn parse(text: &str) -> Result<Vec<Assertion>, String> {
    const FORMAT: &str =
        "请每行填写「指标名 = 数值 ± 绝对容差 单位」，容差省略时按 0 校验。指标名不能重复。";
    if text.len() > 8192 {
        return Err(FORMAT.into());
    }
    let mut names = BTreeSet::new();
    let mut assertions = vec![];
    for row in text.lines().map(str::trim).filter(|s| !s.is_empty()) {
        let (name, expr) = row.split_once('=').ok_or(FORMAT)?;
        let name = name.trim();
        if !line(name, 256) || !names.insert(name) {
            return Err(FORMAT.into());
        }
        let mut parts = expr.split_whitespace().peekable();
        let number = |s: Option<&str>| {
            s.and_then(|n| n.parse::<f64>().ok())
                .filter(|n| n.is_finite())
                .ok_or(FORMAT)
        };
        let target = number(parts.next())?;
        let tolerance = if matches!(parts.peek(), Some(&"±") | Some(&"+/-")) {
            parts.next();
            number(parts.next())?
        } else {
            0.0
        };
        let unit = parts.collect::<Vec<_>>().join(" ");
        if tolerance < 0.0 || !line(&unit, 128) || unit.contains(['=', '±']) || unit.contains("+/-")
        {
            return Err(FORMAT.into());
        }
        assertions.push(Assertion {
            name: name.into(),
            target,
            tolerance,
            unit,
        });
    }
    if !(1..=16).contains(&assertions.len()) {
        return Err("每组需要 1 至 16 个指标。".into());
    }
    Ok(assertions)
}

impl Input {
    pub fn draft(&self) -> Result<Value, String> {
        let r = &self.recipe;
        r.validate()?;
        if !line(&self.paper, 2048)
            || !github(&self.repository)
            || self.commit.len() != 40
            || !self.commit.bytes().all(|b| b.is_ascii_hexdigit())
            || self.commit.bytes().all(|b| b == b'0')
            || !line(&self.dependencies, 2048)
        {
            return Err("请填写论文和结果位置、https://github.com/所有者/仓库、完整的 40 位提交 SHA 和依赖要求。".into());
        }
        let check = |case: &Case| {
            r.check_selection(&case.input, &self.params, self.timeout_seconds)?;
            if (!case.sha256.is_empty() && !transport::digest(&case.sha256))
                || r.environment_lock
                    .as_ref()
                    .is_some_and(|lock| case.sha256 != lock.inputs[&case.input])
            {
                return Err("输入 SHA-256 格式不正确或与环境锁不符。".into());
            }
            parse(&case.expected)
        };
        let sample = check(&self.sample)?;
        let trial = self.trial.as_ref().map(check).transpose()?;
        if let Some(t) = &self.trial {
            if t.sha256.is_empty()
                || t.sha256 == self.sample.sha256
                || r.inputs[&t.input] == r.inputs[&self.sample.input]
            {
                return Err("复现实验须另选正式数据，并提供不同于样例的正式数据 SHA-256。".into());
            }
        }
        let runtime = if r.script.to_ascii_lowercase().ends_with(".py") {
            "Python"
        } else {
            "Rscript"
        };
        let draft = json!({
            "sample":sample,"trial":trial,
            "runtime":runtime,"entry":r.script,
            "repository_revision":format!("{}/commit/{}",self.repository,self.commit),
            "inputs":[r.inputs[&self.sample.input], "params.json"],
            "trial_input":self.trial.as_ref().map(|t|&r.inputs[&t.input]),
            "outputs":["metrics.csv"],"dataset_output":r.dataset_output,
            "dependencies":self.dependencies,
            "environment":r.environment_lock.as_ref().map(|lock|&lock.sha256)
        });
        if crate::models::contains_provider_key(&draft.to_string()) {
            return Err("方法模板不能包含凭据。".into());
        }
        Ok(draft)
    }
}

pub(super) fn assess(
    receipt: &Value,
    expected: &[Assertion],
    hash: &str,
    sample: Option<&str>,
) -> &'static str {
    let actual = receipt["input_sha256"].as_str();
    if !hash.is_empty() && actual != Some(hash) {
        return "wrong_input";
    }
    if sample.is_some() && sample == actual {
        return "same_input";
    }
    let mut mismatch = false;
    for a in expected {
        let Some(value) = receipt["metrics"][&a.name].as_f64() else {
            return "incomplete";
        };
        let delta = (value - a.target).abs();
        // Subtraction inherits rounding from both operands, not just their
        // (often much smaller) difference. Keep zero and sub-ULP checks strict.
        let rounding = f64::EPSILON * value.abs().max(a.target.abs()).max(delta);
        if !delta.is_finite()
            || (delta > a.tolerance && (a.tolerance < rounding || delta - a.tolerance > rounding))
        {
            mismatch = true;
        }
    }
    if mismatch {
        "outside"
    } else {
        "passed"
    }
}

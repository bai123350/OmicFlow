use super::*;
use std::collections::HashSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Citation {
    id: usize,
    quote: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hypothesis {
    explanation: String,
    prediction: String,
    evidence: Vec<Citation>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Test {
    input: String,
    params: BTreeMap<String, String>,
    metric: String,
    ranges: [Interval; 2],
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assessment {
    name: String,
    reason: String,
    test: Option<Test>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    explanations: Vec<Hypothesis>,
    assessments: Vec<Assessment>,
    missing: Vec<String>,
}

fn text(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 4096
        && value.chars().any(char::is_alphanumeric)
        && !value.chars().any(|c| c.is_control() && !c.is_whitespace())
}
fn normalized(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
fn explanation(h: Hypothesis, sources: &[Evidence]) -> Result<Explanation, String> {
    if !text(&h.explanation)
        || !text(&h.prediction)
        || h.evidence.is_empty()
        || h.evidence.len() > 8
    {
        return Err("每种解释需要可观察预测和可核对的原文依据。".into());
    }
    let mut cited = HashSet::new();
    let mut evidence = Vec::new();
    for c in h.evidence {
        let src =
            c.id.checked_sub(1)
                .and_then(|i| sources.get(i))
                .ok_or("解释引用了当前资料之外的编号。")?;
        let quote = c.quote.trim();
        if !text(quote)
            || src.role == Some(literature::Role::Incomparable)
            || !models::contains_paper_quote(&src.quote, quote)
            || (src.kind == "experiment" && src.quote != quote)
            || !cited.insert((c.id, quote.to_owned()))
        {
            return Err("解释引文无法从指定的观测或来源中逐字核对。".into());
        }
        evidence.push(Evidence {
            quote: quote.into(),
            ..src.clone()
        });
    }
    Ok(Explanation {
        explanation: h.explanation,
        prediction: h.prediction,
        evidence,
    })
}
impl Interval {
    fn valid(&self) -> bool {
        (self.min.is_some() || self.max.is_some())
            && self.min.into_iter().chain(self.max).all(f64::is_finite)
            && !matches!((self.min,self.max),(Some(a),Some(b)) if a>b)
    }
    fn before(&self, other: &Self) -> bool {
        matches!((self.max,other.min),(Some(a),Some(b)) if a<b)
    }
    fn describe(&self, name: &str) -> String {
        match (self.min, self.max) {
            (Some(a), Some(b)) if a == b => format!("{name} = {a}"),
            (Some(a), Some(b)) => format!("{a} ≤ {name} ≤ {b}"),
            (Some(a), None) => format!("{name} ≥ {a}"),
            (None, Some(b)) => format!("{name} ≤ {b}"),
            (None, None) => unreachable!("validated finite-sided range"),
        }
    }
}
fn select(recipe: &Recipe, test: Test, reason: &str, m: &Material) -> Result<Selection, String> {
    recipe.check_selection(&test.input, &test.params, recipe.max_seconds)?;
    if let Some(base) = &m.baseline {
        records::baseline_input(base, recipe, &test.input, &test.params)?;
    }
    if !m
        .metrics
        .get(&(recipe.name.clone(), test.input.clone()))
        .is_some_and(|names| names.contains(&test.metric))
    {
        return Err("区分指标没有在此脚本版本和输入的成功回执中出现过。".into());
    }
    let [a, b] = &test.ranges;
    if !a.valid() || !b.valid() || !(a.before(b) || b.before(a)) {
        return Err("两种预测须给出有效且不相交的闭区间。".into());
    }
    Ok(Selection {
        recipe: recipe.clone(),
        timeout_seconds: recipe.max_seconds,
        input: test.input,
        params: test.params,
        metric: test.metric.clone(),
        expectations: [a.describe(&test.metric), b.describe(&test.metric)],
        ranges: test.ranges,
        baseline_id: m.baseline.as_ref().map(|r| r.run_id.clone()),
        reason: reason.into(),
    })
}
pub(super) fn build(
    project: &str,
    session: i64,
    id: &str,
    phenomenon: &str,
    m: &Material,
    raw: &str,
) -> Result<Plan, String> {
    if raw.len() > 96 * 1024 || models::contains_provider_key(raw) {
        return Err("竞争假设响应过长或包含凭据。".into());
    }
    let response: Response =
        serde_json::from_str(raw).map_err(|_| "模型返回的竞争假设格式无效，请重试。")?;
    if !matches!(response.explanations.len(), 0 | 2)
        || response.missing.len() > 12
        || !response.missing.iter().all(|s| text(s))
    {
        return Err("须给出两种可验证解释，或说明缺少的具体观测。".into());
    }
    let explanations = response
        .explanations
        .into_iter()
        .map(|h| explanation(h, &m.sources))
        .collect::<Result<Vec<_>, _>>()?;
    if let [a, b] = explanations.as_slice() {
        if normalized(&a.explanation) == normalized(&b.explanation)
            || normalized(&a.prediction) == normalized(&b.prediction)
        {
            return Err("两种解释及其可观察预测必须有所区别。".into());
        }
    }
    if response.assessments.len() != m.recipes.len() {
        return Err("模型没有逐项评估本次提供的登记计算。".into());
    }
    let mut names = HashSet::new();
    let mut selected: Option<Selection> = None;
    let mut alternatives = Vec::new();
    let mut selected_unknown = true;
    for a in response.assessments {
        let recipe = m
            .recipes
            .iter()
            .find(|r| r.name == a.name)
            .ok_or("模型选择了未登记的计算。")?;
        if !names.insert(a.name.clone()) || !text(&a.reason) {
            return Err("候选计算重复或理由缺失。".into());
        }
        let mut reading = None;
        let mut eligible = false;
        if let Some(test) = a.test {
            if explanations.len() != 2 {
                return Err("缺少两种具体预测，不能选择区分实验。".into());
            }
            let choice = select(recipe, test, &a.reason, m)?;
            let evaluation = m.limits.assess(&choice);
            eligible = evaluation.eligible();
            let unknown = evaluation.resolution == measurement::Resolution::Unknown;
            reading = Some(evaluation);
            if eligible
                && selected.as_ref().is_none_or(|s| {
                    (unknown, choice.timeout_seconds, &choice.recipe.name)
                        < (selected_unknown, s.timeout_seconds, &s.recipe.name)
                })
            {
                selected_unknown = unknown;
                selected = Some(choice);
            }
        }
        alternatives.push(Alternative {
            name: a.name,
            max_seconds: recipe.max_seconds,
            reason: a.reason,
            eligible,
            reading,
        });
    }
    let mut missing = response.missing;
    if selected.is_none() && alternatives.iter().any(|a| a.reading.is_some()) {
        missing.push(
            "已有预测的实验均未通过步长或时限检查。请核对读数精度、另选可行方案或补充观测。".into(),
        );
    }
    if selected.is_none() && missing.is_empty() {
        return Err("没有能区分预测的计算，应说明缺少的观测或计算。".into());
    }
    alternatives.sort_by_key(|a| {
        (
            !a.eligible,
            a.reading
                .as_ref()
                .is_none_or(|r| r.resolution != measurement::Resolution::Distinct),
            a.max_seconds,
            a.name.clone(),
        )
    });
    Ok(Plan {
        plan_id: id.into(),
        project: project.into(),
        session_id: session,
        phenomenon: phenomenon.into(),
        baseline_id: m.baseline.as_ref().map(|r| r.run_id.clone()),
        explanations,
        selected,
        alternatives,
        missing,
        limits: m.limits.clone(),
        literature: Some(
            m.sources
                .iter()
                .filter(|s| s.kind == "literature")
                .cloned()
                .collect(),
        ),
    })
}

//! Freeze prospective comparisons before collecting a later measurement.
use super::*;

fn recorded_unit<'a>(receipt: &'a Value, metric: &str) -> Option<&'a str> {
    receipt
        .get("units")
        .and_then(|map| map.get(metric))
        .and_then(Value::as_str)
        .or_else(|| {
            (metric == "effect")
                .then(|| receipt["comparison"]["unit"].as_str())
                .flatten()
        })
        .or_else(|| receipt["unit"].as_str())
        .filter(|s| field(s, 128))
}

pub(super) fn unit<'a>(receipt: &'a Value, metric: &str) -> &'a str {
    recorded_unit(receipt, metric).unwrap_or("原始数值")
}

pub(in crate::storage::studies) fn metric_text(
    receipt: &Value,
    metric: &str,
    value: &Value,
) -> String {
    match recorded_unit(receipt, metric) {
        Some(unit) => format!("{value} {unit}"),
        None => value.to_string(),
    }
}

fn numeric(receipt: &Value, key: &str) -> Option<f64> {
    receipt["metrics"]
        .get(key)?
        .as_f64()
        .filter(|n| n.is_finite())
}

/// Validate the archived run itself. Callers still check archive integrity,
/// notices and superseding versions before offering it as current evidence.
pub(in crate::storage::studies) fn analysis_ready(d: &Value) -> bool {
    let r = &d["receipt"];
    let lock = &d["recipe"]["environment_lock"];
    d["pending"] != true
        && r["status"] == "succeeded"
        && fingerprint(&r["input_sha256"]).is_some()
        && (d["expected_input_sha256"].is_null() || r["input_sha256"] == d["expected_input_sha256"])
        && fingerprint(&r["script_sha256"]).is_some()
        && r["script_sha256"] == d["recipe"]["script_sha256"]
        && (lock.is_null()
            || (fingerprint(&lock["sha256"]).is_some()
                && lock["sha256"] == r["environment"]["sha256"]))
}

fn string(v: &Value) -> String {
    v.as_str().unwrap_or("").trim().chars().take(512).collect()
}

fn add_gap(p: &mut Value, s: &str) {
    p["gaps"].as_array_mut().unwrap().push(json!(s));
}

fn set_metric(p: &mut Value, d: &Value, selection: &Value, metric: &str) {
    let r = &d["receipt"];
    p["metric"] = json!(metric);
    p["unit"] = json!(unit(r, metric));
    // A hypothesis may deliberately change the baseline's parameters.
    p["input"] = selection["input"].clone();
    p["params"] = selection["params"].clone();
    p["input_sha256"] = r["input_sha256"].clone();
    p["script_sha256"] = r["script_sha256"].clone();
    p["environment_sha256"] = r["environment"]["sha256"].clone();
    p["companions"] = r["companions"].clone();
    if p["environment_sha256"].is_null() {
        add_gap(p, "原环境未锁定，只能对照已留存的数值，不能认定环境复现。");
    }
    if p["unit"] == "原始数值" {
        add_gap(p, "回执没有记录单位，不能跨测量口径解释。");
    }
}

// Automatic pairing deliberately excludes the output value, server name and
// run ID. A changed result must not cause us to select a different comparator.
pub(super) fn repeat_key(d: &Value) -> Option<String> {
    let r = &d["receipt"];
    if !analysis_ready(d)
        || !d["params"].is_object()
        || !d["input"].is_string()
        || fingerprint(&d["recipe"]["environment_lock"]["sha256"]).is_none()
    {
        return None;
    }
    let contract = json!([
        d["recipe"]["name"],
        d["input"],
        d["params"],
        r["script_sha256"],
        r["input_sha256"],
        r["companions"],
        r["environment"]["sha256"]
    ]);
    Some(format!("{:x}", Sha256::digest(contract.to_string())))
}

fn repeat(p: &mut Value, d: &Value) {
    let r = &d["receipt"];
    p["controls"] = json!([
        "核对输入与伴随文件、代码、参数和环境指纹。",
        "比较同一单位的原始数值。复算不构成独立验证。"
    ]);
    if !analysis_ready(d) {
        add_gap(p, "缺少成功且指纹匹配的分析回执。");
        return;
    }
    let priority = ["effect", "difference", "mean_difference"];
    let key = priority
        .into_iter()
        .find(|key| numeric(r, key).is_some())
        .or_else(|| {
            r["metrics"]
                .as_object()?
                .keys()
                .map(String::as_str)
                .find(|key| numeric(r, key).is_some() && field(key, 128))
        });
    let Some(key) = key else {
        add_gap(p, "本次回执没有可对照的数值指标。");
        return;
    };
    set_metric(p, d, d, key);
    p["rule"] = json!("exact");
    p["repeat_key"] = json!(repeat_key(d));
    p["tolerance"] = json!(0);
    p["evidence"][0]["locator"] = json!(format!("receipt.metrics.{key}"));
    p["expected"] = r["metrics"][key].clone();
    p["predictions"] = json!([
        format!("复算的 {key} 等于 {}。", p["expected"]),
        format!("复算的 {key} 与原值不同。")
    ]);
    p["summary"] = json!(format!(
        "已固定 {key} 的精确复算条件。等待符合条件的后续结果。"
    ));
}

fn literature(p: &mut Value, d: &Value) {
    let rows = d["evidence"]["claims"].as_array();
    let statuses = d["assessment"]["claims"].as_array();
    let mut conflicts = 0;
    let mut incomplete = 0;
    for (i, _) in rows.into_iter().flatten().enumerate() {
        let Some(s) = statuses.and_then(|ss| ss.get(i)) else {
            incomplete += 1;
            continue;
        };
        if s["contrary_source_ids"]
            .as_array()
            .is_some_and(|ids| !ids.is_empty())
        {
            conflicts += 1
        }
        if s["supporting_source_ids"]
            .as_array()
            .is_none_or(Vec::is_empty)
            || s["atoms"].as_array().is_some_and(|atoms| {
                atoms
                    .iter()
                    .any(|a| a["matched_entries"].as_array().is_none_or(Vec::is_empty))
            })
            || ["truncated_source_ids", "missing_source_ids"]
                .iter()
                .any(|key| s[key].as_array().is_some_and(|ids| !ids.is_empty()))
        {
            incomplete += 1;
        }
    }
    if rows.is_none_or(Vec::is_empty) {
        add_gap(p, "当前回执没有可逐句对照的主张。")
    }
    if incomplete > 0 || d["assessment"]["uncovered"] == true {
        add_gap(p, "部分判断缺少完整原句，优先补足原文和适用条件。")
    }
    if conflicts > 0 {
        add_gap(p, "有反向引文，需按原判断分别核实。")
    }
    p["controls"] = json!([
        "按来源编号核对原文、条件、方向和单位。",
        "核对多篇报道是否使用同一批数据。"
    ]);
    p["predictions"] = json!([
        "独立材料中仍可定位同方向的证据。",
        "方向不一致，或仅在不同条件下成立。"
    ]);
    p["summary"] = json!(format!(
        "已登记文献复核任务。{} 条判断标有相反证据。待查原文及数据来源。",
        conflicts
    ));
}

fn discovery(p: &mut Value, d: &Value) {
    if d["status"] == "interrupted" {
        add_gap(p, "本次检索中断，未获得完整来源回执。");
        p["summary"] = json!("检索中断，无法评估数据可用性。");
        return;
    }
    let mut matched = 0;
    let mut overlap = 0;
    for row in d["datasets"].as_array().into_iter().flatten() {
        if row["eligibility"] == "exploratory" {
            matched += 1
        }
        if row["independence"] == "overlap" {
            overlap += 1
        }
    }
    if matched == 0 {
        add_gap(p, "尚无通过探索性检查的输入。目录或链接不能用于验证。")
    }
    if overlap > 0 {
        add_gap(p, "存在样本重叠，不能重复计为独立来源。")
    }
    if d["searches"].as_array().is_some_and(|ss| {
        ss.iter()
            .any(|s| !matches!(s["status"].as_str(), Some("ok" | "empty")))
    }) {
        add_gap(p, "部分检索未完成，需保留未覆盖的范围。");
    }
    p["predictions"] = json!([
        "合格且独立的数据可检验同一问题。",
        "数据重叠或设计不可比，无法据此验证。"
    ]);
    p["controls"] = json!([
        "校验数据版本、访问权及输入指纹。",
        "检查样本重叠、分组、批次与单位。"
    ]);
    p["summary"] = json!(format!(
        "记录到 {matched} 项可探索数据，{overlap} 项有重叠。尚未完成独立验证。"
    ));
}

fn attach(p: &mut Value, edge: Value) {
    let refs = p["evidence"].as_array_mut().unwrap();
    if !refs.contains(&edge) {
        refs.push(edge);
    }
}

fn hypotheses(scope: &Scope<'_>, p: &mut Value, v: &Version) -> Result<(), String> {
    let d = &v.data;
    let selected = &d["selected"];
    let explanations = d["explanations"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    p["explanations"] = json!(explanations
        .iter()
        .map(|h| string(&h["explanation"]))
        .collect::<Vec<_>>());
    p["predictions"] = json!(explanations
        .iter()
        .map(|h| string(&h["prediction"]))
        .collect::<Vec<_>>());
    p["controls"] = json!([
        "在留存的两组预测区间之间进行比较。",
        "只用计划登记后产生的观测，区间外的结果不强行归入任一解释。"
    ]);
    if let Some(missing) = d["missing"].as_array() {
        for item in missing.iter().take(12) {
            add_gap(p, &string(item));
        }
    }
    let mut unresolved = false;
    for citation in explanations
        .iter()
        .flat_map(|h| h["evidence"].as_array().into_iter().flatten())
    {
        let reference = citation["reference"].as_str().unwrap_or("");
        let quote = citation["quote"].as_str().unwrap_or("");
        let edge = match citation["kind"].as_str() {
            Some("experiment") => scope
                .latest_before("analysis", reference, v.id)?
                .and_then(|r| {
                    let metrics = r.data["receipt"]["metrics"].as_object()?;
                    let key = metrics
                        .iter()
                        .find(|(key, m)| format!("{key} = {m}") == quote)?
                        .0;
                    Some(link(&r, &format!("receipt.metrics.{key}")))
                }),
            Some("literature") => {
                let source = reference
                    .rsplit_once('/')
                    .and_then(|(origin, n)| Some((origin, n.parse::<usize>().ok()?)));
                if let Some((origin, id)) = source {
                    scope
                        .latest_before("literature", origin, v.id)?
                        .and_then(|r| {
                            let mut matched = r.data["evidence"]["sources"]
                                .as_array()?
                                .iter()
                                .filter(|x| x["id"] == id);
                            let row = matched.next()?;
                            if matched.next().is_some()
                                || !crate::models::contains_paper_quote(
                                    row["text"].as_str()?,
                                    quote,
                                )
                            {
                                return None;
                            }
                            let mut edge = link(&r, &format!("evidence.sources[{id}]"));
                            edge["source_id"] = json!(id);
                            edge["quote"] = json!(quote);
                            Some(edge)
                        })
                } else {
                    None
                }
            }
            Some("observation") => {
                add_gap(p, "现象描述仅作为提问背景，尚无独立观测。");
                continue;
            }
            _ => None,
        };
        if let Some(edge) = edge {
            attach(p, edge)
        } else {
            unresolved = true;
        }
    }
    if unresolved {
        add_gap(p, "部分原始依据无法在当前课题定位，不能自动评价。");
        return Ok(());
    }
    let Some(metric) = selected["metric"].as_str().filter(|s| field(s, 128)) else {
        add_gap(p, "缺少预先指定的区分指标。");
        return Ok(());
    };
    if explanations.len() != 2 || !observations::disjoint(&selected["ranges"]) {
        add_gap(p, "需要两条预测及不相交的有效区间。");
        return Ok(());
    }
    let Some(baseline) = selected["baseline_id"].as_str() else {
        add_gap(p, "未绑定基线输入，保留预测区间供回查。");
        return Ok(());
    };
    let Some(run) = scope.latest_before("analysis", baseline, v.id)? else {
        add_gap(p, "此课题没有对应的基线。");
        return Ok(());
    };
    if !analysis_ready(&run.data)
        || run.data["recipe"]["script_sha256"] != selected["recipe"]["script_sha256"]
        || selected["input"] != run.data["input"]
        || numeric(&run.data["receipt"], metric).is_none()
    {
        add_gap(p, "基线数据、脚本或目标指标无法核实。");
        return Ok(());
    }
    attach(p, link(&run, &format!("receipt.metrics.{metric}")));
    set_metric(p, &run.data, selected, metric);
    p["rule"] = json!("intervals");
    p["ranges"] = selected["ranges"].clone();
    p["summary"] = json!(format!(
        "已归档对 {metric} 的两种区间预测，等待可比较的观测。"
    ));
    Ok(())
}

pub(super) fn generate(scope: &Scope<'_>, v: &Version) -> Result<Option<Version>, String> {
    if unavailable(v)
        || v.data["pending"] == true
        || (v.kind == "analysis"
            && (v.data["receipt"].is_null() || v.data["receipt"]["status"] == "running"))
    {
        return Ok(None);
    }
    let d = &v.data;
    let name = [&d["question"], &d["phenomenon"], &d["recipe"]["name"]]
        .into_iter()
        .map(string)
        .find(|s| !s.is_empty())
        .unwrap_or_else(|| format!("记录 v{}", v.id));
    let mut p = json!({"question":format!("验证计划 · {name}"),"summary":"缺少可用于比较的完整信息，暂不判定。",
        "predictions":[],"controls":[],"gaps":[],"evidence":[link(v,"$")],"rule":"descriptive"});
    match v.kind.as_str() {
        "literature" => literature(&mut p, d),
        "analysis" => repeat(&mut p, d),
        "discovery" => discovery(&mut p, d),
        "hypothesis" => hypotheses(scope, &mut p, v)?,
        _ => return Ok(None),
    }
    let origin = format!("validation/{}", v.id);
    if let Some(previous) = scope.latest_before("validation", &origin, i64::MAX)? {
        return Ok(Some(previous));
    }
    p["registered_at"] = json!(chrono::Utc::now());
    let plan = scope.save("validation", v.session, &origin, p)?;
    Ok(Some(plan))
}

use super::*;
use chrono::{DateTime, Utc};
use std::{io::Read, path::Path};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Supersedes {
    version: i64,
    digest: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Reading {
    plan: i64,
    plan_sha256: String,
    supersedes: Option<Supersedes>,
    source: String,
    observed_at: String,
    metric: String,
    unit: String,
    value: serde_json::Number,
    qc: String,
    input: Option<String>,
    #[serde(default)]
    params: Value,
    input_sha256: Option<String>,
    script_sha256: Option<String>,
    environment_sha256: Option<String>,
    #[serde(default)]
    companions: Value,
}

pub(super) fn template(plan: &Version) -> Value {
    let p = &plan.data;
    json!({"plan":plan.id,"plan_sha256":plan.digest,"supersedes":null,"source":null,"observed_at":null,"metric":p["metric"],
      "unit":p["unit"],"value":null,"qc":null,"input":p["input"],"params":p["params"],
      "input_sha256":p["input_sha256"],"script_sha256":p["script_sha256"],
      "environment_sha256":p["environment_sha256"],"companions":p["companions"]})
}

fn bounds(range: &Value) -> Option<(f64, f64)> {
    let bound = |key: &str, default: f64| {
        let n = &range[key];
        if n.is_null() {
            Some(default)
        } else {
            n.as_f64().filter(|n| n.is_finite())
        }
    };
    let lo = bound("min", f64::NEG_INFINITY)?;
    let hi = bound("max", f64::INFINITY)?;
    (lo <= hi && (lo.is_finite() || hi.is_finite())).then_some((lo, hi))
}

pub(super) fn disjoint(ranges: &Value) -> bool {
    if ranges.as_array().is_none_or(|r| r.len() != 2) {
        return false;
    }
    matches!((bounds(&ranges[0]),bounds(&ranges[1])),(Some((a,b)),Some((x,y))) if b<x || y<a)
}

fn compare(p: &Value, value: &Value) -> (&'static str, &'static str) {
    let Some(v) = value
        .as_f64()
        .filter(|n| n.is_finite() && n.abs() < 9_007_199_254_740_992.0)
    else {
        return ("inconclusive", "数值超出可靠比较范围。");
    };
    match p["rule"].as_str() {
        Some("exact") if p["expected"].as_f64().is_some() => {
            if p["expected"].as_f64() == Some(v) {
                ("matched", "与预先登记的数值相同。")
            } else {
                ("diverged", "与预先登记的数值不符，需核查复算条件。")
            }
        }
        Some("intervals") if disjoint(&p["ranges"]) => {
            let included =
                |i: usize| bounds(&p["ranges"][i]).is_some_and(|(lo, hi)| lo <= v && v <= hi);
            if included(0) {
                ("first", "落入第一种预测区间，不符合第二种预测。")
            } else if included(1) {
                ("second", "落入第二种预测区间，不符合第一种预测。")
            } else {
                (
                    "neither",
                    "不在任一预测区间内。请复核测量质量和单位，保留原预测并考虑其他解释。",
                )
            }
        }
        _ => ("inconclusive", "没有可核对的预设条件。"),
    }
}

// A match is a numerical comparison only. External metadata is self-reported.
fn evaluate(plan: &Version, record: &mut Value, block: Option<&str>) {
    let p = &plan.data;
    let source = if record["type"] == "external" {
        "导入文件所述"
    } else {
        "运行回执记录"
    };
    let mismatch = [
        "metric",
        "unit",
        "input",
        "params",
        "input_sha256",
        "script_sha256",
        "environment_sha256",
        "companions",
    ]
    .iter()
    .find(|key| record[**key] != p[**key]);
    let (status, why) = if let Some(reason) = block {
        ("inconclusive", reason.to_owned())
    } else if (record["type"] == "external" || !record["qc"].is_null()) && record["qc"] != "pass" {
        ("inconclusive", "质控未通过或未知。".into())
    } else if p["input"].as_str().is_none_or(|s| s.trim().is_empty()) || !p["params"].is_object() {
        ("inconclusive", "原计划未固定输入别名和参数。".into())
    } else if let Some(key) = mismatch {
        ("inconclusive", format!("{key} 缺失或与计划不一致。"))
    } else {
        let (status, why) = compare(p, &record["value"]);
        (status, why.into())
    };
    record["question"] = json!(format!("观测对照 · 计划 v{}", plan.id));
    record["status"] = json!(status);
    record["summary"] = json!(format!(
        "{source}，{why}只对照本次记录，不能证明独立验证成立。"
    ));
}

fn read_file(project: &str, name: &str) -> Result<(Reading, String), String> {
    const MAX: u64 = 65536;
    if !kagent_core::agent::research::valid_folder_name(name)
        || name.len() > 255
        || !name.to_ascii_lowercase().ends_with(".json")
        || !Path::new(project).is_absolute()
    {
        return Err("请使用项目根目录内的普通 JSON 文件名。".into());
    }
    let file = crate::project_context::open_regular_project_file(&Path::new(project).join(name))
        .map_err(|_| "无法读取项目内的观测文件。")?;
    let meta = file.metadata().map_err(|_| "无法检查观测文件。")?;
    if !meta.is_file() || meta.len() > MAX {
        return Err("观测文件须是 64 KiB 内的普通文件。".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "无法读取观测文件。")?;
    if bytes.len() as u64 != meta.len() {
        return Err("观测文件已经变化，请重试。".into());
    }
    let fingerprint = format!("{:x}", Sha256::digest(&bytes));
    let record: Reading = serde_json::from_slice(
        bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes),
    )
    .map_err(|_| "观测文件字段无效。请核对计划模板、来源、带时区的观测时间、数值与质控状态。")?;
    if !field(&record.source, 512)
        || !field(&record.metric, 128)
        || !field(&record.unit, 128)
        || !matches!(record.qc.as_str(), "pass" | "fail" | "unknown")
    {
        return Err("观测需要来源、指标、单位和 pass、fail 或 unknown 质控状态。".into());
    }
    Ok((record, fingerprint))
}

// Only an explicit correction of this exact version permits a replacement.
// Keep the old measurement in supersedes, outside the evidence supporting the
// new value. The correction notice is a separate, digest-checked citation.
fn correction(scope: &Scope<'_>, prior: &Version, target: &Supersedes) -> Result<Value, String> {
    if target.version != prior.id
        || target.digest != prior.digest
        || prior.data["type"] != "external"
    {
        return Err("supersedes 必须指向同一来源和时间的最新外部观测版本及其归档指纹。".into());
    }
    let mut stmt = scope
        .conn
        .prepare(
            "SELECT id FROM desktop_study_versions WHERE project=?1 AND study=?2 AND kind='notice'
         AND id>?3 AND CASE WHEN json_valid(body) THEN json_extract(body,'$.target') END=?3
         ORDER BY id DESC",
        )
        .map_err(db)?;
    let mut rows = stmt
        .query(params![scope.project, scope.study, prior.id])
        .map_err(db)?;
    let mut report = None;
    while let Some(row) = rows.next().map_err(db)? {
        let v = scope.load(row.get(0).map_err(db)?)?;
        if v.data["state"] != "corrected"
            || v.data["target_sha256"] != prior.digest
            || !v.data["source_id"].is_null()
        {
            return Err("原观测有撤回、反证或无法核实的变更记录，不能直接更正。".into());
        }
        report.get_or_insert_with(|| link(&v, "target"));
    }
    report.ok_or_else(|| "请先对原观测登记更正原因和来源。".into())
}

pub(super) fn import(scope: &Scope<'_>, session: i64, id: i64, file: &str) -> Result<(), String> {
    let plan = scope.load(id)?;
    if plan.kind != "validation"
        || scope.warning(&plan, None, 0)?.is_some()
        || !matches!(plan.data["rule"].as_str(), Some("exact" | "intervals"))
    {
        return Err("请选择有可核验数值预测且仍有效的计划。".into());
    }
    let (record, sha) = read_file(scope.project, file)?;
    if record.plan != id || record.plan_sha256 != plan.digest {
        return Err("观测对应的计划版本或指纹不符。".into());
    }
    let time =
        DateTime::parse_from_rfc3339(&record.observed_at).map_err(|_| "观测时间需要包含时区。")?;
    // The archive creation timestamp is separate metadata. Anchor the cut-off
    // in the hashed plan too, so changing that metadata cannot backdate it.
    let registered = plan.data["registered_at"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok());
    let created = DateTime::parse_from_rfc3339(&plan.created).map_err(|_| "计划时间无法核实。")?;
    if time > Utc::now() {
        return Err("观测时间晚于当前时间。".into());
    }
    let origin = format!(
        "observation/{id}/{:x}",
        Sha256::digest(json!([record.source.trim(), time.to_utc()]).to_string())
    );
    let mut evidence = vec![link(&plan, "rule")];
    if let Some(previous) = scope.latest_before("observation", &origin, i64::MAX)? {
        if previous.data["sha256"] == sha {
            return Ok(());
        }
        let target = record.supersedes.as_ref().ok_or("同一来源及时间已有不同记录。请先登记更正，在 supersedes 中填写原观测的 version 和 digest。")?;
        evidence.push(correction(scope, &previous, target)?);
    } else if record.supersedes.is_some() {
        return Err("此计划没有同一来源及时间的原始观测，无法更正。".into());
    }
    let mut body = serde_json::to_value(record).map_err(|_| "观测无法存档。")?;
    body["type"] = json!("external");
    body["file"] = json!(file);
    body["sha256"] = json!(sha);
    body["evidence"] = Value::Array(evidence);
    evaluate(
        &plan,
        &mut body,
        (time <= created || registered.is_none_or(|at| time <= at))
            .then_some("缺少更早的可核对预测，只能回顾性查看。"),
    );
    scope.save("observation", session, &origin, body)?;
    Ok(())
}

// An unlabelled rerun is paired only with the most recently registered plan
// for the same locked contract. A declared hypothesis or baseline always wins.
fn prior_repeat(scope: &Scope<'_>, d: &Value, first: i64) -> Result<Option<Version>, String> {
    let Some(key) = plans::repeat_key(d) else {
        return Ok(None);
    };
    let id=scope.conn.query_row(
        "SELECT id FROM desktop_study_versions WHERE project=?1 AND study=?2 AND kind='validation'
         AND id<?3 AND CASE WHEN json_valid(body) THEN json_extract(body,'$.repeat_key') END=?4
         ORDER BY id DESC LIMIT 1",
        params![scope.project,scope.study,first,key],|r|r.get(0)).optional().map_err(db)?;
    let Some(id) = id else { return Ok(None) };
    let plan = scope.load(id)?;
    if plan.data["rule"] != "exact" || scope.warning(&plan, None, 0)?.is_some() {
        return Ok(None);
    }
    let Some(parent) = plan.data["evidence"][0]["version"].as_i64() else {
        return Ok(None);
    };
    let source = scope.load(parent)?;
    Ok(
        (source.kind == "analysis" && plans::repeat_key(&source.data).as_ref() == Some(&key))
            .then_some(source),
    )
}

pub(super) fn automatic(scope: &Scope<'_>, v: &Version) -> Result<Option<Version>, String> {
    let d = &v.data;
    let receipt = &d["receipt"];
    if v.kind != "analysis" || receipt["status"] != "succeeded" {
        return Ok(None);
    }
    let first:i64=scope.conn.query_row(
        "SELECT min(id) FROM desktop_study_versions WHERE project=?1 AND study=?2 AND kind='analysis' AND session=?3 AND origin=?4",
        params![scope.project,scope.study,v.session,v.origin],|r|r.get(0)).map_err(db)?;
    let mut prior = scope.latest_before("hypothesis", &v.origin, v.id)?;
    let mut auto = false;
    if prior.is_none() {
        if let Some(id) = d["baseline_id"].as_str() {
            prior = scope.latest_before("analysis", id, v.id)?;
        } else if d["baseline_id"].is_null() {
            prior = prior_repeat(scope, d, first)?;
            auto = true;
        }
    }
    let Some(source) = prior else { return Ok(None) };
    let key = format!("validation/{}", source.id);
    let Some(plan) = scope.latest_before("validation", &key, v.id)? else {
        return Ok(None);
    };
    let Some(metric) = plan.data["metric"].as_str() else {
        return Ok(None);
    };
    let selected = if source.kind == "hypothesis" {
        &source.data["selected"]
    } else {
        &source.data
    };
    let observed = receipt["timeline"]
        .as_array()
        .and_then(|events| events.last())
        .filter(|e| e["stage"] == "succeeded")
        .and_then(|e| e["at_ms"].as_i64())
        .and_then(DateTime::<Utc>::from_timestamp_millis);
    let registered = plan.data["registered_at"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok());
    let blocked = if first <= plan.id
        || observed
            .zip(registered)
            .is_some_and(|(end, start)| end <= start)
    {
        Some("运行已先于计划登记，只能回顾性查看。")
    } else if scope.warning(&plan, None, 0)?.is_some() || scope.warning(v, None, 0)?.is_some() {
        Some("关联材料待核实。")
    } else if d["params"] != selected["params"] || d["input"] != selected["input"] {
        Some("运行参数或输入别名不符。")
    } else {
        None
    };
    let mut body = json!({
        "type":"receipt","plan":plan.id,"plan_sha256":plan.digest,"source":v.origin,
        "pairing":if auto{"locked_repeat"}else if source.kind=="hypothesis"{"hypothesis"}else{"declared_baseline"},
        "registration_version":first,"baseline_version":source.id,
        "repeat_key":plan.data["repeat_key"],"tolerance":plan.data["tolerance"],
        "metric":metric,"value":receipt["metrics"][metric],"unit":plans::unit(receipt,metric),
        "input":d["input"],"params":d["params"],
        "input_sha256":receipt["input_sha256"],"script_sha256":receipt["script_sha256"],
        "companions":receipt["companions"],"environment_sha256":receipt["environment"]["sha256"],
        "qc":receipt["qc"],
        "observed_at":observed,"archived_at":v.created,
        "evidence":[link(&plan,"rule"),link(v,&format!("receipt.metrics.{metric}"))]
    });
    evaluate(&plan, &mut body, blocked);
    if auto {
        body["summary"] = json!(format!(
            "自动匹配复算计划 v{}。{}",
            plan.id,
            body["summary"].as_str().unwrap_or("")
        ));
    }
    scope
        .save(
            "observation",
            v.session,
            &format!("observation/receipt/{}", v.id),
            body,
        )
        .map(Some)
}

//! Byte checks are independent of the registered script and of target tolerance.
use super::*;

pub(super) fn raw_url(input: &Input, path: &str) -> Result<reqwest::Url, String> {
    input.draft()?;
    if path.len() > 512
        || path.split('/').any(|p| {
            matches!(p, "" | "." | "..")
                || !p
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        })
    {
        return Err(
            "请填写仓库内的相对文件名，仅支持字母、数字、点、横线、下划线和目录分隔符 /。".into(),
        );
    }
    let slug = input
        .repository
        .strip_prefix("https://github.com/")
        .ok_or("仓库无效。")?;
    reqwest::Url::parse(&format!(
        "https://raw.githubusercontent.com/{slug}/{}/{path}",
        input.commit
    ))
    .map_err(|_| "无法构造公开文件地址。".into())
}

async fn entry(
    store: &ChatStore,
    p: String,
    s: i64,
    digest: String,
    path: String,
) -> Result<(reqwest::Url, String), String> {
    store
        .run(move |c| {
            init(&c, s)?;
            let record = read(&c, &p, s, &digest)?;
            Ok((
                raw_url(&record.input, &path)?,
                record.input.recipe.script_sha256,
            ))
        })
        .await
}

pub(super) async fn source(
    store: &ChatStore,
    p: String,
    s: i64,
    digest: String,
    path: String,
) -> Result<Value, String> {
    let expected = entry(store, p.clone(), s, digest.clone(), path.clone()).await?;
    let mut response = crate::research::sources::client()?
        .get(expected.0.clone())
        .send()
        .await
        .map_err(|_| "入口未核实，无法读取公开文件。")?;
    if response.status() != reqwest::StatusCode::OK || response.url() != &expected.0 {
        return Err("入口未核实，指定公开提交或文件不可用。".into());
    }
    let mut hash = Sha256::new();
    let mut size = 0;
    while let Some(bytes) = response
        .chunk()
        .await
        .map_err(|_| "入口未核实，读取中断。")?
    {
        size += bytes.len();
        if size > 4 * 1024 * 1024 {
            return Err("入口文件超过 4 MiB，未核实。".into());
        }
        hash.update(bytes);
    }
    if entry(store, p, s, digest, path).await? != expected {
        return Err("登记内容已变更。".into());
    }
    Ok(entry_result(hash, &expected.1))
}

fn entry_result(hash: Sha256, expected: &str) -> Value {
    let actual = format!("{:x}", hash.finalize());
    json!({"matches":actual==expected,"sha256":actual})
}

#[test]
fn a_different_script_at_the_same_revision_cannot_match() {
    let expected = format!("{:x}", Sha256::digest(b"print(1)\n"));
    assert_eq!(
        entry_result(Sha256::new().chain_update(b"print(1)\n"), &expected)["matches"],
        true
    );
    assert_eq!(
        entry_result(Sha256::new().chain_update(b"print(2)\n"), &expected)["matches"],
        false
    );
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Csv {
    name: String,
    column: String,
    metric: String,
    text: String,
}

fn mean(csv: &Csv, expected: &str, value: f64) -> Result<Value, String> {
    if csv.text.len() > 2 * 1024 * 1024 || csv.column.trim().is_empty() || csv.text.contains('\0') {
        return Err("仅支持不超过 2 MiB、带表头的 UTF-8 CSV。".into());
    }
    if format!("{:x}", Sha256::digest(csv.text.as_bytes())) != expected {
        return Err("所选文件与本次运行的产物摘要不符，未复算。".into());
    }
    let parse = |line: &str| {
        super::super::preregistration::fields(line, ',')
            .map_err(|_| "不支持跨行或损坏的 CSV 字段。")
    };
    let mut lines = csv.text.trim_start_matches('\u{feff}').lines();
    let headers = parse(lines.next().ok_or("表头为空。")?)?;
    let column = headers
        .iter()
        .position(|h| h == &csv.column)
        .ok_or("产物中未找到所选列。")?;
    if headers.iter().filter(|h| h == &&csv.column).count() != 1 {
        return Err("重名列无法核实。".into());
    }
    let (mut total, mut correction, mut n) = (0.0_f64, 0.0_f64, 0_u32);
    for line in lines {
        let row = parse(line)?;
        if row.len() != headers.len() {
            return Err("产物存在列数不一致的行。".into());
        }
        let x = row[column]
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|x| x.is_finite())
            .ok_or("产物含缺失或非有限数值。")?;
        let y = x - correction;
        let t = total + y;
        correction = (t - total) - y;
        total = t;
        n += 1;
    }
    if n == 0 || !total.is_finite() {
        return Err("无数据或求和溢出，未复算。".into());
    }
    let mean = total / f64::from(n);
    Ok(
        json!({"rows":n,"mean":mean,"reported":value,"matches":(mean-value).abs()<=1e-12*value.abs().max(1.0),"sha256":expected}),
    )
}

pub(super) fn artifact(
    c: &Connection,
    p: &str,
    s: i64,
    digest: &str,
    stage: Stage,
    id: &str,
    csv: Csv,
) -> Result<Value, String> {
    let record = read(c, p, s, digest)?;
    let key = match stage {
        Stage::Sample => "sample",
        Stage::Trial => "trial",
    };
    let result = &record.view[key];
    if result["run_id"] != id
        || !result["csv"]
            .as_array()
            .is_some_and(|list| list.iter().any(|n| n == &csv.name))
        || !record.view["draft"][key]
            .as_array()
            .is_some_and(|checks| checks.iter().any(|a| a["name"] == csv.metric))
    {
        return Err("当前模板或运行未绑定该列的指标和产物。".into());
    }
    let run = records::lookup(c, p, s, id)?.ok_or("找不到本次运行。")?;
    let receipt = transport::validated_receipt(&run, run.receipt.clone().ok_or("缺少回执。")?)?;
    let file = receipt["artifacts"]
        .as_array()
        .and_then(|a| a.iter().find(|v| v["name"] == csv.name))
        .ok_or("未找到产物。")?;
    let mut report = mean(
        &csv,
        file["sha256"].as_str().ok_or("缺少摘要。")?,
        receipt["metrics"][&csv.metric]
            .as_f64()
            .ok_or("缺少实测值。")?,
    )?;
    report["run_id"] = json!(id);
    report["status"] = result["status"].clone();
    Ok(report)
}

#[test]
fn csv_mean_is_independent_of_target_tolerance_and_requires_original_bytes() {
    let mut csv = Csv {
        name: "result.csv".into(),
        column: "x".into(),
        metric: "average".into(),
        text: "\u{feff}x,y\r\n8,\"a,b\"\r\n10,c\r\n".into(),
    };
    let sha = |v: &str| format!("{:x}", Sha256::digest(v));
    let digest = sha(&csv.text);
    let result = mean(&csv, &digest, 10.0).unwrap();
    assert_eq!(result["mean"], 9.0);
    assert_eq!(result["matches"], false);
    assert_eq!(mean(&csv, &digest, 9.0).unwrap()["matches"], true);
    for invalid in ["x,x\n8,8", "x\nNaN", "x\n", "x\n1,2", "x\n\n1"] {
        csv.text = invalid.into();
        assert!(mean(&csv, &sha(invalid), 9.0).is_err());
    }
    csv.text = "x\n9\n".into();
    assert!(mean(&csv, &digest, 9.0).is_err());
}

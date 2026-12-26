//! Project-owned summaries only. Nothing here is imported into the live
//! scheduler, study evidence, chat history, credentials or subscriptions.
use super::*;

fn push(out: &mut Vec<Record>, kind: &str, title: String, content: String) -> Result<(), String> {
    if out.len() >= 2000
        || out.iter().map(|r| r.content.len()).sum::<usize>() + content.len() > LIMIT
    {
        return Err("项目资料超过打包上限，请仅导出稿件。".into());
    }
    out.push(Record {
        kind: kind.into(),
        title,
        content,
    });
    Ok(())
}

fn pretty(value: Value) -> Result<String, String> {
    serde_json::to_string_pretty(&value).map_err(|e| e.to_string())
}

fn parse(raw: &str) -> Result<Value, String> {
    serde_json::from_str(raw).map_err(|_| "本机资料损坏，无法打包。".into())
}

fn study_records(c: &Connection, p: &str, out: &mut Vec<Record>) -> Result<(), String> {
    let mut stmt = c
        .prepare(
            "SELECT v.study,v.session,v.kind,v.origin,v.body,v.digest,v.id,s.title
        FROM desktop_study_versions v JOIN desktop_studies s ON v.study=s.id AND v.project=s.project
        WHERE v.project=?1 ORDER BY v.id",
        )
        .map_err(db)?;
    let mut rows = stmt.query([p]).map_err(db)?;
    while let Some(row) = rows.next().map_err(db)? {
        let kind: String = row.get(2).map_err(db)?;
        let origin: String = row.get(3).map_err(db)?;
        let raw: String = row.get(4).map_err(db)?;
        let fingerprint: String = row.get(5).map_err(db)?;
        let id: i64 = row.get(6).map_err(db)?;
        let title: String = row.get(7).map_err(db)?;
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        let obs = Observation {
            project: p,
            session: row.get(1).map_err(db)?,
            kind: &kind,
            origin: &origin,
            title: "",
            legacy: false,
        };
        if digest(row.get(0).map_err(db)?, &obs, &raw) != fingerprint {
            return Err(format!("档案 v{id} 完整性校验失败。"));
        }
        let data = parse(&raw)?;
        let mut summary = json!({"sha256":fingerprint});
        // Never include raw execution requests, SSH paths, scripts or full transcripts.
        for field in [
            "question",
            "title",
            "summary",
            "reason",
            "reviewer",
            "decision",
            "phenomenon",
            "target",
            "state",
            "run_id",
        ] {
            if data[field].is_string() || data[field].is_number() {
                summary[field] = data[field].clone()
            }
        }
        if kind == "literature" {
            if data["evidence"]["facets"].is_array() {
                summary["facets"] = data["evidence"]["facets"].clone();
                summary["version"] = json!(id);
            }
            let items = data["sources"]
                .as_array()
                .or_else(|| data["evidence"]["sources"].as_array());
            summary["sources"]=Value::Array(items.into_iter().flatten().map(|s|json!({
                "id":s["id"],"title":s["title"],"urls":s["urls"],"doi":s["doi"],"pmid":s["pmid"]
            })).collect());
        } else if kind == "analysis" {
            summary["version"] = json!(id);
            summary["experiment"] = data["recipe"]["name"].clone();
            for field in [
                "status",
                "metrics",
                "artifacts",
                "input_sha256",
                "script_sha256",
            ] {
                summary[field] = data["receipt"][field].clone();
            }
        }
        push(
            out,
            "study",
            format!("{title} · v{id} · {kind}"),
            pretty(summary)?,
        )?;
    }
    Ok(())
}

pub(super) fn collect(
    c: &Connection,
    p: &str,
    session: i64,
    notebooks: bool,
) -> Result<Vec<Record>, String> {
    let mut out = records(c, p)?;
    // Importing a binary for inspection does not authorize redistributing it.
    // Preserve its study references, but require a new selection for each export.
    out.retain(|r| r.kind != "artifact" && (notebooks || r.kind != "notebook"));
    study_records(c, p, &mut out)?;
    if exists(c, "research_journal_entries")? {
        let mut stmt=c.prepare("SELECT created_at,body FROM research_journal_entries WHERE project=?1 ORDER BY rowid").map_err(db)?;
        let mut rows = stmt.query([p]).map_err(db)?;
        while let Some(row) = rows.next().map_err(db)? {
            let data = parse(&row.get::<_, String>(1).map_err(db)?)?;
            push(
                &mut out,
                "journal",
                row.get(0).map_err(db)?,
                pretty(json!({"kind":data["kind"],"text":data["text"],"links":data["links"]}))?,
            )?;
        }
    }
    if exists(c, "desktop_research_protocols")? {
        let mut stmt=c.prepare("SELECT session_id,run_id,created,body,digest FROM desktop_research_protocols WHERE project=?1 ORDER BY sequence").map_err(db)?;
        let mut rows = stmt.query([p]).map_err(db)?;
        while let Some(row) = rows.next().map_err(db)? {
            let sid: i64 = row.get(0).map_err(db)?;
            let run: String = row.get(1).map_err(db)?;
            let time: i64 = row.get(2).map_err(db)?;
            let raw: String = row.get(3).map_err(db)?;
            let hash: String = row.get(4).map_err(db)?;
            if manuscripts::hash(
                &serde_json::to_string(&(p, sid, &run, time, &raw)).map_err(|e| e.to_string())?,
            ) != hash
            {
                return Err("预登记记录损坏，无法移交。".into());
            }
            let d = parse(&raw)?;
            push(
                &mut out,
                "protocol",
                run,
                pretty(
                    json!({"title":d["title"],"created":time,"sha256":hash,"controls":d["controls"],
                "kind":d["kind"],"baseline":d["baseline_id"],"missing":d["missing"],"metrics":d["metrics"],"experiment":d["recipe"]["name"]}),
                )?,
            )?;
        }
    }
    if notebooks && exists(c, "desktop_notebooks")? {
        let mut stmt=c.prepare("SELECT language,body FROM desktop_notebooks WHERE project=?1 AND session=?2 ORDER BY language").map_err(db)?;
        let mut rows = stmt.query(params![p, session]).map_err(db)?;
        while let Some(row) = rows.next().map_err(db)? {
            let data = parse(&row.get::<_, String>(1).map_err(db)?)?;
            let code = data["cells"]
                .as_array()
                .ok_or("分析笔记无法解析。")?
                .iter()
                .map(|cell| {
                    json!({
                        "code":cell["code"],"text":cell["output"]["text"]
                    })
                })
                .collect();
            push(
                &mut out,
                "notebook",
                row.get(0).map_err(db)?,
                pretty(Value::Array(code))?,
            )?;
        }
    }
    Ok(out)
}

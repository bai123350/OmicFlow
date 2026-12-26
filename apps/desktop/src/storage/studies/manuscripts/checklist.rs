//! Pin the complete search scope once per cited archive, including questions
//! with no papers. Never rely on a checklist supplied by the editor.
use super::*;
use kagent_core::agent::research_loop::FacetCheck;
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Report {
    version: i64,
    digest: String,
    facets: Vec<FacetCheck>,
}

pub(super) fn snapshot(
    c: &Connection,
    p: &str,
    draft: &Draft,
    last: i64,
) -> Result<Vec<Report>, String> {
    let wanted: HashSet<_> = draft
        .sections
        .iter()
        .flat_map(|s| s.citations.iter())
        .filter(|s| s.kind == "literature" && s.version > 0)
        .map(|s| (s.version, s.digest.as_str()))
        .collect();
    if wanted.is_empty() {
        return Ok(vec![]);
    }
    let mut reports = BTreeMap::new();
    // A handoff can contain an immutable manuscript without its live archive.
    if last > 0 {
        for old in load(c, p, last)?.0.checklists {
            if wanted.contains(&(old.version, old.digest.as_str())) {
                reports.insert((old.version, old.digest.clone()), old);
            }
        }
    }
    let ids = wanted.iter().map(|(v, _)| *v).collect::<Vec<_>>();
    let mut query = c
        .prepare(
            "SELECT id,study,session,origin,digest,body FROM desktop_study_versions
        WHERE project=?1 AND kind='literature' AND id IN (SELECT value FROM json_each(?2))",
        )
        .map_err(db)?;
    let mut rows = query
        .query(params![p, json!(ids).to_string()])
        .map_err(db)?;
    while let Some(row) = rows.next().map_err(db)? {
        let version: i64 = row.get(0).map_err(db)?;
        let sha: String = row.get(4).map_err(db)?;
        if !wanted.contains(&(version, sha.as_str())) {
            continue;
        }
        let origin: String = row.get(3).map_err(db)?;
        let obs = Observation {
            project: p,
            session: row.get(2).map_err(db)?,
            kind: "literature",
            origin: &origin,
            title: "",
            legacy: false,
        };
        let body: String = row.get(5).map_err(db)?;
        if digest(row.get(1).map_err(db)?, &obs, &body) != sha {
            return Err(format!("引用档案 v{version} 摘要异常，无法核对分题。"));
        }
        if !body.contains("\"facets\"") {
            continue;
        }
        let data: Value = serde_json::from_str(&body).map_err(|_| "无法读取引用档案。")?;
        let entries = &data["evidence"]["facets"];
        if !entries.is_null() {
            let facets: Vec<FacetCheck> =
                serde_json::from_value(entries.clone()).map_err(|_| "分题清单损坏。")?;
            if !facets.is_empty() {
                reports.insert(
                    (version, sha.clone()),
                    Report {
                        version,
                        digest: sha,
                        facets,
                    },
                );
            }
        }
    }
    Ok(reports.into_values().collect())
}

impl Report {
    pub(super) fn write(&self, md: &mut String, sources: &[Source]) {
        let count = self.facets.iter().filter(|f| f.incomplete()).count();
        md.push_str(&format!(
            "\n## 分题检索清单 · 档案 v{} · 未完成 {count}/{}\n\n",
            self.version,
            self.facets.len()
        ));
        if !sources
            .iter()
            .any(|s| s.kind == "literature" && s.version == self.version && s.digest == self.digest)
        {
            md.push_str("仅有历史快照，当前无法复核该检索档案。\n\n");
        }
        for f in &self.facets {
            let state = if f.incomplete() {
                "待补查"
            } else if f.source_ids.is_empty() {
                "未检出"
            } else {
                "已命中"
            };
            let more = if f.more_pages { " · 尚有分页" } else { "" };
            let question = f.question.split_whitespace().collect::<Vec<_>>().join(" ");
            md.push_str(&format!(
                "- {} · {state} · 命中 {} 篇 · 失败 {} 库 · 待查 {} 库{more}\n",
                plain(&question),
                f.source_ids.len(),
                f.failed_indexes,
                f.pending_indexes
            ));
        }
        if count > 0 {
            md.push_str("\n本报告含未完成的分题，不能据此判断缺少相关研究。\n");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manuscript_pins_failures_and_zero_results_from_the_cited_search() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(include_str!("../../sql/studies.sql"))
            .unwrap();
        let study = create(&c, "A", 1, "Survey").unwrap();
        let facets = json!([
            {"question":"North","source_ids":[1],"failed_indexes":0,"pending_indexes":0,"more_pages":true},
            {"question":"South","source_ids":[],"failed_indexes":1,"pending_indexes":0,"more_pages":true},
            {"question":"West","source_ids":[],"failed_indexes":0,"pending_indexes":0,"more_pages":false}
        ]);
        append_to(&c,study,Observation{project:"A",session:1,kind:"literature",origin:"search",title:"",legacy:false},
            json!({"sources":[{"id":1,"title":"North","urls":["https://doi.org/10.1234/n"]}],"evidence":{"facets":facets}})).unwrap();
        let sources = library(&c, "A").unwrap();
        let save=serde_json::from_value(json!({"action":"save","revision":0,"draft":{
            "title":"Review","sections":[{"heading":"Result","text":"Note","citations":sources,"displays":[]}]
        }})).unwrap();
        let saved = execute(&c, "A", 1, save).unwrap();
        let snapshot = &saved["current"]["draft"]["checklists"][0];
        assert_eq!(snapshot["facets"], facets);
        let exported = execute(&c, "A", 1, Request::Export { revision: 1 }).unwrap();
        let md = exported["markdown"].as_str().unwrap();
        assert!(
            md.contains("未完成 1/3")
                && md.contains("South · 待补查")
                && md.contains("West · 未检出")
        );
        let mut draft = load(&c, "A", 1).unwrap().0;
        draft.checklists[0].facets[1].failed_indexes = 0;
        let next = execute(
            &c,
            "A",
            1,
            Request::Save {
                revision: 1,
                base: Some(1),
                draft,
            },
        )
        .unwrap();
        assert_eq!(&next["current"]["draft"]["checklists"][0], snapshot);
    }
}

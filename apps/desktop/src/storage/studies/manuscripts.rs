//! A project has one append-only manuscript. A reference is a copy of a
//! study locator, never authority to load a different project's evidence.
use super::*;
use crate::notebook::publication;
use crate::projects::evidence_package::FrozenReport;
use std::collections::HashSet;
mod checklist;
mod locations;
mod run_usage;
pub(crate) use run_usage::sample_references;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(deny_unknown_fields)]
struct Source {
    label: String,
    url: String,
    version: i64,
    digest: String,
    kind: String,
    locator: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DisplayItem {
    kind: String,
    caption: String,
    source: Option<Source>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output: Option<publication::Snapshot>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Section {
    heading: String,
    text: String,
    citations: Vec<Source>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    anchors: Vec<locations::Anchor>,
    displays: Vec<DisplayItem>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Draft {
    pub(super) title: String,
    sections: Vec<Section>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    checklists: Vec<checklist::Report>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    Read {
        revision: Option<i64>,
    },
    Save {
        revision: i64,
        base: Option<i64>,
        draft: Draft,
    },
    Export {
        revision: i64,
    },
    Notebook,
    PreviewOutput {
        selection: publication::Selection,
    },
}

pub(super) fn ensure(conn: &Connection) -> Result<(), String> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS desktop_manuscripts(
        project TEXT NOT NULL, revision INTEGER NOT NULL, digest TEXT NOT NULL, body TEXT NOT NULL,
        created TEXT NOT NULL DEFAULT(strftime('%Y-%m-%dT%H:%M:%fZ','now')), PRIMARY KEY(project,revision))").map_err(db)
}

pub(super) fn latest(conn: &Connection, project: &str) -> Result<i64, String> {
    conn.query_row(
        "SELECT coalesce(max(revision),0) FROM desktop_manuscripts WHERE project=?1",
        [project],
        |r| r.get(0),
    )
    .map_err(db)
}

pub(super) fn hash(body: &str) -> String {
    format!("{:x}", Sha256::digest(body.as_bytes()))
}

fn library(conn: &Connection, project: &str) -> Result<Vec<Source>, String> {
    read_sources(conn, project, None)
}

// The picker is a recency window, not a citation expiry policy. Give already
// cited versions a separate read budget, and return only exact matches from
// those versions. Never trust a locator or digest from the draft on its own.
fn additional_sources(
    conn: &Connection,
    project: &str,
    draft: &Draft,
    recent: &[Source],
) -> Result<Vec<Source>, String> {
    let known: HashSet<_> = recent.iter().collect();
    let wanted: HashSet<_> = draft
        .sections
        .iter()
        .flat_map(|s| {
            s.citations
                .iter()
                .chain(s.displays.iter().filter_map(|d| d.source.as_ref()))
        })
        .filter(|r| r.kind != "manual" && r.version > 0 && !known.contains(r))
        .collect();
    if wanted.is_empty() {
        return Ok(vec![]);
    }
    read_sources(conn, project, Some(&wanted))
}

fn read_sources(
    conn: &Connection,
    project: &str,
    wanted: Option<&HashSet<&Source>>,
) -> Result<Vec<Source>, String> {
    let query = if wanted.is_some() {
        "SELECT id,study,session,kind,origin,digest,body FROM desktop_study_versions
         WHERE project=?1 AND kind IN ('literature','analysis')
         AND id IN (SELECT value FROM json_each(?2)) ORDER BY id DESC LIMIT 500"
    } else {
        "SELECT id,study,session,kind,origin,digest,body FROM desktop_study_versions
         WHERE project=?1 AND kind IN ('literature','analysis') ORDER BY id DESC LIMIT 250"
    };
    let mut stmt = conn.prepare(query).map_err(db)?;
    let mut rows = if let Some(wanted) = wanted {
        let ids = wanted.iter().map(|r| r.version).collect::<HashSet<_>>();
        stmt.query(params![project, json!(ids).to_string()])
    } else {
        stmt.query([project])
    }
    .map_err(db)?;
    let mut out = Vec::new();
    let mut candidates = Vec::new();
    let mut size = 0;
    let keys = CredentialSnapshot::read();
    while let Some(row) = rows.next().map_err(db)? {
        let version = row.get(0).map_err(db)?;
        let kind: String = row.get(3).map_err(db)?;
        let origin: String = row.get(4).map_err(db)?;
        let fingerprint: String = row.get(5).map_err(db)?;
        let body: String = row.get(6).map_err(db)?;
        size += body.len();
        if size > 16 * 1024 * 1024 || out.len() >= 500 {
            break;
        }
        let obs = Observation {
            project,
            session: row.get(2).map_err(db)?,
            kind: &kind,
            origin: &origin,
            title: "",
            legacy: false,
        };
        if digest(row.get(1).map_err(db)?, &obs, &body) != fingerprint {
            continue;
        }
        let Ok(data) = serde_json::from_str::<Value>(&body) else {
            continue;
        };
        if secret(&data, &keys) {
            continue;
        }
        let analysis = kind == "analysis";
        let items = if analysis {
            if !validation::analysis_ready(&data) {
                continue;
            }
            &data["receipt"]["artifacts"]
        } else if data["sources"].is_array() {
            &data["sources"]
        } else {
            &data["evidence"]["sources"]
        };
        for (i, item) in items.as_array().into_iter().flatten().enumerate() {
            let Some(label) = item[if analysis { "name" } else { "title" }].as_str() else {
                continue;
            };
            let (locator, url) = if analysis {
                let Some(sha) = item["sha256"]
                    .as_str()
                    .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
                else {
                    continue;
                };
                (format!("{origin}/{label} SHA-256 {sha}"), String::new())
            } else {
                (
                    item["id"].as_u64().unwrap_or(i as u64 + 1).to_string(),
                    item["urls"][0]
                        .as_str()
                        .or_else(|| item["url"].as_str())
                        .unwrap_or_default()
                        .to_owned(),
                )
            };
            if label.len() + locator.len() + url.len() <= 8192 && !label.trim().is_empty() {
                let source = if analysis {
                    None
                } else {
                    item["id"].as_u64().and_then(|v| usize::try_from(v).ok())
                };
                let entry = Source {
                    label: label.to_owned(),
                    url,
                    version,
                    digest: fingerprint.clone(),
                    kind: kind.clone(),
                    locator,
                };
                if wanted.is_some_and(|set| !set.contains(&entry)) {
                    continue;
                }
                candidates.push((row.get(1).map_err(db)?, version, source));
                out.push(entry);
            }
            if out.len() >= 500 {
                break;
            }
        }
    }
    let allowed = validation::citable(conn, project, &candidates)?;
    Ok(out
        .into_iter()
        .zip(allowed)
        .filter_map(|(r, ok)| ok.then_some(r))
        .collect())
}

/// A saved, non-empty section emits inline and end-of-section references.
/// Use the exporter's archive checks, skipping figure credits and manual text.
pub(super) fn verified_text_citations(
    conn: &Connection,
    project: &str,
    after: i64,
) -> Result<Option<(i64, Vec<(i64, String, String)>)>, String> {
    ensure(conn)?;
    let revision = latest(conn, project)?;
    if revision <= after {
        return Ok(None);
    }
    let (draft, _, _) = load(conn, project, revision)?;
    let allowed: HashSet<_> = additional_sources(conn, project, &draft, &[])?
        .into_iter()
        .collect();
    let entries = draft
        .sections
        .into_iter()
        .filter(|s| !s.text.trim().is_empty())
        .flat_map(|s| s.citations)
        .filter(|r| r.kind == "literature" && allowed.contains(r))
        .map(|r| (r.version, r.locator, r.url))
        .collect();
    Ok(Some((revision, entries)))
}

/// Count references as the manuscript exporter would resolve them. This
/// measures provenance, not whether the text follows from the cited source.
pub(crate) fn coverage(c: &Connection, project: &str) -> Result<Value, String> {
    ensure(c)?;
    let revision = latest(c, project)?;
    if revision == 0 {
        return Ok(Value::Null);
    }
    let (draft, _, _) = load(c, project, revision)?;
    let recent = library(c, project)?;
    let extra = additional_sources(c, project, &draft, &recent)?;
    let sources: HashSet<_> = recent.into_iter().chain(extra).collect();
    let mut missing = vec![];
    let (mut total, mut located, mut manual) = (0, 0, 0);
    for (i, s) in draft.sections.iter().enumerate() {
        let before = located;
        for citation in &s.citations {
            total += 1;
            if citation.kind == "manual" {
                manual += 1;
            }
            if sources.contains(citation) {
                located += 1;
            }
        }
        for display in &s.displays {
            total += 1;
            if display.output.is_some()
                || display.source.as_ref().is_some_and(|r| sources.contains(r))
            {
                located += 1;
            }
            if display.source.as_ref().is_some_and(|r| r.kind == "manual") {
                manual += 1;
            }
        }
        if located == before {
            missing.push(i + 1);
        }
    }
    Ok(
        json!({"revision":revision,"total":total,"located":located,"manual":manual,
        "sections":draft.sections.len(),"missing":missing}),
    )
}

fn plain(s: &str) -> String {
    // Imported titles and captions are text, including Markdown image syntax.
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
}

impl Draft {
    pub(super) fn citation_urls(&self) -> impl Iterator<Item = (usize, &str)> {
        self.sections
            .iter()
            .enumerate()
            .flat_map(|(section, data)| {
                data.citations
                    .iter()
                    .chain(data.displays.iter().filter_map(|d| d.source.as_ref()))
                    .filter_map(move |source| {
                        let url = if source.url.is_empty() && source.kind == "manual" {
                            source.label.trim()
                        } else {
                            source.url.as_str()
                        };
                        (!url.is_empty()).then_some((section + 1, url))
                    })
            })
    }

    pub(super) fn analysis_references(
        &self,
    ) -> impl Iterator<Item = (i64, &str, &str, &str, &str)> {
        self.sections.iter().flat_map(|section| {
            section
                .citations
                .iter()
                .chain(section.displays.iter().filter_map(|d| d.source.as_ref()))
                .filter(|s| s.kind == "analysis")
                .map(move |s| {
                    (
                        s.version,
                        s.digest.as_str(),
                        s.label.as_str(),
                        s.locator
                            .rsplit_once(" SHA-256 ")
                            .map_or("", |(_, sha)| sha),
                        section.heading.as_str(),
                    )
                })
        })
    }

    pub(super) fn encode(&self) -> Result<String, String> {
        fn line(s: &str) -> bool {
            !s.trim().is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control)
        }
        if !line(&self.title) || self.sections.is_empty() || self.sections.len() > 100 {
            return Err("请填写标题并保留 1 至 100 个章节。".into());
        }
        for section in &self.sections {
            locations::positions(section)?;
            if !line(&section.heading)
                || section.citations.len() > 200
                || section.displays.len() > 100
                || section.displays.iter().any(|d| {
                    !matches!(d.kind.as_str(), "figure" | "table")
                        || !line(&d.caption)
                        || d.source.as_ref().is_some_and(|r| r.kind != "analysis")
                })
            {
                return Err("请检查章节名、图表标题和数量。".into());
            }
            for item in &section.displays {
                if let Some(output) = &item.output {
                    if item.source.is_some() {
                        return Err("请只关联一项图表来源。".into());
                    }
                    output.verify(&item.kind)?;
                }
            }
            for r in section
                .citations
                .iter()
                .chain(section.displays.iter().filter_map(|v| v.source.as_ref()))
            {
                if r.label.trim().is_empty()
                    || !matches!(r.kind.as_str(), "manual" | "literature" | "analysis")
                    || r.label.len() + r.url.len() + r.locator.len() + r.digest.len() > 8300
                {
                    return Err("引用信息无效。".into());
                }
            }
        }
        let body = serde_json::to_string(self).map_err(|e| e.to_string())?;
        if body.len() > 2 * 1024 * 1024 || secret(&json!(self), &CredentialSnapshot::read()) {
            return Err("稿件超过 2 MiB 或含已配置的密钥。".into());
        }
        Ok(body)
    }

    fn selected_outputs(&self) -> impl Iterator<Item = &publication::Selection> {
        self.sections
            .iter()
            .flat_map(|s| &s.displays)
            .filter_map(|item| item.output.as_ref().map(|o| &o.selection))
    }

    fn authorize_outputs(
        &self,
        conn: &Connection,
        project: &str,
        session: i64,
        base: Option<i64>,
    ) -> Result<(), String> {
        let mut wanted: HashSet<_> = self.selected_outputs().cloned().collect();
        if wanted.is_empty() {
            return Ok(());
        }
        // Older revisions remain editable without opening or executing a notebook.
        // encode() has already checked every payload against its selection digest.
        if let Some(revision) = base {
            let (base, _, _) = load(conn, project, revision)?;
            for selection in base.selected_outputs() {
                wanted.remove(selection);
            }
        }
        publication::authorize(conn, project, session, wanted)
    }

    fn markdown(&self, rev: i64, sources: &[Source]) -> String {
        let verified: HashSet<_> = sources.iter().collect();
        let mut md = format!("# {}\n\n稿件 v{rev}\n", plain(&self.title));
        for report in &self.checklists {
            report.write(&mut md, sources);
        }
        let mut numbers = std::collections::HashMap::new();
        let mut refs = vec![];
        let mut figures = 0;
        let mut tables = 0;
        for (i, section) in self.sections.iter().enumerate() {
            md.push_str(&format!("\n## {}. {}\n\n", i + 1, plain(&section.heading)));
            let mut cite = |r: &Source| {
                let number = numbers
                    .entry(locations::key(r, verified.contains(r)))
                    .or_insert_with(|| {
                        let detail = if r.kind == "manual" {
                            "手工录入".into()
                        } else if verified.contains(r) {
                            format!("档案 v{} · {} · SHA-256 {}", r.version, r.locator, r.digest)
                        } else {
                            "待核对，未能核实当前项目的档案来源".into()
                        };
                        refs.push(format!(
                            "{}. {} {} （{}）",
                            refs.len() + 1,
                            plain(&r.label),
                            plain(&r.url),
                            plain(&detail)
                        ));
                        refs.len()
                    });
                format!(" [{number}]")
            };
            let mut marked = HashSet::new();
            let mut start = 0;
            for (end, a) in locations::positions(section).expect("validated manuscript") {
                marked.insert(a.citation);
                let source = &section.citations[a.citation];
                md.push_str(&plain(&section.text[start..end]));
                md.push_str(&cite(source));
                md.push_str(&format!(
                    "（第 {} 页{}）",
                    a.page,
                    if verified.contains(source) {
                        ""
                    } else {
                        "，来源待核对"
                    }
                ));
                start = end;
            }
            md.push_str(&plain(&section.text[start..]));
            for (n, r) in section.citations.iter().enumerate() {
                if !marked.contains(&n) {
                    md.push_str(&cite(r))
                }
            }
            md.push('\n');
            for item in &section.displays {
                let label = if item.kind == "figure" {
                    figures += 1;
                    format!("图 {figures}")
                } else {
                    tables += 1;
                    format!("表 {tables}")
                };
                if let Some(output) = &item.output {
                    md.push_str(&format!("\n**{label}**　{}\n", plain(&item.caption)));
                    md.push_str(&output.markdown());
                    continue;
                }
                md.push_str(&format!(
                    "\n**{label}**　{}{}\n",
                    plain(&item.caption),
                    item.source
                        .as_ref()
                        .map(&mut cite)
                        .unwrap_or_else(|| " （未关联实验产物）".into())
                ));
            }
        }
        if !refs.is_empty() {
            md.push_str(&format!("\n## 参考资料\n\n{}\n", refs.join("\n")))
        }
        md
    }
}

pub(super) fn load(
    conn: &Connection,
    project: &str,
    revision: i64,
) -> Result<(Draft, String, String), String> {
    let (body, digest, created): (String, String, String) = conn
        .query_row(
            "SELECT body,digest,created FROM desktop_manuscripts WHERE project=?1 AND revision=?2",
            params![project, revision],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(db)?;
    let draft: Draft = serde_json::from_str(&body).map_err(|_| "稿件格式无效。")?;
    if hash(&body) != digest || draft.encode()? != body {
        return Err("稿件完整性检查失败。".into());
    }
    Ok((draft, digest, created))
}

pub(super) fn execute(
    conn: &Connection,
    project: &str,
    session: i64,
    request: Request,
) -> Result<Value, String> {
    ensure(conn)?;
    let last = latest(conn, project)?;
    let export = matches!(request, Request::Export { .. });
    let revision = match request {
        Request::Notebook => return Ok(json!(publication::choices(conn, project, session)?)),
        Request::PreviewOutput { selection } => {
            return Ok(json!(publication::preview(
                conn, project, session, selection
            )?))
        }
        Request::Read { revision: None } => last,
        Request::Read { revision: Some(n) } | Request::Export { revision: n } if n > 0 => n,
        Request::Save {
            revision,
            base,
            mut draft,
        } if revision == last => {
            draft.checklists.clear();
            draft.encode()?;
            draft.authorize_outputs(conn, project, session, base)?;
            draft.checklists = checklist::snapshot(conn, project, &draft, last)?;
            let body = draft.encode()?;
            conn.execute(
                "INSERT INTO desktop_manuscripts(project,revision,digest,body) VALUES(?1,?2,?3,?4)",
                params![project, last + 1, hash(&body), body],
            )
            .map_err(db)?;
            last + 1
        }
        _ => return Err("版本已变化，请保留修改并刷新稿件。".into()),
    };
    let sources = library(conn, project)?;
    let mut result = json!({"current":null,"additional_sources":[]});
    if revision > 0 {
        let (draft, digest, created) = load(conn, project, revision)?;
        let extra = additional_sources(conn, project, &draft, &sources)?;
        // Advisory only. An unreadable subscription must not prevent saving
        // or exporting a paper. Null tells the UI the check was unavailable.
        result["publication_notices"] =
            json!(subscriptions::publication_notices(conn, project, session, &draft).ok());
        if export {
            let resolved: Vec<_> = sources.iter().chain(&extra).cloned().collect();
            let catalog = locations::catalog(conn, project, &resolved)?;
            result["passages"] = json!(catalog);
            let (csl, review) = locations::submission(&draft, revision, &resolved, &catalog)?;
            result["csl"] = json!(csl);
            result["review"] = json!(review);
            result["markdown"] = json!(draft.markdown(revision, &resolved));
        }
        result["additional_sources"] = json!(extra);
        result["current"] =
            json!({"draft":draft,"revision":revision,"created":created,"digest":digest});
    }
    result["versions"]=Value::Array(conn.prepare("SELECT revision,created FROM desktop_manuscripts WHERE project=?1 ORDER BY revision DESC").map_err(db)?
        .query_map([project],|r|Ok(json!({"revision":r.get::<_,i64>(0)?,"created":r.get::<_,String>(1)?}))).map_err(db)?
        .collect::<Result<_,_>>().map_err(db)?);
    if !export {
        result["passages"] = json!(locations::catalog(conn, project, &sources)?);
    }
    result["sources"] = json!(sources);
    Ok(result)
}

#[tauri::command]
pub(crate) async fn manuscript_workspace(
    project_path: String,
    session_id: i64,
    request: Request,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Value, String> {
    projects.registered_name(project_path.clone()).await?;
    let _guard = store.session_gate.read().await;
    let project = project_path.clone();
    let mut result = store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            report_exports::active_session(&tx, Some(session_id))?;
            let result = execute(&tx, &project, session_id, request)?;
            tx.commit().map_err(db)?;
            Ok(result)
        })
        .await?;
    if let Some(markdown) = result["markdown"].take().as_str() {
        let csl = result["csl"].take();
        let review = result["review"].take();
        let (csl_path, review_path) = projects
            .deliver_manuscript_meta(
                project_path.clone(),
                csl.as_str().ok_or("缺少书目。")?.to_owned(),
                review.as_str().ok_or("缺少待核清单。")?.to_owned(),
            )
            .await?;
        result["csl_path"] = json!(csl_path);
        result["review_path"] = json!(review_path);
        let draft: Draft = serde_json::from_value(result["current"]["draft"].clone())
            .map_err(|e| e.to_string())?;
        let outputs = draft
            .sections
            .into_iter()
            .flat_map(|s| s.displays)
            .filter_map(|item| item.output)
            .collect();
        let file = projects
            .deliver_with_outputs(
                project_path,
                FrozenReport {
                    markdown: markdown.into(),
                    package: None,
                },
                outputs,
            )
            .await?;
        result["path"] = json!(file.path);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraph_reordering_preserves_individual_page_locators_and_one_bibliography_record() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(include_str!("../sql/studies.sql")).unwrap();
        let study = create(&c, "A", 1, "Study").unwrap();
        append_to(&c,study,Observation{project:"A",session:1,kind:"literature",origin:"one",title:"",legacy:false},
            json!({"sources":[{"id":1,"title":"Pilot","authors":["Lee"],"urls":["https://doi.org/10.1234/a"]},{"id":2,"title":"Not cited"}],
                "evidence":{"sources":[{"id":1,"text":"Exact quote","page":4}]}})).unwrap();
        let source = &library(&c, "A").unwrap()[0];
        let mut doc = json!({"title":"Paper","sections":[{"heading":"A","text":"📏甲。\n乙。","citations":[source],"displays":[],"anchors":[
            {"citation":0,"line":0,"paragraph":"p1","offset":1,"context":"甲。","page":4,"quote":"Exact quote"},
            {"citation":0,"line":1,"paragraph":"p2","offset":0,"context":"乙。","page":9,"quote":"Other quote"}]}]});
        let save = |revision, doc: &Value| {
            execute(
                &c,
                "A",
                1,
                serde_json::from_value(json!({"action":"save","revision":revision,"draft":doc}))
                    .unwrap(),
            )
        };
        save(0, &doc).unwrap();
        doc["sections"][0]["text"] = json!("乙。\n📏甲。");
        assert!(save(1, &doc).is_err());
        doc["sections"][0]["anchors"][0]["line"] = json!(1);
        doc["sections"][0]["anchors"][1]["line"] = json!(0);
        save(1, &doc).unwrap();
        let out = execute(&c, "A", 1, Request::Export { revision: 2 }).unwrap();
        let md = out["markdown"].as_str().unwrap();
        assert!(md.contains("乙。 [1]（第 9 页）\n📏甲。 [1]（第 4 页）"));
        let csl: Value = serde_json::from_str(out["csl"].as_str().unwrap()).unwrap();
        assert_eq!(csl.as_array().unwrap().len(), 1);
        assert_eq!(csl[0]["author"][0]["literal"], "Lee");
        assert!(csl[0].get("issued").is_none());
        assert!(out["review"].as_str().unwrap().contains("缺少年份"));
        assert!(out["review"].as_str().unwrap().contains("人工定位"));
        assert!(out["review"].as_str().unwrap().contains("摘录匹配"));
        c.execute("UPDATE desktop_study_versions SET digest='bad'", [])
            .unwrap();
        let invalid = execute(&c, "A", 1, Request::Export { revision: 2 }).unwrap();
        assert_eq!(invalid["csl"], "[]");
        assert!(invalid["review"].as_str().unwrap().contains("档案失效"));
    }

    #[test]
    fn paper_history_is_scoped_conflict_checked_and_tamper_evident() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../sql/studies.sql"))
            .unwrap();
        let draft = json!({"title":"Test","sections":[{"heading":"A","text":"First","citations":[],"displays":[]}]});
        let save = |revision| {
            serde_json::from_value(json!({"action":"save","revision":revision,"draft":draft}))
                .unwrap()
        };
        let read = |revision| {
            serde_json::from_value(json!({"action":"read","revision":revision})).unwrap()
        };
        assert!(execute(&conn, "A", 1, save(0)).is_ok());
        assert!(execute(&conn, "A", 1, save(0)).is_err());
        assert!(execute(&conn, "A", 1, save(1)).is_ok());
        assert_eq!(
            execute(&conn, "A", 1, read(1)).unwrap()["current"]["revision"],
            1
        );
        assert!(execute(&conn, "B", 1, read(1)).is_err());
        conn.execute(
            "UPDATE desktop_manuscripts SET body=replace(body,'First','Second')",
            [],
        )
        .unwrap();
        assert!(execute(&conn, "A", 1, read(1)).is_err());
    }

    #[test]
    fn paper_excludes_flagged_citations_and_invalid_analysis_only() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../sql/studies.sql"))
            .unwrap();
        let study = create(&conn, "A", 1, "Study").unwrap();
        for (kind, data) in [
            (
                "literature",
                json!({"sources":[
                    {"id":1,"title":"Withdrawn","urls":["https://doi.org/10.1234/first"]},
                    {"id":2,"title":"Unaffected","urls":["https://doi.org/10.1234/second"]}
                ]}),
            ),
            (
                "analysis",
                json!({"binding_unverified":true,"receipt":{
                    "status":"succeeded","artifacts":[{"name":"Unverified","sha256":"a".repeat(64)}]
                }}),
            ),
        ] {
            append_to(
                &conn,
                study,
                Observation {
                    project: "A",
                    session: 1,
                    kind,
                    origin: "one",
                    title: "",
                    legacy: false,
                },
                data,
            )
            .unwrap();
        }
        validation::apply(
            &conn,
            "A",
            1,
            study,
            validation::Action::Notice {
                target: 1,
                source_id: Some(1),
                state: "withdrawn".into(),
                reason: "withdrawn".into(),
                source: "Crossref".into(),
            },
        )
        .unwrap();
        let sources = library(&conn, "A").unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].label, "Unaffected");
    }

    #[test]
    fn figures_require_a_verified_analysis_and_an_artifact_digest() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../sql/studies.sql"))
            .unwrap();
        let study = create(&conn, "A", 1, "Study").unwrap();
        for (origin, script) in [("old", "b"), ("valid", "a")] {
            append_to(
                &conn,
                study,
                Observation {
                    project: "A",
                    session: 1,
                    kind: "analysis",
                    origin,
                    title: "",
                    legacy: false,
                },
                json!({
                    "recipe":{"script_sha256":"a".repeat(64)},
                    "receipt":{"status":"succeeded", "input_sha256":"d".repeat(64),
                        "script_sha256":script.repeat(64), "artifacts":[
                            {"name":origin,"sha256":"c".repeat(64)},
                            {"name":"undigested","sha256":"pending"}
                        ]}
                }),
            )
            .unwrap();
        }
        let sources = library(&conn, "A").unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].label, "valid");
    }

    #[test]
    fn saved_citations_are_rechecked_outside_the_picker_without_reviving_withdrawals() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../sql/studies.sql"))
            .unwrap();
        let study = create(&conn, "A", 1, "Study").unwrap();
        let archive = |origin, sources| {
            append_to(
                &conn,
                study,
                Observation {
                    project: "A",
                    session: 1,
                    kind: "literature",
                    origin,
                    title: "",
                    legacy: false,
                },
                json!({"sources":sources}),
            )
            .unwrap()
        };
        archive(
            "original",
            json!([{"id":41, "title":"Old", "urls":["https://doi.org/10.1234/old"]}]),
        );
        let sources = library(&conn, "A").unwrap();
        let section =
            json!({"heading":"Methods","text":"See study","citations":sources,"displays":[]});
        let draft: Draft =
            serde_json::from_value(json!({"title":"Paper","sections":[section]})).unwrap();
        execute(
            &conn,
            "A",
            1,
            Request::Save {
                revision: 0,
                base: None,
                draft,
            },
        )
        .unwrap();
        archive(
            "many",
            json!((1..=500)
                .map(|id| json!({"id":id,"title":"New"}))
                .collect::<Vec<_>>()),
        );
        let export = || execute(&conn, "A", 1, Request::Export { revision: 1 }).unwrap();
        let read = export();
        assert_eq!(read["sources"].as_array().unwrap().len(), 500);
        assert_eq!(read["additional_sources"], json!(sources));
        assert!(read["markdown"].as_str().unwrap().contains("档案 v1"));
        assert_eq!(coverage(&conn, "A").unwrap()["located"], 1);
        let (mut draft, _, _) = load(&conn, "A", 1).unwrap();
        assert!(additional_sources(&conn, "B", &draft, &[])
            .unwrap()
            .is_empty());
        draft.sections[0].citations[0].locator = "42".into();
        assert!(additional_sources(&conn, "A", &draft, &[])
            .unwrap()
            .is_empty());
        validation::apply(
            &conn,
            "A",
            1,
            study,
            validation::Action::Notice {
                target: 1,
                source_id: Some(41),
                state: "withdrawn".into(),
                reason: "withdrawn".into(),
                source: "Publisher".into(),
            },
        )
        .unwrap();
        let updated = export();
        assert_eq!(updated["additional_sources"], json!([]));
        assert!(updated["markdown"].as_str().unwrap().contains("待核对"));
        assert_eq!(coverage(&conn, "A").unwrap()["located"], 0);
    }

    #[test]
    fn paper_numbers_in_outline_order_and_marks_missing_provenance() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../sql/studies.sql"))
            .unwrap();
        let study = create(&conn, "A", 1, "Study").unwrap();
        append_to(
            &conn,
            study,
            Observation {
                project: "A",
                session: 1,
                kind: "literature",
                origin: "one",
                title: "",
                legacy: false,
            },
            json!({"sources":[{"id":3,"title":"Pilot","urls":["https://example.com/1"]}]}),
        )
        .unwrap();
        let sources = library(&conn, "A").unwrap();
        assert_eq!(sources.len(), 1);
        assert!(library(&conn, "B").unwrap().is_empty());
        let section = json!({"heading":"A","text":"<img>","citations":sources,"displays":[{"kind":"figure","caption":"Fig"},{"kind":"table","caption":"Tab"}]});
        let draft: Draft =
            serde_json::from_value(json!({"title":"Survey","sections":[section,section]})).unwrap();
        let md = draft.markdown(1, &sources);
        assert!(md.contains("图 2") && md.contains("表 2") && !md.contains("<img>"));
        assert_eq!(md.matches("Pilot").count(), 1);
        assert_eq!(md.matches("未关联实验产物").count(), 4);
        assert!(!md.contains("待核对"));
        assert!(draft.markdown(1, &[]).contains("待核对"));
        conn.execute("UPDATE desktop_study_versions SET digest='broken'", [])
            .unwrap();
        assert!(library(&conn, "A").unwrap().is_empty());
    }
}

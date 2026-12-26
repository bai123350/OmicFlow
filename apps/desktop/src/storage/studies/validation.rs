//! Local study reconciliation. All writes use the caller's transaction and a
//! pinned study. Reading a snapshot never runs a search or modifies a record.
use super::*;
use std::collections::HashMap;

mod identity;
mod observations;
mod peer_review;
mod plans;
pub(crate) mod regression;
pub(super) use peer_review::PeerReviews;
pub(super) use plans::{analysis_ready, metric_text};

/// Return eligibility in the same order as the library candidates. Load
/// notices once per study and verify each group of archived sources once.
pub(crate) fn citable(
    conn: &Connection,
    project: &str,
    candidates: &[(i64, i64, Option<usize>)],
) -> Result<Vec<bool>, String> {
    let mut scopes = HashMap::new();
    let mut allowed = Vec::with_capacity(candidates.len());
    for group in candidates.chunk_by(|a, b| a.0 == b.0 && a.1 == b.1) {
        let (study, version, _) = group[0];
        if let std::collections::hash_map::Entry::Vacant(entry) = scopes.entry(study) {
            entry.insert(Scope::new(conn, project, study)?);
        }
        let scope = &scopes[&study];
        let item = scope.load(version)?;
        for &(_, _, source) in group {
            allowed.push(scope.warning(&item, source, 0)?.is_none());
        }
    }
    Ok(allowed)
}

// A subscription alert is advisory. Reuse the same digest, credential and
// identifier checks as a study notice, without mutating the evidence archive.
pub(super) type ArticleKeys = HashMap<String, Vec<(i64, i64)>>;

pub(super) fn recent_article_keys(
    conn: &Connection,
    project: &str,
    session: i64,
) -> Result<ArticleKeys, String> {
    let mut index = ArticleKeys::new();
    let mut query = conn
        .prepare(
            "SELECT study,id FROM desktop_study_versions WHERE project=?1 AND session=?2
         AND kind IN ('literature','discovery') ORDER BY id DESC LIMIT 100",
        )
        .map_err(db)?;
    let mut rows = query.query(params![project, session]).map_err(db)?;
    let mut scopes = HashMap::new();
    while let Some(r) = rows.next().map_err(db)? {
        let study: i64 = r.get(0).map_err(db)?;
        let version: i64 = r.get(1).map_err(db)?;
        if let std::collections::hash_map::Entry::Vacant(entry) = scopes.entry(study) {
            entry.insert(Scope::new(conn, project, study)?);
        }
        let item = scopes[&study].load(version)?;
        for key in identity::keys(&item, None, false) {
            index.entry(key).or_default().push((study, version));
        }
    }
    Ok(index)
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    Review {
        target: i64,
        digest: String,
        claim: Option<usize>,
        reviewer: String,
        decision: String,
        reason: String,
    },
    Import {
        plan: i64,
        file: String,
    },
    Notice {
        target: i64,
        source_id: Option<usize>,
        state: String,
        reason: String,
        source: String,
    },
}

fn field(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= max && !text.chars().any(char::is_control)
}

fn fingerprint(v: &Value) -> Option<&str> {
    v.as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
}

fn link(v: &Version, locator: &str) -> Value {
    json!({"version":v.id,"digest":v.digest,"locator":locator})
}

fn unavailable(v: &Version) -> bool {
    v.data["damaged"] == true || v.data["hidden"] == true
}

struct Scope<'a> {
    conn: &'a Connection,
    project: &'a str,
    study: i64,
    keys: std::sync::Arc<CredentialSnapshot>,
    notices: HashMap<i64, Vec<(Option<usize>, String)>>,
    related: HashMap<String, String>,
    unknown_notice: bool,
}

impl<'a> Scope<'a> {
    fn new(conn: &'a Connection, project: &'a str, study: i64) -> Result<Self, String> {
        let mut scope = Self {
            conn,
            project,
            study,
            keys: CredentialSnapshot::read(),
            notices: HashMap::new(),
            related: HashMap::new(),
            unknown_notice: false,
        };
        let mut query=conn.prepare("SELECT id FROM desktop_study_versions WHERE project=?1 AND study=?2 AND kind='notice' ORDER BY id DESC").map_err(db)?;
        let mut rows = query.query(params![project, study]).map_err(db)?;
        while let Some(row) = rows.next().map_err(db)? {
            let v = scope.load(row.get(0).map_err(db)?)?;
            if let Some(target) = v.data["target"].as_i64() {
                let id = v.data["source_id"].as_u64().map(|n| n as usize);
                let warning = v.data["summary"]
                    .as_str()
                    .unwrap_or("收到变更报告，暂不引用。")
                    .to_owned();
                if matches!(v.data["state"].as_str(), Some("withdrawn" | "corrected")) {
                    if let Ok(original) = scope.load(target) {
                        if original.digest == v.data["target_sha256"] {
                            for key in identity::keys(&original, id, true) {
                                scope.related.entry(key).or_insert_with(|| {
                                    format!("同一来源有变更记录 v{}。{warning}", v.id)
                                });
                            }
                        }
                    }
                }
                scope.notices.entry(target).or_default().push((id, warning));
            } else {
                // A damaged notice cannot be safely attributed.
                scope.unknown_notice = true;
            }
        }
        Ok(scope)
    }

    fn load(&self, id: i64) -> Result<Version, String> {
        let (mut v,body)=self.conn.query_row("SELECT session,kind,origin,created,digest,body FROM desktop_study_versions WHERE project=?1 AND study=?2 AND id=?3",
            params![self.project,self.study,id],|r|Ok((Version{id,session:r.get(0)?,kind:r.get(1)?,origin:r.get(2)?,created:r.get(3)?,digest:r.get(4)?,data:Value::Null,peer:None},r.get::<_,String>(5)?)))
            .optional().map_err(db)?.ok_or("此课题没有对应版本。")?;
        let obs = Observation {
            project: self.project,
            session: v.session,
            kind: &v.kind,
            origin: &v.origin,
            title: "",
            legacy: false,
        };
        v.data = if digest(self.study, &obs, &body) != v.digest {
            json!({"damaged":true})
        } else if let Ok(data) = serde_json::from_str(&body) {
            if secret(&data, &self.keys) {
                json!({"hidden":true})
            } else {
                data
            }
        } else {
            json!({"damaged":true})
        };
        Ok(v)
    }

    fn latest_before(
        &self,
        kind: &str,
        origin: &str,
        before: i64,
    ) -> Result<Option<Version>, String> {
        let id=self.conn.query_row(
            "SELECT id FROM desktop_study_versions WHERE project=?1 AND study=?2 AND kind=?3 AND origin=?4 AND id<?5 ORDER BY id DESC LIMIT 1",
            params![self.project,self.study,kind,origin,before], |r|r.get(0)).optional().map_err(db)?;
        id.map(|id| self.load(id)).transpose()
    }

    fn save(&self, kind: &str, session: i64, origin: &str, data: Value) -> Result<Version, String> {
        let title = data["question"].as_str().unwrap_or("课题更新").to_owned();
        if secret(&data, &self.keys) {
            return Err("材料中包含凭据，不能写入档案。".into());
        }
        append_to(
            self.conn,
            self.study,
            Observation {
                project: self.project,
                session,
                kind,
                origin,
                title: &title,
                legacy: false,
            },
            data,
        )?;
        self.latest_before(kind, origin, i64::MAX)?
            .ok_or_else(|| "派生记录未能写入当前课题。".into())
    }

    fn warning(
        &self,
        v: &Version,
        source: Option<usize>,
        depth: usize,
    ) -> Result<Option<String>, String> {
        if unavailable(v) || depth > 8 {
            return Ok(Some("关联版本不可读取，暂不引用。".into()));
        }
        if v.kind == "notice" {
            return Ok(None);
        }
        if v.kind == "analysis" && v.data["binding_unverified"] == true {
            return Ok(Some("启动时的输入关联无法核实，暂不引用。".into()));
        }
        if self.unknown_notice {
            return Ok(Some("变更记录无法核对，暂不引用课题结论。".into()));
        }
        if let Some((_, warning)) = self.notices.get(&v.id).and_then(|items| {
            items
                .iter()
                .find(|(id, _)| source.is_none() || id.is_none() || *id == source)
        }) {
            return Ok(Some(warning.clone()));
        }
        if !self.related.is_empty() {
            if let Some(message) = identity::keys(v, source, false)
                .iter()
                .find_map(|key| self.related.get(key))
            {
                return Ok(Some(message.clone()));
            }
        }
        let newer:bool=self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM desktop_study_versions WHERE project=?1 AND study=?2 AND session=?3 AND kind=?4 AND origin=?5 AND id>?6)",
            params![self.project,self.study,v.session,v.kind,v.origin,v.id],|r|r.get(0)).map_err(db)?;
        if newer {
            return Ok(Some("已有更新版本，旧记录仅供回查。".into()));
        }
        if !matches!(
            v.kind.as_str(),
            "validation" | "observation" | "briefing" | "analysis"
        ) {
            return Ok(None);
        }
        for edge in v.data["evidence"].as_array().into_iter().flatten() {
            let Some(id) = edge["version"].as_i64().filter(|id| *id < v.id) else {
                return Ok(Some("依据版本顺序异常，暂不引用。".into()));
            };
            let Ok(parent) = self.load(id) else {
                return Ok(Some(format!("依据 v{id} 已不可用，暂不引用。")));
            };
            if edge["digest"] != parent.digest {
                return Ok(Some(format!("依据 v{id} 校验失败，暂不引用。")));
            }
            let src = edge["source_id"].as_u64().map(|n| n as usize);
            if let Some(message) = self.warning(&parent, src, depth + 1)? {
                return Ok(Some(format!("依据 v{id} 需要重核。{message}")));
            }
        }
        Ok(None)
    }

    fn notice(&self, session: i64, op: Action) -> Result<(), String> {
        let Action::Notice {
            target,
            source_id,
            state,
            reason,
            source,
        } = op
        else {
            unreachable!()
        };
        let v = self.load(target)?;
        if v.data["pending"] == true
            || (v.kind == "analysis"
                && (v.data["receipt"].is_null() || v.data["receipt"]["status"] == "running"))
        {
            return Err("尚未收到完整回执，不能对临时记录登记变更。".into());
        }
        if unavailable(&v)
            || !matches!(
                v.kind.as_str(),
                "literature"
                    | "discovery"
                    | "analysis"
                    | "hypothesis"
                    | "observation"
                    | "validation"
            )
        {
            return Err("此版本无法登记变更。".into());
        }
        let label = match state.as_str() {
            "withdrawn" => "撤回",
            "corrected" => "更正",
            "contradicted" => "反证",
            _ => return Err("请选择有效变更类型。".into()),
        };
        if !field(&reason, 1024) || !field(&source, 512) {
            return Err("请提供变更原因及来源编号或链接。".into());
        }
        let mut what = format!("v{target}");
        if let Some(id) = source_id {
            let rows = v.data["sources"]
                .as_array()
                .or_else(|| v.data["evidence"]["sources"].as_array());
            let identified = match v.kind.as_str() {
                "literature" => rows.into_iter().flatten().filter(|s| s["id"] == id).count() == 1,
                "discovery" => v.data["papers"].as_array().is_some_and(|a| id <= a.len()),
                _ => false,
            };
            if id == 0 || !identified {
                return Err("无法唯一定位受影响的文献来源。".into());
            }
            what.push_str(&format!(" 来源 [{id}]"));
        }
        let body = json!({"question":format!("{what} · {label}报告"),"summary":format!("收到 {what} 的{label}报告，来源尚待核实，暂停引用相关判断。"),
            "target":target,"target_sha256":v.digest,"source_id":source_id,"state":state,"reason":reason,"source":source});
        let origin = format!("notice/{:x}", Sha256::digest(body.to_string()));
        if self.latest_before("notice", &origin, i64::MAX)?.is_none() {
            self.save("notice", session, &origin, body)?;
        }
        Ok(())
    }
}

pub(super) fn annotate(
    conn: &Connection,
    project: &str,
    study: i64,
    versions: &mut [Version],
) -> Result<(), String> {
    let scope = Scope::new(conn, project, study)?;
    for v in versions {
        if !unavailable(v) {
            if let Some(message) = scope.warning(v, None, 0)? {
                v.data["validation_warning"] = json!(message);
            } else if v.kind == "validation"
                && matches!(v.data["rule"].as_str(), Some("exact" | "intervals"))
            {
                // This is a view. The plan's own digest cannot be embedded in the
                // original body, and the template is never treated as evidence.
                v.data["template"] = observations::template(v);
            }
            v.peer = peer_review::for_version(&scope, v)?;
        }
    }
    Ok(())
}

pub(super) fn apply(
    conn: &Connection,
    project: &str,
    session: i64,
    study: i64,
    op: Action,
) -> Result<(), String> {
    if selected(conn, project, session, false)? != Some(study) {
        return Err("课题已切换。".into());
    }
    let scope = Scope::new(conn, project, study)?;
    match op {
        op @ Action::Review { .. } => peer_review::record(&scope, session, op),
        Action::Import { plan, file } => observations::import(&scope, session, plan, &file),
        op @ Action::Notice { .. } => scope.notice(session, op),
    }
}

/// The last valid brief is also the high water mark. Running twice, restarting
/// or replaying the same source creates no new plans and performs no I/O besides SQLite.
pub(super) fn reconcile(conn: &Connection, project: &str, study: i64) -> Result<(), String> {
    let scope = Scope::new(conn, project, study)?;
    let last=conn.query_row(
        "SELECT id FROM desktop_study_versions WHERE project=?1 AND study=?2 AND kind='briefing' ORDER BY id DESC LIMIT 1",
        params![project,study],|r|r.get(0)).optional().map_err(db)?;
    let after = if let Some(id) = last {
        let v = scope.load(id)?;
        v.data["through"]
            .as_i64()
            .filter(|n| *n > 0 && *n < id)
            .ok_or("上次变化简报校验未通过，自动对账已暂停。")?
    } else {
        0
    };
    let inputs=conn.prepare(
        "SELECT id FROM desktop_study_versions WHERE project=?1 AND study=?2 AND id>?3
        AND kind IN ('literature','analysis','discovery','hypothesis','observation','notice') ORDER BY id")
        .map_err(db)?.query_map(params![project,study,after],|row|row.get::<_,i64>(0))
        .map_err(db)?.collect::<Result<Vec<_>,_>>().map_err(db)?;
    let Some(mut through) = inputs.last().copied() else {
        return Ok(());
    };
    let mut changes = Vec::new();
    let mut evidence = Vec::new();
    let mut session = 0;
    for id in &inputs {
        let v = scope.load(*id)?;
        session = v.session;
        let (text, reference) = if let Some(warning) = scope.warning(&v, None, 0)? {
            (format!("v{id} · {warning}"), None)
        } else if matches!(v.kind.as_str(), "observation" | "notice") {
            (
                format!(
                    "v{id} · {}",
                    v.data["summary"].as_str().unwrap_or("记录已归档。")
                ),
                Some(link(&v, "summary")),
            )
        } else if let Some(p) = plans::generate(&scope, &v)? {
            if let Some(warning) = scope.warning(&p, None, 0)? {
                (format!("计划 v{} · {warning}", p.id), None)
            } else if let Some(o) = observations::automatic(&scope, &v)? {
                through = through.max(o.id);
                (
                    format!(
                        "v{id} → 对照 v{} · {}",
                        o.id,
                        o.data["summary"].as_str().unwrap_or("")
                    ),
                    Some(link(&o, "summary")),
                )
            } else {
                (
                    format!(
                        "v{id} → 计划 v{} · {}",
                        p.id,
                        p.data["summary"].as_str().unwrap_or("")
                    ),
                    Some(link(&p, "summary")),
                )
            }
        } else {
            (
                format!("v{id} · 已登记，等待完整回执。"),
                Some(link(&v, "$")),
            )
        };
        changes.push(text);
        if let Some(reference) = reference {
            evidence.push(reference)
        }
    }
    let count = changes.len();
    let omitted = count.saturating_sub(24);
    changes.drain(..omitted);
    evidence.drain(..evidence.len().saturating_sub(24));
    let summary = format!("课题新增 {count} 条记录。{}", changes.last().unwrap());
    let body = json!({"question":"课题变化简报","summary":summary,"after":after,"through":through,"changes":changes,"omitted":omitted,"evidence":evidence});
    scope.save("briefing", session, &format!("briefing/{through}"), body)?;
    Ok(())
}

#[cfg(test)]
mod discovery_notices;
#[cfg(test)]
mod peer_review_tests;
#[cfg(test)]
mod tests;

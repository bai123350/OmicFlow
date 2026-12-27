//! Immutable, manually approved test cases. Only the receipt ID, digest and
//! whitelisted call coordinates leave the archive. Never copy prompts or review text.
use super::*;
use kagent_core::agent::research_loop::{FacetCall, FacetTrace};

pub(crate) mod overlap;
mod replay;

const LIMIT: usize = 50;
const STALE: &str = "回执或样例版本已变化，请刷新后重新核准。";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Split {
    Train,
    Holdout,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct Spec {
    pub label: String,
    pub split: Split,
    pub role: String,
    pub require: String,
    pub avoid: String,
    expected: Vec<FacetCall>,
    failed: bool,
}

#[derive(Serialize, Deserialize, Clone)]
struct Receipt {
    id: i64,
    digest: String,
    target: i64,
    decision: String,
    lineage: String,
    complete: bool,
    observed: Vec<FacetCall>,
    failed: bool,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Case {
    source: Receipt,
    pub spec: Spec,
    pub revision: i64,
    archived: bool,
    pub hash: String,
}

fn valid_call(call: &FacetCall) -> bool {
    matches!(
        call.tool.as_str(),
        "pubmed" | "crossref" | "openalex" | "arxiv" | "doaj" | "nasa-ntrs"
    ) && call.turn > 0
        && (1..=64).contains(&call.facet)
        && call.page > 0
}

fn valid_calls(calls: &[FacetCall]) -> bool {
    calls.len() <= 64
        && calls.iter().all(valid_call)
        && calls.windows(2).all(|w| w[0].turn <= w[1].turn)
}

fn validate(spec: &Spec, keys: &CredentialSnapshot) -> Result<(), String> {
    let safe = |s: &str, length| {
        field(s, length)
            && s.trim() == s
            && !s.contains(['@', '/', '\\', ':', '<', '>'])
            && !keys.contains_key(s)
            && !s.to_ascii_lowercase().contains("sk-")
            && !s.split(|c: char| !c.is_ascii_digit()).any(|v| v.len() >= 7)
    };
    if !safe(&spec.label, 80)
        || (!spec.require.is_empty() && !safe(&spec.require, 160))
        || (!spec.avoid.is_empty() && !safe(&spec.avoid, 160))
        || (!spec.avoid.is_empty()
            && spec
                .require
                .to_lowercase()
                .contains(&spec.avoid.to_lowercase()))
        || !matches!(spec.role.as_str(), "support" | "counter" | "condition")
    {
        return Err("请填写脱敏标签与互不冲突的短语，移除凭据、地址和长编号。".into());
    }
    if !valid_calls(&spec.expected) {
        return Err("请按轮次顺序填写最多 64 条有效调用，分题和页码从 1 开始。".into());
    }
    Ok(())
}

fn receipt(scope: &Scope<'_>, session: i64, id: i64) -> Result<Option<Receipt>, String> {
    let v = scope.load(id)?;
    if unavailable(&v) || v.session != session {
        return Ok(None);
    }
    let (target, decision) = match v.kind.as_str() {
        "peer_review"
            if matches!(
                v.data["decision"].as_str(),
                Some("reject" | "needs_evidence")
            ) =>
        {
            let t = scope.load(v.data["target"].as_i64().ok_or(STALE)?)?;
            if t.session != session || unavailable(&t) || v.data["target_sha256"] != t.digest {
                return Ok(None);
            }
            (Some(t), v.data["decision"].as_str().unwrap())
        }
        "literature" | "analysis" => (None, "failure"),
        _ => return Ok(None),
    };
    let t = target.as_ref().unwrap_or(&v);
    let trace = serde_json::from_value::<FacetTrace>(t.data["evidence"]["facet_trace"].clone())
        .ok()
        .filter(|trace| {
            uuid::Uuid::parse_str(&trace.lineage).is_ok()
                && valid_calls(&trace.calls)
                && trace.calls.last().is_some_and(|c| c.turn <= trace.turns)
        });
    let failed = t.data["status"] == "failed"
        || t.data["receipt"]["status"] == "failed"
        || t.data["evidence"]["facets"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|r| r["failed_indexes"].as_u64().unwrap_or(0) > 0)
        });
    if target.is_none()
        && !failed
        && !trace
            .as_ref()
            .is_some_and(|tr| tr.calls.iter().any(|c| c.failed))
    {
        return Ok(None);
    }
    // A retry, another claim or a second reviewer cannot move this example
    // to the other partition. Hash the stable run identity, never the label.
    let key = trace
        .as_ref()
        .map_or(t.origin.as_str(), |tr| tr.lineage.as_str());
    let lineage = format!("{:x}", Sha256::digest(key.as_bytes()));
    Ok(Some(Receipt {
        id,
        digest: v.digest.clone(),
        target: t.id,
        decision: decision.to_string(),
        lineage,
        complete: trace.as_ref().is_some_and(|tr| tr.complete) && t.data["pending"] != true,
        observed: trace.map_or_else(Vec::new, |tr| tr.calls),
        failed,
    }))
}

fn schema(c: &Connection) -> Result<(), String> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS desktop_regression_cases(
        project TEXT NOT NULL, session INTEGER NOT NULL, study INTEGER NOT NULL,
        source INTEGER NOT NULL, revision INTEGER NOT NULL, lineage TEXT NOT NULL,
        partition TEXT NOT NULL, body TEXT NOT NULL, hash TEXT NOT NULL,
        PRIMARY KEY(project,session,study,source,revision),
        FOREIGN KEY(project,study) REFERENCES desktop_studies(project,id) ON DELETE CASCADE,
        FOREIGN KEY(session) REFERENCES desktop_chat_sessions(id) ON DELETE CASCADE
    )",
    )
    .map_err(db)
}

fn fingerprint(
    project: &str,
    session: i64,
    study: i64,
    source: i64,
    revision: i64,
    body: &str,
) -> String {
    format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&(project, session, study, source, revision, body)).unwrap()
        )
    )
}

pub(crate) fn current(
    c: &Connection,
    project: &str,
    session: i64,
    study: Option<i64>,
) -> Result<Vec<Case>, String> {
    let Some(study) = study else {
        return Ok(vec![]);
    };
    schema(c)?;
    let keys = CredentialSnapshot::read();
    let mut stmt = c
        .prepare(
            "SELECT source,revision,body,hash,lineage,partition FROM desktop_regression_cases r
        WHERE project=?1 AND session=?2 AND study=?3 AND NOT EXISTS(
            SELECT 1 FROM desktop_regression_cases n WHERE n.project=r.project AND n.study=r.study
            AND n.session=r.session AND n.source=r.source AND n.revision>r.revision)
        ORDER BY source DESC",
        )
        .map_err(db)?;
    let mut rows = stmt.query(params![project, session, study]).map_err(db)?;
    let mut items = vec![];
    while let Some(r) = rows.next().map_err(db)? {
        let source: i64 = r.get(0).map_err(db)?;
        let revision: i64 = r.get(1).map_err(db)?;
        let body: String = r.get(2).map_err(db)?;
        let hash: String = r.get(3).map_err(db)?;
        if hash != fingerprint(project, session, study, source, revision, &body) {
            return Err(STALE.into());
        }
        let mut item: Case = serde_json::from_str(&body).map_err(|_| STALE)?;
        if item.source.id != source
            || item.revision != revision
            || item.source.lineage != r.get::<_, String>(4).map_err(db)?
            || item.partition() != r.get::<_, String>(5).map_err(db)?
        {
            return Err(STALE.into());
        }
        if !item.archived {
            validate(&item.spec, &keys)?;
            item.hash = hash;
            items.push(item);
        }
    }
    Ok(items)
}

impl Case {
    fn partition(&self) -> &'static str {
        match self.spec.split {
            Split::Train => "train",
            Split::Holdout => "holdout",
        }
    }
    pub(crate) fn report(&self) -> Value {
        replay::report(self)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Change {
    source: i64,
    digest: String,
    revision: i64,
    spec: Option<Spec>,
    confirmed: bool,
}

pub(crate) fn save(
    c: &Connection,
    project: &str,
    session: i64,
    study: i64,
    change: Change,
) -> Result<(), String> {
    let scope = Scope::new(c, project, study)?;
    let source = receipt(&scope, session, change.source)?.ok_or(STALE)?;
    if !change.confirmed || source.digest != change.digest {
        return Err(STALE.into());
    }
    let cases = current(c, project, session, Some(study))?;
    let prior = cases.iter().find(|case| case.source.id == change.source);
    if prior.map_or(0, |case| case.revision) != change.revision {
        return Err(STALE.into());
    }
    if prior.is_none() && cases.len() >= LIMIT {
        return Err("已达 50 条，请先归档不再使用的样例。".into());
    }
    let revision = c
        .query_row(
            "SELECT coalesce(max(revision),0)+1 FROM desktop_regression_cases
        WHERE project=?1 AND session=?2 AND study=?3 AND source=?4",
            params![project, session, study, source.id],
            |r| r.get::<_, i64>(0),
        )
        .map_err(db)?;
    let archived = change.spec.is_none();
    let spec = change
        .spec
        .or_else(|| prior.map(|case| case.spec.clone()))
        .ok_or(STALE)?;
    validate(&spec, &scope.keys)?;
    let item = Case {
        source,
        spec,
        revision,
        archived,
        hash: String::new(),
    };
    let other = c
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM desktop_regression_cases
        WHERE project=?1 AND session=?2 AND study=?3 AND lineage=?4 AND partition<>?5)",
            params![
                project,
                session,
                study,
                item.source.lineage,
                item.partition()
            ],
            |r| r.get::<_, bool>(0),
        )
        .map_err(db)?;
    if other {
        return Err("同一回执、复核或续查已在另一分组，不能混用训练与留出样例。".into());
    }
    let body = serde_json::to_string(&item).map_err(|e| e.to_string())?;
    let hash = fingerprint(project, session, study, item.source.id, revision, &body);
    c.execute("INSERT INTO desktop_regression_cases(project,session,study,source,revision,lineage,partition,body,hash)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",params![project,session,study,item.source.id,revision,item.source.lineage,item.partition(),body,hash]).map_err(db)?;
    Ok(())
}

pub(crate) fn sources(
    c: &Connection,
    project: &str,
    session: i64,
    study: Option<i64>,
) -> Result<Value, String> {
    let Some(study) = study else {
        return Ok(json!([]));
    };
    let scope = Scope::new(c, project, study)?;
    let mut stmt = c
        .prepare(
            "SELECT id FROM desktop_study_versions WHERE project=?1 AND session=?2 AND study=?3
        AND kind IN ('peer_review','literature','analysis') ORDER BY id DESC LIMIT 60",
        )
        .map_err(db)?;
    let mut rows = stmt.query(params![project, session, study]).map_err(db)?;
    let mut list = vec![];
    while let Some(r) = rows.next().map_err(db)? {
        if let Some(row) = receipt(&scope, session, r.get(0).map_err(db)?)? {
            list.push(row);
        }
    }
    Ok(json!(list))
}

#[cfg(test)]
mod tests;

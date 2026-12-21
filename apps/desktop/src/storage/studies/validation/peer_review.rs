//! A review is a human opinion about one immutable claim or run, never a source.
use super::*;

#[derive(Serialize)]
pub(crate) struct PeerReviews {
    can_accept: Vec<bool>,
    entries: Vec<Value>,
    incomplete: bool,
}

fn origin(target: i64) -> String {
    format!("review/v{target}")
}

// Use the host assessment as saved. Neither a quoted string supplied by the
// reviewer nor another review can satisfy a missing evidence requirement.
fn supported(data: &Value, index: usize, claim: &Value) -> bool {
    let Ok(status) =
        literature_summary::ClaimStatus::deserialize(&data["assessment"]["claims"][index])
    else {
        return false;
    };
    status.traceable()
        && status.matched_entries.iter().any(|&i| {
            let quote = &claim["evidence"][i];
            quote["relation"] == "supports"
                && quote["quote"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty())
                && status
                    .supporting_source_ids
                    .iter()
                    .any(|id| quote["source_id"] == *id)
        })
}

fn targets(v: &Version) -> Option<Vec<bool>> {
    let d = &v.data;
    if unavailable(v) || d["pending"] == true {
        return None;
    }
    match v.kind.as_str() {
        "literature" => {
            let claims = d["evidence"]["claims"].as_array()?;
            if claims.is_empty() {
                return None;
            }
            Some(
                claims
                    .iter()
                    .enumerate()
                    .map(|(i, c)| supported(d, i, c))
                    .collect(),
            )
        }
        "analysis" if !d["receipt"].is_null() && d["receipt"]["status"] != "running" => {
            Some(vec![plans::analysis_ready(d)])
        }
        _ => None,
    }
}

pub(super) fn record(scope: &Scope<'_>, session: i64, op: Action) -> Result<(), String> {
    let Action::Review {
        target,
        digest,
        claim,
        reviewer,
        decision,
        reason,
    } = op
    else {
        unreachable!()
    };
    let v = scope.load(target)?;
    if v.digest != digest || scope.warning(&v, None, 0)?.is_some() {
        return Err("依据已变更或不可核实，请刷新后重新复核。".into());
    }
    let index = match (v.kind.as_str(), claim) {
        ("literature", Some(i)) => i,
        ("analysis", None) => 0,
        _ => return Err("请选择一条文献判断或一份分析回执。".into()),
    };
    let allowed = targets(&v)
        .and_then(|items| items.get(index).copied())
        .ok_or("未找到可复核的判断或完整回执。")?;
    match decision.as_str() {
        "accept" if !allowed => return Err("证据尚有缺口或冲突，请选择补证或退回。".into()),
        "accept" | "needs_evidence" | "reject" => {}
        _ => return Err("请选择有效的复核意见。".into()),
    }
    let reviewer = reviewer.trim();
    let reason = reason.trim();
    if !field(reviewer, 64)
        || reason.is_empty()
        || reason.chars().count() > 1024
        || reason.chars().any(|c| c.is_control() && c != '\n')
    {
        return Err("请填写复核人（最多 64 字）和理由（最多 1024 字）。".into());
    }
    let body = json!({"target":target,"target_sha256":digest,"claim":claim,
                      "reviewer":reviewer,"decision":decision,"reason":reason});
    scope.save("peer_review", session, &origin(target), body)?;
    Ok(())
}

pub(super) fn for_version(scope: &Scope<'_>, v: &Version) -> Result<Option<PeerReviews>, String> {
    let Some(mut can_accept) = targets(v) else {
        return Ok(None);
    };
    if !v.data["validation_warning"].is_null() {
        can_accept.fill(false);
    }
    // Keep archive reads bounded even after many reviewers. Check the digest of
    // each opinion and the link back to its target before displaying any text.
    const LIMIT: usize = 64;
    let mut stmt = scope
        .conn
        .prepare(
            "SELECT id FROM desktop_study_versions WHERE project=?1 AND study=?2
         AND kind='peer_review' AND origin=?3 ORDER BY id DESC LIMIT ?4",
        )
        .map_err(db)?;
    let ids = stmt
        .query_map(
            params![scope.project, scope.study, origin(v.id), LIMIT + 1],
            |r| r.get(0),
        )
        .map_err(db)?;
    let mut entries = Vec::new();
    let mut incomplete = false;
    for (i, id) in ids.enumerate() {
        if i == LIMIT {
            incomplete = true;
            break;
        }
        let review = scope.load(id.map_err(db)?)?;
        let data = &review.data;
        if unavailable(&review) || data["target"] != v.id || data["target_sha256"] != v.digest {
            incomplete = true;
            continue;
        }
        entries.push(
            json!({"id":review.id,"created":review.created,"session":review.session,
            "claim":data["claim"],"reviewer":data["reviewer"],
            "decision":data["decision"],"reason":data["reason"]}),
        );
    }
    Ok(Some(PeerReviews {
        can_accept,
        entries,
        incomplete,
    }))
}

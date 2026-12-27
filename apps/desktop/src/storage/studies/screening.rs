//! Study-level screening binds each round to immutable archive IDs and hashes.
//! Only explicit human decisions can admit a paper to the evidence matrix.
use super::*;
use std::collections::{BTreeSet, HashMap, HashSet};

mod candidates;
pub(super) mod export;
mod identity;
mod known;
mod ledger;
mod reviews;
#[cfg(test)]
mod tests;
mod zotero;
use candidates::rows;
pub(crate) use identity::hypothesis_families;
use ledger::{ensure, Round};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Source {
    #[serde(default)]
    pub blocked: bool,
    pub version: i64,
    pub digest: String,
    pub locator: String,
    pub database: String,
    pub level: String,
    pub text: String,
    pub page: Option<u32>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Paper {
    pub id: String,
    pub title: String,
    pub urls: Vec<String>,
    pub sources: Vec<Source>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zotero_key: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Decision {
    Include,
    Exclude,
    Review,
    Pending,
}

#[derive(Serialize)]
struct History {
    decision: Decision,
    reason: String,
    created: String,
}

#[derive(Serialize)]
struct Row {
    #[serde(skip_serializing_if = "Option::is_none")]
    review: Option<Value>,
    profile: identity::Profile,
    #[serde(flatten)]
    paper: Paper,
    blocked: bool,
    suggestion: Decision,
    reason: String,
    quote: String,
    decision: Decision,
    history: Vec<History>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    Read {
        round: Option<i64>,
    },
    LockKnown {
        study: i64,
        revision: i64,
        after: i64,
        entries: String,
    },
    CheckKnown {
        study: i64,
        revision: i64,
        id: i64,
        version: i64,
        round: Option<i64>,
    },
    Create {
        study: i64,
        revision: i64,
        include: String,
        exclude: String,
        versions: Vec<i64>,
        #[serde(default)]
        independent: bool,
    },
    Assess {
        study: i64,
        round: i64,
        revision: i64,
        ballot: reviews::Ballot,
    },
    Extend {
        study: i64,
        revision: i64,
        round: i64,
        versions: Vec<i64>,
    },
    Pause {
        study: i64,
        revision: i64,
        round: i64,
        paused: bool,
    },
    Decide {
        study: i64,
        revision: i64,
        round: i64,
        ids: Vec<String>,
        decision: Decision,
        reason: String,
    },
    Identity {
        study: i64,
        revision: i64,
        round: i64,
        pair: identity::Pair,
    },
    Export {
        study: i64,
        revision: i64,
        round: i64,
    },
    ExportCsl {
        study: i64,
        revision: i64,
        round: i64,
    },
    Zotero {
        study: i64,
        revision: i64,
        round: i64,
        entries: Vec<zotero::Entry>,
        selected: Option<Vec<usize>>,
    },
    Unlink {
        study: i64,
        revision: i64,
        round: i64,
        id: String,
        key: String,
    },
}

pub(super) fn rounds(
    c: &Connection,
    p: &str,
    session: i64,
) -> Result<(Option<i64>, Vec<i64>), String> {
    ensure(c)?;
    let study = selected(c, p, session, false)?;
    let list = c
        .prepare("SELECT round FROM desktop_screen_rounds WHERE study=?1 ORDER BY round DESC")
        .map_err(db)?
        .query_map([study], |r| r.get(0))
        .map_err(db)?
        .collect::<Result<_, _>>()
        .map_err(db)?;
    Ok((study, list))
}

pub(super) fn marked(
    c: &Connection,
    p: &str,
    session: i64,
    study: i64,
    round: i64,
) -> Result<Vec<(Paper, bool)>, String> {
    let (active, all) = rounds(c, p, session)?;
    if active != Some(study) || !all.contains(&round) {
        return Err("请核对当前课题和筛选轮次。".into());
    }
    let cycle = Round::load(c, study, round)?;
    let papers = rows(c, p, &cycle)?
        .into_iter()
        .filter(|r| r.decision == Decision::Include)
        .map(|mut r| {
            if cycle.panel.is_some() && all.first() != Some(&round) {
                r.blocked = true;
            }
            if !r.blocked {
                r.paper.sources.retain(|s| !s.blocked);
            }
            (r.paper, r.blocked)
        })
        .collect();
    Ok(papers)
}

pub(super) fn run(
    c: &Connection,
    p: &str,
    session: i64,
    request: Request,
) -> Result<Value, String> {
    let (active, all) = rounds(c, p, session)?;
    let Some(study) = active else {
        if matches!(request, Request::Read { round: None }) {
            return Ok(
                json!({"study":null,"title":"","revision":0,"rounds":[],"snapshots":[],"current":null}),
            );
        }
        return Err("未选中课题。".into());
    };
    let title: String = c
        .query_row(
            "SELECT title FROM desktop_studies WHERE id=?1 AND project=?2",
            params![study, p],
            |r| r.get(0),
        )
        .map_err(db)?;
    let latest = all.first().copied().unwrap_or(0);
    let revision: i64 = c
        .query_row(
            "SELECT coalesce(max(revision),0) FROM desktop_screen_rounds WHERE study=?1",
            [study],
            |r| r.get(0),
        )
        .map_err(db)?;
    let check = |scope: i64, expected: i64| {
        if scope != study || revision != expected {
            return Err("课题或筛选记录已变化，请刷新后重试。".to_string());
        }
        Ok(())
    };
    let mut version = revision;
    let known = known::Scope {
        c,
        project: p,
        session,
        study,
    };
    let current = match request {
        Request::LockKnown {
            study: scope,
            revision,
            after,
            entries,
        } => {
            check(scope, revision)?;
            return Ok(json!({"known":known.lock(after,&entries)?}));
        }
        Request::CheckKnown {
            study: scope,
            revision,
            id,
            version,
            round,
        } => {
            check(scope, revision)?;
            return known.check(id, version, round);
        }
        Request::Read { round } => match round.or_else(|| all.first().copied()) {
            Some(n) => Some(Round::load(c, study, n)?),
            None => None,
        },
        Request::Export {
            study: scope,
            revision,
            round,
        } => {
            check(scope, revision)?;
            let cycle = Round::load(c, study, round)?;
            return Ok(json!({"csv":export::export(&cycle,rows(c,p,&cycle)?)?}));
        }
        Request::ExportCsl {
            study: scope,
            revision,
            round,
        } => {
            check(scope, revision)?;
            let cycle = Round::load(c, study, round)?;
            return Ok(json!({"csl":zotero::export(&rows(c,p,&cycle)?)?}));
        }
        Request::Create {
            study: scope,
            revision,
            include,
            exclude,
            versions,
            independent,
        } => {
            check(scope, revision)?;
            version += 1;
            let mut cycle = Round::new(study, latest + 1, include, exclude)?;
            if independent {
                cycle.panel = Some(Default::default());
            }
            cycle.extend(c, p, versions)?;
            cycle.save(c, version)?;
            Some(cycle)
        }
        change => {
            let (scope, expected, n) = match &change {
                Request::Extend {
                    study,
                    revision,
                    round,
                    ..
                }
                | Request::Decide {
                    study,
                    revision,
                    round,
                    ..
                }
                | Request::Identity {
                    study,
                    revision,
                    round,
                    ..
                }
                | Request::Assess {
                    study,
                    round,
                    revision,
                    ..
                }
                | Request::Pause {
                    study,
                    revision,
                    round,
                    ..
                }
                | Request::Zotero {
                    study,
                    revision,
                    round,
                    ..
                }
                | Request::Unlink {
                    study,
                    revision,
                    round,
                    ..
                } => (*study, *revision, *round),
                _ => unreachable!(),
            };
            check(scope, expected)?;
            if latest != n {
                return Err("历史轮次只读，请切回最新一轮。".into());
            }
            let mut cycle = Round::load(c, study, n)?;
            version += 1;
            match change {
                Request::Pause { paused, .. } => cycle.paused = paused,
                _ if cycle.paused => return Err("请先恢复本轮筛选。".into()),
                Request::Extend { .. } | Request::Decide { .. } if cycle.panel.is_some() => {
                    return Err("独立筛选只接受分席提交，增补来源或修改决定请另建一轮。".into())
                }
                Request::Assess { ballot, .. } => {
                    reviews::submit(c, p, &mut cycle, version, ballot)?
                }
                Request::Extend { versions, .. } => cycle.extend(c, p, versions)?,
                Request::Identity { pair, .. } => {
                    let papers = rows(c, p, &cycle)?;
                    identity::record(&mut cycle, &papers, pair)?;
                }
                Request::Zotero {
                    entries, selected, ..
                } => {
                    let preview = zotero::preview(&rows(c, p, &cycle)?, &entries)?;
                    let Some(indices) = selected else {
                        return Ok(json!({"preview":preview}));
                    };
                    zotero::apply(&mut cycle, &entries, &preview, &indices)?;
                }
                Request::Unlink { id, key, .. } => {
                    if cycle.zotero.get(&id) != Some(&key) {
                        return Err("引文键映射已变更，请刷新重试。".into());
                    }
                    cycle.zotero.remove(&id);
                }
                Request::Decide {
                    ids,
                    decision,
                    reason,
                    ..
                } => cycle.decide(c, p, version, ids, decision, &reason)?,
                _ => unreachable!(),
            }
            cycle.save(c, version)?;
            Some(cycle)
        }
    };
    let current = match current {
        Some(round) => {
            let papers = rows(c, p, &round)?;
            json!({"round":round.round,"include":round.include,"exclude":round.exclude,"paused":round.paused,
                "identity":identity::view(&round,&papers)?,
                "independent":round.panel.is_some(),
                "versions":round.pins.iter().map(|pin|pin.version).collect::<Vec<_>>(),"rows":papers})
        }
        None => Value::Null,
    };
    let snapshots = candidates::snapshots(c, p, study)?;
    let response = json!({"study":study,"title":title,"revision":version,"rounds":ledger::list(c,study)?,"snapshots":snapshots,"current":current,
        "known":known.list()?});
    if secret(&response, &CredentialSnapshot::read()) {
        return Err("筛选记录包含已配置的凭据，已停止显示。".into());
    }
    Ok(response)
}

pub(crate) fn audit(c: &Connection, p: &str, session: i64) -> Result<Value, String> {
    let (study, numbers) = rounds(c, p, session)?;
    let Some((study, &n)) = study.zip(numbers.first()) else {
        return Ok(Value::Null);
    };
    let cycle = Round::load(c, study, n)?;
    let rows = rows(c, p, &cycle)?;
    let mut decided = 0;
    let mut overrides = 0;
    let mut revised = 0;
    let mut blocked = 0;
    for r in &rows {
        if !matches!(r.decision, Decision::Pending) {
            decided += 1;
            if r.decision != r.suggestion {
                overrides += 1;
            }
        }
        if r.history.len() > 1 {
            revised += 1;
        }
        if r.blocked {
            blocked += 1;
        }
    }
    Ok(
        json!({"round":n,"total":rows.len(),"decided":decided,"overrides":overrides,"revised":revised,"blocked":blocked}),
    )
}

#[tauri::command]
pub(crate) async fn study_screening(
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
        .run(move |mut c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            report_exports::active_session(&tx, Some(session_id))?;
            let result = run(&tx, &project, session_id, request)?;
            tx.commit().map_err(db)?;
            Ok(result)
        })
        .await?;
    if let Value::String(csv) = result["csv"].take() {
        let path = projects.deliver_screening(project_path, csv, false).await?;
        return Ok(json!({"path":path}));
    }
    if let Value::String(csl) = result["csl"].take() {
        let path = projects.deliver_screening(project_path, csl, true).await?;
        return Ok(json!({"path":path}));
    }
    Ok(result)
}

#[cfg(test)]
pub(crate) fn fixture(c: &Connection) -> (i64, i64) {
    let s = create(c, "A", 1, "Study").unwrap();
    append_to(c,s,Observation{project:"A",session:1,kind:"literature",origin:"source",title:"Study",legacy:false},json!({
        "question":"Sample","sources":[{"id":1,"title":"Study","urls":["https://doi.org/10.1234/abc"]}],
        "evidence":{"sources":[{"id":1,"title":"Study","level":"fulltext_excerpt","text":"Study results: 12.5 mg per day.","page":3}]}
    })).unwrap();
    let version = c.last_insert_rowid();
    let page = run(
        c,
        "A",
        1,
        Request::Create {
            study: s,
            independent: false,
            revision: 0,
            include: "Study\nresults".into(),
            exclude: "simulation".into(),
            versions: vec![version],
        },
    )
    .unwrap();
    let id = page["current"]["rows"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    run(
        c,
        "A",
        1,
        Request::Decide {
            study: s,
            revision: 1,
            round: 1,
            ids: vec![id],
            decision: Decision::Include,
            reason: "checked".into(),
        },
    )
    .unwrap();
    (s, 1)
}

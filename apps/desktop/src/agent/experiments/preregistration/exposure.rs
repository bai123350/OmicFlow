//! First disclosure and automated selection are distinct from completing a run.
//! Database order resolves events within the same second, even across restarts.
use super::*;
use serde_json::{json, Value};

pub(in crate::agent::experiments) fn ensure(c: &Connection) -> Result<(), String> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS desktop_score_events(
 seq INTEGER PRIMARY KEY,project TEXT NOT NULL,session_id INTEGER NOT NULL,
 run_id TEXT NOT NULL,kind TEXT NOT NULL,ts INTEGER NOT NULL DEFAULT(unixepoch()),
 UNIQUE(project,session_id,run_id,kind));",
    )
    .map_err(db)
}
pub(in crate::agent::experiments) fn event(
    c: &Connection,
    p: &str,
    s: i64,
    id: &str,
    kind: &str,
) -> Result<(), String> {
    ensure(c)?;
    c.execute("INSERT OR IGNORE INTO desktop_score_events(project,session_id,run_id,kind) VALUES(?1,?2,?3,?4)",params![p,s,id,kind]).map_err(db)?;
    Ok(())
}

fn scored(run: &records::Run) -> bool {
    run.receipt.as_ref().is_some_and(|v| {
        v["status"] == "succeeded" && v["metrics"].as_object().is_some_and(|m| !m.is_empty())
    })
}

// A paged view may fetch every run to assemble its index but only show a few scores.
pub(in crate::agent::experiments) async fn disclose_ids(
    store: &ChatStore,
    project: String,
    session: i64,
    ids: Vec<String>,
) -> Result<(), String> {
    store
        .run(move |mut c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            records::check_active(&tx, session)?;
            for id in ids {
                records::check_id(&id)?;
                if records::lookup(&tx, &project, session, &id)?
                    .as_ref()
                    .is_some_and(scored)
                {
                    event(&tx, &project, session, &id, "shown")?;
                }
            }
            tx.commit().map_err(db)
        })
        .await
}

pub(in crate::agent::experiments) async fn disclose(
    store: &ChatStore,
    runs: &[records::Run],
) -> Result<(), String> {
    let ids: Vec<_> = runs
        .iter()
        .filter(|r| scored(r))
        .map(|r| (r.project.clone(), r.session_id, r.run_id.clone()))
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    store
        .run(move |mut c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            for (p, s, id) in ids {
                records::check_active(&tx, s)?;
                if records::lookup(&tx, &p, s, &id)?.is_some() {
                    event(&tx, &p, s, &id, "shown")?;
                }
            }
            tx.commit().map_err(db)
        })
        .await
}

#[derive(Default, Serialize)]
struct Use {
    locked: Option<(i64, i64)>,
    ready: Option<(i64, i64)>,
    shown: Option<(i64, i64)>,
    selected: Option<(i64, i64)>,
    input: Option<String>,
    members: Option<String>,
}
#[derive(Default)]
pub(super) struct History {
    runs: BTreeMap<String, Use>,
    inputs: BTreeMap<String, BTreeSet<String>>,
    members: BTreeMap<String, BTreeSet<String>>,
}

impl History {
    pub(super) fn load(c: &Connection, p: &str, s: i64) -> Result<Self, String> {
        ensure(c)?;
        let mut h = Self::default();
        let mut q=c.prepare("SELECT run_id,kind,seq,ts FROM desktop_score_events WHERE project=?1 AND session_id=?2").map_err(db)?;
        let mut rows = q.query(params![p, s]).map_err(db)?;
        while let Some(row) = rows.next().map_err(db)? {
            let record = h.runs.entry(row.get(0).map_err(db)?).or_default();
            let time = Some((row.get(2).map_err(db)?, row.get(3).map_err(db)?));
            match row.get::<_, String>(1).map_err(db)?.as_str() {
                "locked" => record.locked = time,
                "ready" => record.ready = time,
                "shown" => record.shown = time,
                "selected" => record.selected = time,
                _ => {}
            }
        }
        let mut q = c
            .prepare(
                "SELECT run_id,spec,receipt FROM desktop_experiment_runs
 WHERE project=?1 AND session_id=?2 AND receipt IS NOT NULL",
            )
            .map_err(db)?;
        let mut rows = q.query(params![p, s]).map_err(db)?;
        while let Some(row) = rows.next().map_err(db)? {
            let id: String = row.get(0).map_err(db)?;
            let spec: String = row.get(1).map_err(db)?;
            let raw: String = row.get(2).map_err(db)?;
            let Ok(run) = serde_json::from_str::<records::Run>(&spec) else {
                continue;
            };
            if run.run_id != id || run.project != p || run.session_id != s {
                continue;
            }
            let Some(v) = serde_json::from_str(&raw)
                .ok()
                .and_then(|v| super::super::checked_archive_receipt(&spec, v))
            else {
                continue;
            };
            if v["status"] != "succeeded" {
                continue;
            }
            let Some(sha) = v["input_sha256"].as_str() else {
                continue;
            };
            let r = h.runs.entry(id.clone()).or_default();
            r.input = Some(sha.to_owned());
            h.inputs
                .entry(sha.to_owned())
                .or_default()
                .insert(id.clone());
            r.members = samples::members(c, p, s, &id);
            if let Some(key) = &r.members {
                h.members.entry(key.clone()).or_default().insert(id);
            }
        }
        Ok(h)
    }

    fn related<'a>(&'a self, r: &Use) -> impl Iterator<Item = &'a String> {
        let a = r.input.as_ref().and_then(|key| self.inputs.get(key));
        let b = r.members.as_ref().and_then(|key| self.members.get(key));
        a.into_iter().flatten().chain(
            b.into_iter()
                .flatten()
                .filter(move |id| !a.is_some_and(|set| set.contains(*id))),
        )
    }
    pub(super) fn classify(&self, e: &Entry) -> &'static str {
        if e.body.kind == Kind::Repeat {
            return "repeat";
        }
        let Some(r) = self.runs.get(&e.run_id) else {
            return "unknown";
        };
        let Some((lock, _)) = r.locked else {
            return "unknown";
        };
        if r.input.is_none() || r.input != e.input_sha256 {
            return "unknown";
        }
        let mut missing = false;
        for id in self.related(r) {
            let u = &self.runs[id];
            if [u.shown, u.selected]
                .into_iter()
                .flatten()
                .any(|(seq, _)| seq < lock)
            {
                return "exploratory";
            }
            missing |= u.ready.is_none();
        }
        if missing {
            "unknown"
        } else {
            "prospective"
        }
    }
    pub(super) fn report(&self, e: &Entry) -> Value {
        let current = self.runs.get(&e.run_id);
        let related = current
            .into_iter()
            .flat_map(|r| self.related(r))
            .filter(|id| *id != &e.run_id);
        let mut history = Vec::new();
        let mut total = 0;
        for id in related {
            let u = &self.runs[id];
            total += 1;
            let prior = [u.shown, u.selected]
                .into_iter()
                .flatten()
                .any(|(seq, _)| current.and_then(|r| r.locked).is_some_and(|t| seq < t.0));
            if history.len() < 20
                || (prior && history.last().is_some_and(|v: &Value| v["prior"] == false))
            {
                if history.len() == 20 {
                    history.pop();
                }
                history.push(json!({"id":id,"events":u,"prior":prior}));
                history.sort_by_key(|v| v["prior"] != true);
            }
        }
        json!({"classification":self.classify(e),"current":current,"related":history,"total":total})
    }
}

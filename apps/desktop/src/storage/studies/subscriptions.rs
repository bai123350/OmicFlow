//! Explicit subscriptions to public bibliographic metadata. Network acquisition
//! runs outside both the session gate and the SQLite transaction.
use super::*;
use crate::{
    network,
    research::{doi, extensions::ExtensionPreferences, sources},
};
use std::time::Duration;
use uuid::Uuid;

mod fetch;
mod ledger;
#[cfg(test)]
use fetch::{crossref, openalex};
use ledger::finish;
pub(super) use ledger::publication_notices;

#[cfg(test)]
mod tests;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct Notice {
    kind: String,
    doi: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Paper {
    title: String,
    pmid: Option<String>,
    doi: Option<String>,
    notices: Vec<Notice>,
}

#[derive(Serialize, Deserialize)]
struct Impact {
    study: i64,
    version: i64,
}

#[derive(Serialize, Deserialize)]
struct Update {
    created: i64,
    kind: String,
    paper: Paper,
    impact: Vec<Impact>,
    revision: Option<i64>,
    #[serde(default)]
    sections: Vec<usize>,
    #[serde(default)]
    manuscript_unavailable: bool,
}

#[derive(Serialize)]
pub(crate) struct Subscription {
    id: String,
    kind: String,
    term: String,
    interval_hours: i64,
    paused: bool,
    checked: Option<i64>,
    next_check: i64,
    error: Option<String>,
    running: bool,
    updates: Vec<Update>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Change {
    Create {
        kind: String,
        term: String,
        interval_hours: i64,
    },
    Pause {
        id: String,
        paused: bool,
    },
    Delete {
        id: String,
    },
}

struct Job {
    id: String,
    project: String,
    session: i64,
    kind: String,
    term: String,
    token: String,
    first: bool,
}

fn ensure(c: &Connection) -> Result<(), String> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS desktop_research_subscriptions(
            id TEXT PRIMARY KEY, project TEXT NOT NULL, session_id INTEGER NOT NULL REFERENCES desktop_chat_sessions(id) ON DELETE CASCADE,
            kind TEXT NOT NULL,term TEXT NOT NULL,interval_hours INTEGER NOT NULL,
            paused INTEGER NOT NULL DEFAULT 0, next_check INTEGER NOT NULL DEFAULT(unixepoch()),checked INTEGER,error TEXT,
            token TEXT, lease INTEGER NOT NULL DEFAULT 0,UNIQUE(project,session_id,kind,term));
        CREATE INDEX IF NOT EXISTS desktop_subscriptions_due ON desktop_research_subscriptions(paused,next_check);
        CREATE TABLE IF NOT EXISTS desktop_research_updates(
            id INTEGER PRIMARY KEY, subscription TEXT NOT NULL REFERENCES desktop_research_subscriptions(id) ON DELETE CASCADE,
            created INTEGER NOT NULL, payload TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS desktop_update_history ON desktop_research_updates(subscription,id DESC);
        CREATE TABLE IF NOT EXISTS desktop_research_seen(
            subscription TEXT NOT NULL REFERENCES desktop_research_subscriptions(id) ON DELETE CASCADE,
            article TEXT NOT NULL, fingerprint TEXT NOT NULL, PRIMARY KEY(subscription,article));"
    ).map_err(db)
}

fn valid(kind: &str, term: &str) -> bool {
    !term.is_empty()
        && !term.chars().any(char::is_control)
        && !crate::models::contains_provider_key(term)
        && match kind {
            "query" => sources::public_query(term),
            "pmid" => kagent_core::agent::research_loop::valid_pmid(term),
            "doi" => doi::resolver_url(term).is_some(),
            _ => false,
        }
}

fn modify(c: &Connection, project: &str, session: i64, change: Change) -> Result<(), String> {
    let n = match change {
        Change::Create { kind, term, interval_hours } => {
            let mut term = term.trim().to_owned();
            if !valid(&kind, &term) || ![6, 24, 168].contains(&interval_hours) {
                return Err("请提供有效的公开检索词、DOI 或 PMID，并选择查新周期。".into());
            }
            if kind == "doi" {
                term.make_ascii_lowercase();
            }
            c.execute(
                "INSERT OR IGNORE INTO desktop_research_subscriptions
                 (id,project,session_id,kind,term,interval_hours)
                 SELECT ?1,?2,?3,?4,?5,?6 WHERE (SELECT count(*) FROM desktop_research_subscriptions
                 WHERE project=?2 AND session_id=?3)<24",
                params![Uuid::new_v4().to_string(), project, session, kind, term, interval_hours],
            )
        }
        Change::Pause { id, paused } => c.execute(
            "UPDATE desktop_research_subscriptions SET paused=?4,token=NULL,lease=0,next_check=unixepoch()
             WHERE id=?1 AND project=?2 AND session_id=?3 AND paused<>?4",
            params![id, project, session, paused],
        ),
        Change::Delete { id } => c.execute(
            "DELETE FROM desktop_research_subscriptions WHERE id=?1 AND project=?2 AND session_id=?3",
            params![id, project, session],
        ),
    }.map_err(db)?;
    if n != 1 {
        return Err("订阅已变化、重复或已达到 24 条上限，请刷新。".into());
    }
    Ok(())
}

fn read_many(c: &Connection, project: &str, session: i64) -> Result<Vec<Subscription>, String> {
    let mut items = c
        .prepare(
            "SELECT id,kind,term,interval_hours,paused,checked,next_check,error,lease>unixepoch()
        FROM desktop_research_subscriptions WHERE project=?1 AND session_id=?2 ORDER BY rowid DESC",
        )
        .map_err(db)?
        .query_map(params![project, session], |r| {
            Ok(Subscription {
                id: r.get(0)?,
                kind: r.get(1)?,
                term: r.get(2)?,
                interval_hours: r.get(3)?,
                paused: r.get(4)?,
                checked: r.get(5)?,
                next_check: r.get(6)?,
                error: r.get(7)?,
                running: r.get(8)?,
                updates: Vec::new(),
            })
        })
        .map_err(db)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db)?;
    let mut updates=c.prepare("SELECT payload FROM desktop_research_updates WHERE subscription=?1 ORDER BY id DESC LIMIT 20").map_err(db)?;
    let keys = CredentialSnapshot::read();
    for item in &mut items {
        if keys.contains_key(&item.term) {
            item.term = "••••".into();
        }
        let mut rows = updates.query([&item.id]).map_err(db)?;
        while let Some(row) = rows.next().map_err(db)? {
            let payload: String = row.get(0).map_err(db)?;
            if !keys.contains_key(&payload) {
                item.updates
                    .push(serde_json::from_str(&payload).map_err(|_| "订阅记录损坏。")?);
            }
        }
    }
    Ok(items)
}

fn claim(c: &Connection, manual: Option<(&str, i64, &str)>) -> Result<Option<Job>, String> {
    let (project, session, id) = manual.unwrap_or_default();
    let job = c
        .query_row(
            "SELECT id,project,session_id,kind,term,checked IS NULL
        FROM desktop_research_subscriptions WHERE paused=0 AND lease<=unixepoch() AND
        ((?1=0 AND next_check<=unixepoch()) OR (?1=1 AND project=?2 AND session_id=?3 AND id=?4))
        ORDER BY next_check,rowid LIMIT 1",
            params![manual.is_some(), project, session, id],
            |r| {
                Ok(Job {
                    id: r.get(0)?,
                    project: r.get(1)?,
                    session: r.get(2)?,
                    kind: r.get(3)?,
                    term: r.get(4)?,
                    first: r.get(5)?,
                    token: Uuid::new_v4().to_string(),
                })
            },
        )
        .optional()
        .map_err(db)?;
    if let Some(job) = &job {
        c.execute(
            "UPDATE desktop_research_subscriptions SET token=?2,lease=unixepoch()+120 WHERE id=?1",
            params![job.id, job.token],
        )
        .map_err(db)?;
    }
    Ok(job)
}

async fn snapshot(
    store: &ChatStore,
    project: String,
    session: i64,
    change: Option<Change>,
) -> Result<Vec<Subscription>, String> {
    store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(if change.is_some() {
                    TransactionBehavior::Immediate
                } else {
                    TransactionBehavior::Deferred
                })
                .map_err(db)?;
            report_exports::active_session(&tx, Some(session))?;
            ensure(&tx)?;
            if let Some(change) = change {
                modify(&tx, &project, session, change)?;
            }
            let rows = read_many(&tx, &project, session)?;
            tx.commit().map_err(db)?;
            Ok(rows)
        })
        .await
}

async fn check_one(
    store: &ChatStore,
    projects: &ProjectStore,
    manual: Option<(String, i64, String)>,
) -> Result<bool, String> {
    let job = store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            ensure(&tx)?;
            if let Some((_, session, _)) = &manual {
                report_exports::active_session(&tx, Some(*session))?;
            }
            let job = claim(
                &tx,
                manual
                    .as_ref()
                    .map(|(p, s, id)| (p.as_str(), *s, id.as_str())),
            )?;
            tx.commit().map_err(db)?;
            Ok(job)
        })
        .await?;
    let Some(job) = job else { return Ok(false) };
    let result = tokio::time::timeout(Duration::from_secs(65), fetch::poll(store, projects, &job))
        .await
        .unwrap_or_else(|_| Err("订阅检查超时。".into()));
    store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            finish(&tx, &job, result)?;
            tx.commit().map_err(db)
        })
        .await?;
    Ok(true)
}

pub(crate) async fn run_worker(store: ChatStore, projects: ProjectStore) {
    loop {
        let busy = check_one(&store, &projects, None).await.unwrap_or(false);
        tokio::time::sleep(Duration::from_secs(if busy { 3 } else { 60 })).await;
    }
}

#[tauri::command]
pub(crate) async fn research_subscriptions(
    project_path: String,
    session_id: i64,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Vec<Subscription>, String> {
    projects.registered_name(project_path.clone()).await?;
    snapshot(&store, project_path, session_id, None).await
}

#[tauri::command]
pub(crate) async fn manage_research_subscription(
    project_path: String,
    session_id: i64,
    change: Change,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Vec<Subscription>, String> {
    projects.registered_name(project_path.clone()).await?;
    snapshot(&store, project_path, session_id, Some(change)).await
}

#[tauri::command]
pub(crate) async fn check_research_subscription(
    project_path: String,
    session_id: i64,
    id: String,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Vec<Subscription>, String> {
    projects.registered_name(project_path.clone()).await?;
    if !check_one(
        &store,
        &projects,
        Some((project_path.clone(), session_id, id)),
    )
    .await?
    {
        return Err("订阅不存在、已暂停或正在检查，请刷新。".into());
    }
    snapshot(&store, project_path, session_id, None).await
}

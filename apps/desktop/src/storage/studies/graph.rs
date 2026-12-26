//! Rebuild the graph from checked archive snapshots, never from chat text.
//! Human links are local annotations. They cannot create new evidence.
use super::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

mod links;
mod projection;
mod questions;
#[cfg(test)]
mod tests;

const STALE: &str = "课题、归档或关联已更改，请刷新后再编辑。";

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    Read {
        before: Option<i64>,
    },
    Scope {
        study: i64,
        round: i64,
    },
    Ask {
        study: i64,
        round: i64,
        revision: String,
        question: String,
    },
    Evaluate {
        study: i64,
        round: i64,
        revision: String,
        question: String,
        expected: Vec<questions::Expected>,
    },
    Link {
        before: Option<i64>,
        study: i64,
        revision: String,
        from: String,
        to: String,
        note: String,
    },
    Unlink {
        before: Option<i64>,
        study: i64,
        revision: String,
        from: String,
        to: String,
    },
}

#[derive(Serialize)]
struct Node {
    kind: &'static str,
    title: String,
    detail: String,
    locator: String,
    version: i64,
    digest: String,
    created: String,
    warning: String,
}

#[derive(Serialize, PartialOrd, Ord, PartialEq, Eq)]
struct Edge {
    from: String,
    to: String,
    kind: &'static str,
    detail: String,
}

#[derive(Default, Serialize)]
struct Graph {
    study: Option<i64>,
    title: String,
    before: Option<i64>,
    next: Option<i64>,
    revision: i64,
    hidden: usize,
    unresolved: usize,
    outside: BTreeSet<(i64, i64)>,
    nodes: BTreeMap<String, Node>,
    edges: BTreeSet<Edge>,
    #[serde(skip)]
    identities: HashMap<String, String>,
    #[serde(skip)]
    pending: Vec<(Edge, String)>,
}

fn fingerprint<T: Serialize>(value: T) -> Result<String, String> {
    let bytes = serde_json::to_vec(&value).map_err(|_| "图谱无法编码。")?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn build(
    c: &Connection,
    project: &str,
    session: i64,
    before: Option<i64>,
) -> Result<Graph, String> {
    let mut graph = Graph {
        before,
        ..Graph::default()
    };
    let mut cursor = before;
    // The archive reader checks credentials, digests, dependencies, withdrawals
    // and superseded versions. Load bounded pages, never split one version.
    for _ in 0..10 {
        let archive = read(c, project, session, cursor, true)?;
        graph.revision = archive.revision;
        graph.study = archive.active;
        let Some(study) = archive.active else {
            return Ok(graph);
        };
        graph.title = archive
            .studies
            .into_iter()
            .find(|s| s.id == study)
            .ok_or(STALE)?
            .title;
        cursor = archive.versions.last().map(|v| v.id);
        for v in archive.versions {
            if v.data["hidden"] == true || v.data["damaged"] == true {
                graph.hidden += 1;
                continue;
            }
            graph.project(c, project, study, &v)?;
        }
        graph.next = cursor.filter(|_| archive.more);
        if graph.next.is_none() || graph.nodes.len() >= 2500 {
            break;
        }
    }
    graph.resolve();
    links::attach(c, project, &mut graph)?;
    Ok(graph)
}

fn run(c: &Connection, project: &str, session: i64, request: Request) -> Result<Value, String> {
    let mut value = match request {
        Request::Scope { study, round } => {
            let scope = questions::Scope::load(c, project, session, study, round)?;
            let mut value = scope.graph();
            value["labels"] = scope.labels(c, project, session)?;
            value
        }
        Request::Ask {
            study,
            round,
            revision,
            question,
        } => questions::Scope::load(c, project, session, study, round)?
            .ask(&revision, &question, None)?,
        Request::Evaluate {
            study,
            round,
            revision,
            question,
            expected,
        } => {
            let scope = questions::Scope::load(c, project, session, study, round)?;
            let mut value = scope.ask(&revision, &question, Some(&expected))?;
            scope.save_labels(c, project, session, question.trim(), &expected)?;
            value["labels"] = scope.labels(c, project, session)?;
            value
        }
        Request::Read { before } => graph_value(&build(c, project, session, before)?)?,
        Request::Link {
            before,
            study,
            revision,
            from,
            to,
            note,
        } => {
            let mut graph = build(c, project, session, before)?;
            if graph.study != Some(study) || fingerprint(&graph)? != revision {
                return Err(STALE.into());
            }
            links::change(c, project, &mut graph, from, to, Some(note))?;
            graph_value(&graph)?
        }
        Request::Unlink {
            before,
            study,
            revision,
            from,
            to,
        } => {
            let mut graph = build(c, project, session, before)?;
            if graph.study != Some(study) || fingerprint(&graph)? != revision {
                return Err(STALE.into());
            }
            links::change(c, project, &mut graph, from, to, None)?;
            graph_value(&graph)?
        }
    };
    if value.get("nodes").is_some() {
        value["rounds"] = json!(screening::rounds(c, project, session)?.1);
    }
    if secret(&value, &CredentialSnapshot::read()) {
        return Err("图谱内容可能包含凭据，无法显示。".into());
    }
    Ok(value)
}

fn graph_value(graph: &Graph) -> Result<Value, String> {
    let mut value = json!(graph);
    value["revision"] = json!(fingerprint(graph)?);
    Ok(value)
}

pub(super) fn snapshot(
    c: &Connection,
    project: &str,
    session: i64,
    before: Option<i64>,
) -> Result<Value, String> {
    run(c, project, session, Request::Read { before })
}

#[tauri::command]
pub(crate) async fn research_graph(
    project_path: String,
    session_id: i64,
    request: Request,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Value, String> {
    projects.registered_name(project_path.clone()).await?;
    let _guard = store.session_gate.read().await;
    store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(
                    if matches!(
                        request,
                        Request::Link { .. } | Request::Unlink { .. } | Request::Evaluate { .. }
                    ) {
                        TransactionBehavior::Immediate
                    } else {
                        TransactionBehavior::Deferred
                    },
                )
                .map_err(db)?;
            report_exports::active_session(&tx, Some(session_id))?;
            let response = match request {
                Request::Read { before } => snapshot(&tx, &project_path, session_id, before)?,
                write => run(&tx, &project_path, session_id, write)?,
            };
            tx.commit().map_err(db)?;
            Ok(response)
        })
        .await
}

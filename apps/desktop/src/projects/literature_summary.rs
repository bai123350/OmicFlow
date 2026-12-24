//! One immutable document per saved investigation. The chat receipt supplies the
//! evidence; clients can identify it but cannot provide document content.
mod assessment;
mod render;
mod sources;
pub(crate) use assessment::{assess, ClaimAssessment, ClaimStatus};
pub(crate) use sources::{
    belongs as belongs_to_project, reference_sources, sources_for_turn, SummarySource,
};

use super::{evidence_package::FrozenReport, ProjectStore};
use crate::{
    models::CredentialSnapshot,
    storage::{chat::ChatStore, sessions},
};
use kagent_core::chat::{ChatTurn, Conversation};
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tauri::State;

struct Stored {
    title: String,
    markdown: String,
    package: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Document {
    title: String,
    markdown: String,
    report_sha256: String,
    has_archived_evidence: bool,
    path: Option<String>,
    evidence_path: Option<String>,
    file_error: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct ArchivedEvidence {
    sha256: String,
    html: String,
}

pub(crate) fn identity(
    id: Option<&str>,
    question: Option<&str>,
    answer: Option<&str>,
) -> Option<String> {
    if let Some(id) = id {
        return kagent_core::agent::valid_request_id(id).then(|| format!("id:{id}"));
    }
    let question = question?;
    let answer = answer?;
    if question.len() > 4096 || answer.len() > 2 * 1024 * 1024 {
        return None;
    }
    let mut hash = Sha256::new();
    hash.update((question.len() as u64).to_be_bytes());
    hash.update(question);
    hash.update(answer);
    Some(format!("turn:{:x}", hash.finalize()))
}

fn parent_id(chat: &Conversation, turn: &ChatTurn) -> Option<String> {
    let binding = chat.review_binding(turn.request_id.as_deref()?)?;
    let fields: serde_json::Value = serde_json::from_str(binding).ok()?;
    if fields[1] == "continue_from" || fields[0] == "literature-summary" {
        return fields[2].as_str().map(str::to_owned);
    }
    None
}

async fn resolve_session(store: &ChatStore, expected: Option<i64>) -> Result<i64, String> {
    if let Some(id) = expected {
        return Ok(id);
    }
    store
        .run(|conn| {
            conn.query_row(
                "SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())
        })
        .await
}

#[derive(Clone)]
struct Lookup {
    project: Option<String>,
    session: i64,
    key: String,
    id: Option<String>,
    question: Option<String>,
    answer: Option<String>,
}

impl Lookup {
    async fn document(&self, store: &ChatStore, live: bool) -> Result<Option<Stored>, String> {
        let lookup = self.clone();
        store
            .run(move |mut c| {
                let tx = c.transaction().map_err(|e| e.to_string())?;
                let project = lookup.project.as_deref();
                if let Some(doc) = saved_document(&tx, lookup.session, project, &lookup.key)? {
                    return Ok(Some(doc));
                }
                let Some(doc) = lookup.build(&tx, live)? else {
                    return Ok(None);
                };
                let revision: i64 = tx.query_row("SELECT revision FROM conversation WHERE id=1", [], |r| r.get(0))
                    .map_err(|e| e.to_string())?;
                tx.commit().map_err(|e| e.to_string())?;
                // Only a real backfill takes a write lock. A clear or session
                // change advances the revision and invalidates this snapshot.
                let inserted = c.execute(
                    "INSERT INTO literature_summaries(session_id,project,receipt,title,markdown,evidence_package)
                     SELECT ?1,?2,?3,?4,?5,?6 FROM conversation WHERE id=1 AND revision=?7
                     ON CONFLICT(session_id,project,receipt) DO NOTHING",
                    params![lookup.session, project.unwrap_or(""), lookup.key, doc.title, doc.markdown, doc.package, revision],
                ).map_err(|e| e.to_string())?;
                if inserted == 0 {
                    return saved_document(&c, lookup.session, project, &lookup.key);
                }
                Ok(Some(doc))
            })
            .await
    }

    fn build(&self, c: &rusqlite::Connection, live: bool) -> Result<Option<Stored>, String> {
        let chat = match &self.id {
            Some(id) => sessions::receipt_context(c, self.session, id)?,
            None => sessions::transcript(c, self.session)?,
        };
        let turn = chat
            .history()
            .iter()
            .rev()
            .chain(chat.latest_task())
            .find(|turn| {
                if let Some(id) = self.id.as_deref() {
                    return turn.request_id.as_deref() == Some(id) && turn.mode != "replay";
                }
                turn.request_id.is_none()
                    && Some(turn.user.as_str()) == self.question.as_deref()
                    && Some(turn.answer.as_str()) == self.answer.as_deref()
            });
        let Some(turn) = turn else {
            return Ok(None);
        };
        let has_binding = turn
            .request_id
            .as_deref()
            .is_some_and(|id| chat.review_binding(id).is_some());
        if (!live || has_binding) && !sources::belongs(&chat, turn, self.project.as_deref()) {
            return Ok(None);
        }
        // A continuation can point to an archived investigation. Follow only
        // its verified ancestors, never the intervening unrelated turns.
        let mut subject = turn.user.clone();
        let mut parent = parent_id(&chat, turn);
        let mut seen = std::collections::HashSet::new();
        while let Some(id) = parent {
            if !seen.insert(id.clone()) {
                break;
            }
            let context = sessions::receipt_context(c, self.session, &id)?;
            let Some(origin) = context.history().iter().find(|t| {
                t.request_id.as_ref() == Some(&id)
                    && t.mode != "replay"
                    && sources::belongs(&context, t, self.project.as_deref())
            }) else {
                break;
            };
            subject.clone_from(&origin.user);
            parent = parent_id(&context, origin);
        }
        let keys = CredentialSnapshot::read();
        if [&subject, &turn.user, &turn.answer]
            .iter()
            .any(|s| keys.contains_key(s))
        {
            return Err("文献调研记录包含已配置的凭据，已停止交付。".into());
        }
        let mut scoped = turn.clone();
        crate::research::citation_evidence::scope_history(
            &chat,
            &mut scoped,
            self.project.as_deref(),
        );
        let Some(doc) = render::render(&scoped, self.session, &subject, self.project.as_deref())
        else {
            return Ok(None);
        };
        check_secrets(&doc)?;
        Ok(Some(doc))
    }
}

fn saved_document(
    conn: &rusqlite::Connection,
    session: i64,
    project: Option<&str>,
    key: &str,
) -> Result<Option<Stored>, String> {
    conn.query_row(
        "SELECT title,markdown,evidence_package FROM literature_summaries WHERE session_id=?1 AND project=?2 AND receipt=?3",
        params![session, project.unwrap_or(""), key],
        |row| Ok(Stored {title: row.get(0)?, markdown: row.get(1)?, package: row.get(2)?}),
    ).optional().map_err(|e|e.to_string())
}

fn archived_evidence(
    conn: &rusqlite::Connection,
    session: i64,
    project: Option<&str>,
    key: &str,
    report_sha256: &str,
) -> Result<Option<ArchivedEvidence>, String> {
    let Some(doc) = saved_document(conn, session, project, key)? else {
        return Ok(None);
    };
    if doc.package.is_none() {
        return Ok(None);
    }
    if format!("{:x}", Sha256::digest(doc.markdown.as_bytes())) != report_sha256 {
        return Err("这份总结与打开时的版本不匹配，请重新打开总结。".into());
    }
    check_secrets(&doc)?;
    let html = doc.package.unwrap();
    let sha256 = super::evidence_package::validate_package_link(&doc.markdown, &html)?;
    Ok(Some(ArchivedEvidence { sha256, html }))
}

fn check_secrets(doc: &Stored) -> Result<(), String> {
    let keys = CredentialSnapshot::read();
    let visible = doc
        .markdown
        .replace('\\', "")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    let package_text = doc.package.as_deref().map(|html| {
        html.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&")
    });
    if [doc.title.as_str(), doc.markdown.as_str(), &visible]
        .into_iter()
        .chain(doc.package.as_deref())
        .chain(package_text.as_deref())
        .any(|s| keys.contains_key(s))
    {
        return Err("文献调研总结包含已配置的凭据，已停止交付。".into());
    }
    Ok(())
}

async fn present(
    projects: &ProjectStore,
    project: Option<&str>,
    doc: Stored,
) -> Result<Document, String> {
    check_secrets(&doc)?;
    let mut result = Document {
        report_sha256: format!("{:x}", Sha256::digest(doc.markdown.as_bytes())),
        has_archived_evidence: doc.package.is_some(),
        title: doc.title,
        markdown: doc.markdown,
        path: None,
        evidence_path: None,
        file_error: None,
    };
    if let Some(project) = project {
        let verified = async {
            let path = projects
                .verified_delivery_path(
                    project.into(),
                    result.report_sha256.clone(),
                    result.markdown.len() as u64,
                )
                .await?;
            let package = match &doc.package {
                Some(html) => {
                    super::evidence_package::validate_package_link(&result.markdown, html)?;
                    Some(
                        projects
                            .verify_package(project.into(), html.clone())
                            .await?,
                    )
                }
                None => None,
            };
            Ok::<_, String>((path, package))
        }
        .await;
        if let Ok((path, package)) = verified {
            result.path = Some(path);
            result.evidence_path = package;
        } else {
            match projects
                .deliver_frozen(
                    project.into(),
                    FrozenReport {
                        markdown: result.markdown.clone(),
                        package: doc.package,
                    },
                )
                .await
            {
                Ok(file) => {
                    result.path = Some(file.path);
                    result.evidence_path = file.evidence_path;
                }
                Err(error) => result.file_error = Some(error),
            }
        }
    }
    Ok(result)
}

pub(crate) async fn capture(
    store: &ChatStore,
    projects: &ProjectStore,
    project: Option<&str>,
    session: Option<i64>,
    turn: &ChatTurn,
) -> Result<(), String> {
    if !turn.action.is_local_research() || turn.research_tool.is_none() || turn.mode == "replay" {
        return Ok(());
    }
    let Some(key) = identity(
        turn.request_id.as_deref(),
        Some(&turn.user),
        Some(&turn.answer),
    ) else {
        return Ok(());
    };
    let session = resolve_session(store, session).await?;
    let lookup = Lookup {
        project: project.map(str::to_owned),
        session,
        key,
        id: turn.request_id.clone(),
        question: Some(turn.user.clone()),
        answer: Some(turn.answer.clone()),
    };
    if let Some(doc) = lookup.document(store, true).await? {
        present(projects, project, doc).await?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn read_literature_summary(
    project_path: Option<String>,
    session_id: i64,
    request_id: Option<String>,
    question: Option<String>,
    answer: Option<String>,
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
) -> Result<Option<Document>, String> {
    let Some(key) = identity(
        request_id.as_deref(),
        question.as_deref(),
        answer.as_deref(),
    ) else {
        return Ok(None);
    };
    if project_path.as_deref() == Some("") {
        return Err("请选择有效项目。".into());
    }
    let lookup = Lookup {
        project: project_path,
        session: session_id,
        key,
        id: request_id,
        question,
        answer,
    };
    match lookup.document(&store, false).await? {
        Some(doc) => present(&projects, lookup.project.as_deref(), doc)
            .await
            .map(Some),
        None => Ok(None),
    }
}

#[tauri::command]
pub(crate) async fn read_literature_evidence_archive(
    project_path: Option<String>,
    session_id: i64,
    request_id: Option<String>,
    question: Option<String>,
    answer: Option<String>,
    report_sha256: String,
    store: State<'_, ChatStore>,
) -> Result<Option<ArchivedEvidence>, String> {
    let Some(key) = identity(
        request_id.as_deref(),
        question.as_deref(),
        answer.as_deref(),
    ) else {
        return Ok(None);
    };
    if project_path.as_deref() == Some("") {
        return Err("请选择有效项目。".into());
    }
    store
        .run(move |conn| {
            archived_evidence(
                &conn,
                session_id,
                project_path.as_deref(),
                &key,
                &report_sha256,
            )
        })
        .await
}

#[cfg(test)]
mod tests;

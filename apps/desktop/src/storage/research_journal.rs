//! Local researcher notes. Recorded links are labels supplied by the user.
use super::{chat::ChatStore, report_exports};
use crate::{models::CredentialSnapshot, projects::ProjectStore};
use rusqlite::{params, Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use tauri::State;

const MAX_ENTRIES: usize = 500;
const MAX_LINKS: usize = 8;
const MAX_TEXT: usize = 4000;
const MAX_LABEL: usize = 512;

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Question,
    Interpretation,
    Plan,
    Observation,
    Review,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum LinkKind {
    Literature,
    Analysis,
    Hypothesis,
    Workflow,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    kind: LinkKind,
    id: String,
    title: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    kind: Kind,
    text: String,
    links: Vec<Link>,
}

#[derive(Serialize)]
struct Record {
    id: i64,
    created_at: String,
    #[serde(flatten)]
    entry: Entry,
}

#[derive(Serialize)]
pub(crate) struct Journal {
    revision: i64,
    question: String,
    entries: Vec<Record>,
}

impl Entry {
    fn contains_secret(&self, secret: impl Fn(&str) -> bool) -> bool {
        secret(&self.text)
            || self
                .links
                .iter()
                .any(|link| secret(&link.id) || secret(&link.title))
    }

    fn validate(&self, secret: impl Fn(&str) -> bool) -> Result<(), String> {
        if self.text.trim().is_empty()
            || self.text.chars().count() > MAX_TEXT
            || self
                .text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
        {
            return Err(format!("请填写 1 至 {MAX_TEXT} 个字符的日志正文。"));
        }
        if self.links.len() > MAX_LINKS {
            return Err(format!("一条日志最多关联 {MAX_LINKS} 项记录。"));
        }
        let mut labels = self.links.iter().flat_map(|link| [&link.id, &link.title]);
        if labels.any(|label| {
            label.trim().is_empty()
                || label.chars().count() > MAX_LABEL
                || label.chars().any(char::is_control)
        }) {
            return Err(format!(
                "关联编号和标题须为 1 至 {MAX_LABEL} 个字符的单行文本。"
            ));
        }
        if self.contains_secret(secret) {
            return Err("日志正文和关联信息中不能包含凭据。".into());
        }
        Ok(())
    }
}

fn db(error: rusqlite::Error) -> String {
    format!("读写课题日志失败：{error}")
}

pub(super) fn initialize(conn: &Connection) -> Result<(), String> {
    // A cleared journal must never reuse an old positive revision.
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS research_journal_entries(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id INTEGER NOT NULL REFERENCES desktop_chat_sessions(id) ON DELETE CASCADE,
            project TEXT NOT NULL,
            body TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
        );
        CREATE INDEX IF NOT EXISTS research_journal_scope
            ON research_journal_entries(session_id,project,id DESC);",
    )
    .map_err(db)
}

fn read(
    conn: &Connection,
    project: &str,
    session: i64,
    keys: &CredentialSnapshot,
) -> Result<Journal, String> {
    let mut statement = conn
        .prepare(
            "SELECT id,created_at,body FROM research_journal_entries
         WHERE session_id=?1 AND project=?2 ORDER BY id DESC LIMIT ?3",
        )
        .map_err(db)?;
    let mut rows = statement
        .query(params![session, project, MAX_ENTRIES + 1])
        .map_err(db)?;
    let mut entries = Vec::new();
    let mut question = String::new();
    while let Some(row) = rows.next().map_err(db)? {
        if entries.len() == MAX_ENTRIES {
            return Err(format!(
                "本课题日志已达到 {MAX_ENTRIES} 条上限，未追加记录。"
            ));
        }
        let body: String = row.get(2).map_err(db)?;
        let mut entry: Entry = serde_json::from_str(&body).map_err(|_| "课题日志记录格式无效。")?;
        // Credentials can change after an entry was written. Preserve its
        // position and kind so the question and revision never roll back.
        entry.validate(|_| false)?;
        if entry.contains_secret(|text| keys.contains_key(text)) {
            entry.text = "〔本条记录包含当前凭据，已隐藏〕".into();
            entry.links.clear();
        }
        if question.is_empty() && entry.kind == Kind::Question {
            question = entry.text.clone();
        }
        entries.push(Record {
            id: row.get(0).map_err(db)?,
            created_at: row.get(1).map_err(db)?,
            entry,
        });
    }
    Ok(Journal {
        revision: entries.first().map_or(0, |entry| entry.id),
        question,
        entries,
    })
}

async fn journal(
    store: &ChatStore,
    projects: &ProjectStore,
    project: &str,
    session: i64,
    append: Option<(i64, Entry)>,
) -> Result<Journal, String> {
    projects.registered_name(project.to_owned()).await?;
    let project = project.to_owned();
    store.run(move |mut conn| {
        let keys = CredentialSnapshot::read();
        let behavior = if append.is_some() { TransactionBehavior::Immediate } else { TransactionBehavior::Deferred };
        let tx = conn.transaction_with_behavior(behavior).map_err(db)?;
        report_exports::active_session(&tx, Some(session))?;
        if let Some((expected, entry)) = append {
            entry.validate(|text| keys.contains_key(text))?;
            let revision: i64 = tx.query_row(
                "SELECT coalesce(max(id),0) FROM research_journal_entries WHERE session_id=?1 AND project=?2",
                params![session,project], |row| row.get(0)
            ).map_err(db)?;
            if revision != expected {
                return Err("课题日志已更新，请刷新后重新提交。".into());
            }
            let body = serde_json::to_string(&entry).map_err(|_| "无法保存课题日志。")?;
            tx.execute(
                "INSERT INTO research_journal_entries(session_id,project,body) VALUES(?1,?2,?3)",
                params![session,project,body]
            ).map_err(db)?;
        }
        let result = read(&tx, &project, session, &keys)?;
        tx.commit().map_err(db)?;
        Ok(result)
    }).await
}

#[tauri::command]
pub(crate) async fn research_journal(
    project_path: String,
    session_id: i64,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Journal, String> {
    journal(&store, &projects, &project_path, session_id, None).await
}

#[tauri::command]
pub(crate) async fn append_research_entry(
    project_path: String,
    session_id: i64,
    expected_revision: i64,
    entry: Entry,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Journal, String> {
    journal(
        &store,
        &projects,
        &project_path,
        session_id,
        Some((expected_revision, entry)),
    )
    .await
}

#[cfg(test)]
mod tests;

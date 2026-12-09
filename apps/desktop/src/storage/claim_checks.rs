//! Extra checks belong to one original claim. They never update its turn or report.
use super::{chat::ChatStore, report_exports, sessions};
use crate::{projects::literature_summary, research::claim_check::CheckResult};
use kagent_core::{
    agent::research_loop::{ClaimReview, SourceEvidence},
    chat::{Action, ChatTurn, Conversation},
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ClaimKey {
    pub project: String,
    pub session_id: i64,
    pub source_request_id: Option<String>,
    pub question: Option<String>,
    pub answer: Option<String>,
    pub claim_index: usize,
    pub claim_text: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct CheckRecord {
    pub request_id: String,
    pub status: String,
    pub result: Option<CheckResult>,
    pub error: Option<String>,
}

#[derive(Debug)]
pub(crate) enum BeginCheck {
    Start {
        claim: ClaimReview,
        lease: String,
        original_urls: Vec<String>,
        original_sources: Vec<SourceEvidence>,
    },
    Existing(CheckRecord),
}

const INTERRUPTED: &str = "上次补查已中断，可重新补查。";

fn db(e: rusqlite::Error) -> String {
    format!("读写结论补查记录失败：{e}")
}

pub(super) fn initialize(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS claim_checks (
            request_id TEXT PRIMARY KEY, project TEXT NOT NULL, session_id INTEGER NOT NULL,
            origin TEXT NOT NULL, claim_index INTEGER NOT NULL, claim_hash TEXT NOT NULL,
            status TEXT NOT NULL CHECK(status IN ('running','completed','failed')),
            lease TEXT, expires INTEGER NOT NULL, result TEXT, error TEXT
         );
         CREATE INDEX IF NOT EXISTS claim_checks_scope ON claim_checks(session_id,project,origin,claim_index);
         CREATE UNIQUE INDEX IF NOT EXISTS claim_checks_one_running ON claim_checks(session_id,project,origin,claim_index)
             WHERE status='running';
         CREATE TABLE IF NOT EXISTS claim_check_requests (
             id TEXT PRIMARY KEY, attempt TEXT NOT NULL REFERENCES claim_checks(request_id)
         );
         CREATE INDEX IF NOT EXISTS claim_check_requests_attempt ON claim_check_requests(attempt);"
    ).map_err(db)
}

pub(super) fn clear_active(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "DELETE FROM claim_check_requests WHERE attempt IN (SELECT request_id FROM claim_checks WHERE
         session_id=(SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL));
         DELETE FROM claim_checks WHERE session_id=(SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL);"
    ).map_err(db)
}

impl ClaimKey {
    fn identity(&self) -> Result<String, String> {
        if self.project.trim().is_empty()
            || self.claim_text.is_empty()
            || self.claim_text.len() > 1600
            || self.claim_index > i64::MAX as usize
        {
            return Err("无效的结论定位，请重新打开原综述。".into());
        }
        literature_summary::identity(
            self.source_request_id.as_deref(),
            self.question.as_deref(),
            self.answer.as_deref(),
        )
        .ok_or_else(|| "原综述的引用已失效。".into())
    }
    fn hash(&self) -> String {
        format!("{:x}", Sha256::digest(self.claim_text.as_bytes()))
    }
    fn matches(&self, t: &ChatTurn) -> bool {
        t.mode != "replay"
            && t.action == Action::Research
            && match &self.source_request_id {
                Some(id) => t.request_id.as_ref() == Some(id),
                None => {
                    t.request_id.is_none()
                        && self.question.as_deref() == Some(&t.user)
                        && self.answer.as_deref() == Some(&t.answer)
                }
            }
    }
    fn original<'a>(
        &self,
        chat: &'a Conversation,
    ) -> Result<(&'a ChatTurn, &'a ClaimReview, &'a [SourceEvidence]), String> {
        let mut matches = chat.history().iter().filter(|t| self.matches(t));
        let turn = matches
            .next()
            .or_else(|| chat.latest_task().filter(|t| self.matches(t)))
            .ok_or("当前会话未找到原综述。")?;
        if matches.next().is_some() {
            return Err("原综述存在歧义，请重新打开目标结论。".into());
        }
        let tool = turn
            .research_tool
            .as_ref()
            .ok_or("原综述没有已留存的结论核对记录。")?;
        let receipt = tool
            .source_evidence
            .as_ref()
            .filter(|r| r.project.as_deref() == Some(&self.project))
            .ok_or("该项目没有此结论的原始证据记录。")?;
        if tool
            .pubmed_bibliography
            .as_ref()
            .is_some_and(|b| b.project.as_deref() != Some(&self.project))
            || tool
                .continuation_project
                .as_deref()
                .is_some_and(|p| p != self.project)
            || self.source_request_id.as_deref().is_some_and(|id| {
                chat.review_binding(id).is_some()
                    && !literature_summary::belongs_to_project(chat, turn, Some(&self.project))
            })
        {
            return Err("原综述不属于所选项目。".into());
        }
        let claim = receipt
            .claims
            .get(self.claim_index)
            .filter(|c| c.text == self.claim_text && turn.answer.contains(&c.text))
            .ok_or("结论位置或正文已变化，请重新选择。")?;
        Ok((turn, claim, &receipt.sources))
    }
}

fn record(row: &rusqlite::Row<'_>) -> rusqlite::Result<CheckRecord> {
    let column = row.as_ref().column_index("result")?;
    let json: Option<String> = row.get(column)?;
    let result = json
        .map(|s| serde_json::from_str(&s))
        .transpose()
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(
                column,
                rusqlite::types::Type::Text,
                Box::new(e),
            )
        })?;
    Ok(CheckRecord {
        request_id: row.get("request_id")?,
        status: row.get("status")?,
        error: row.get("error")?,
        result,
    })
}

fn by_id(conn: &Connection, id: &str) -> Result<CheckRecord, String> {
    conn.query_row(
        "SELECT request_id,status,error,result FROM claim_checks WHERE request_id=?1",
        [id],
        record,
    )
    .map_err(db)
}

fn expire(conn: &Connection, key: &ClaimKey, origin: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE claim_checks SET status='failed',error=?5,lease=NULL,expires=0
         WHERE session_id=?1 AND project=?2 AND origin=?3 AND claim_index=?4
           AND status='running' AND expires<=unixepoch()",
        params![
            key.session_id,
            key.project,
            origin,
            key.claim_index,
            INTERRUPTED
        ],
    )
    .map_err(db)?;
    Ok(())
}

impl ChatStore {
    pub(crate) async fn claim_check_history(
        &self,
        key: ClaimKey,
    ) -> Result<Vec<CheckRecord>, String> {
        let origin = key.identity()?;
        self.run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            report_exports::active_session(&tx, Some(key.session_id))?;
            key.original(&sessions::read_transcript(&tx, key.session_id)?)?;
            expire(&tx, &key, &origin)?;
            let records = {
                let mut stmt = tx
                    .prepare(
                        "SELECT request_id,status,error,result FROM claim_checks
                     WHERE session_id=?1 AND project=?2 AND origin=?3 AND claim_index=?4
                       AND claim_hash=?5 ORDER BY rowid DESC",
                    )
                    .map_err(db)?;
                let rows = stmt
                    .query_map(
                        params![
                            key.session_id,
                            key.project,
                            origin,
                            key.claim_index,
                            key.hash()
                        ],
                        record,
                    )
                    .map_err(db)?;
                rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db)?
            };
            tx.commit().map_err(db)?;
            Ok(records)
        })
        .await
    }

    pub(crate) async fn begin_claim_check(
        &self,
        key: ClaimKey,
        request_id: String,
    ) -> Result<BeginCheck, String> {
        if !kagent_core::agent::valid_request_id(&request_id) {
            return Err("补查请求编号无效。".into());
        }
        let origin = key.identity()?;
        self.run(move |mut conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db)?;
            report_exports::active_session(&tx, Some(key.session_id))?;
            let chat = sessions::read_transcript(&tx, key.session_id)?;
            let (turn, claim, sources) = key.original(&chat)?;
            expire(&tx, &key, &origin)?;
            let hash = key.hash();
            // Every caller's token is bound to its canonical attempt, including
            // a second click that joins a call already in progress.
            let prior: Option<(String, bool)> = tx.query_row(
                "SELECT c.request_id, c.session_id=?2 AND c.project=?3 AND c.origin=?4
                        AND c.claim_index=?5 AND c.claim_hash=?6
                 FROM claim_check_requests a JOIN claim_checks c ON c.request_id=a.attempt
                 WHERE a.id=?1",
                params![request_id, key.session_id, key.project, origin, key.claim_index, hash],
                |r| Ok((r.get(0)?, r.get(1)?)),
            ).optional().map_err(db)?;
            if let Some((attempt, same)) = prior {
                if !same {
                    return Err("该请求编号已用于另一条结论。".into());
                }
                let previous = by_id(&tx, &attempt)?;
                tx.commit().map_err(db)?;
                return Ok(BeginCheck::Existing(previous));
            }
            let active: Option<String> = tx.query_row(
                "SELECT request_id FROM claim_checks
                 WHERE session_id=?1 AND project=?2 AND origin=?3 AND claim_index=?4
                   AND claim_hash=?5 AND status='running'",
                params![key.session_id, key.project, origin, key.claim_index, hash],
                |r| r.get(0),
            ).optional().map_err(db)?;
            let attempt = active.as_ref().unwrap_or(&request_id);
            let next = if active.is_some() {
                BeginCheck::Existing(by_id(&tx, attempt)?)
            } else {
                let lease = tx.query_row(
                    "INSERT INTO claim_checks(
                         request_id,project,session_id,origin,claim_index,claim_hash,status,lease,expires
                     ) VALUES(?1,?2,?3,?4,?5,?6,'running',lower(hex(randomblob(16))),unixepoch()+150)
                     RETURNING lease",
                    params![request_id, key.project, key.session_id, origin, key.claim_index, hash],
                    |r| r.get(0),
                ).map_err(db)?;
                BeginCheck::Start {
                    claim: claim.clone(),
                    lease,
                    original_urls: turn.source_urls.clone(),
                    original_sources: sources.to_vec(),
                }
            };
            tx.execute(
                "INSERT INTO claim_check_requests(id,attempt) VALUES(?1,?2)",
                params![request_id, attempt],
            ).map_err(db)?;
            tx.commit().map_err(db)?;
            Ok(next)
        }).await
    }

    pub(crate) async fn finish_claim_check(
        &self,
        key: ClaimKey,
        request_id: String,
        lease: String,
        outcome: Result<CheckResult, String>,
    ) -> Result<CheckRecord, String> {
        let origin = key.identity()?;
        let (status, result, error) = match outcome {
            Ok(result) => (
                "completed",
                Some(serde_json::to_string(&result).map_err(|e| e.to_string())?),
                None,
            ),
            Err(message) => (
                "failed",
                None,
                Some(crate::research::byte_prefix(&message, 1600).to_owned()),
            ),
        };
        self.run(move |mut conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db)?;
            // A user may switch sessions while retrieval is running. Only the
            // original row can be finished. Clearing it invalidates this lease.
            let changed = tx.execute(
                "UPDATE claim_checks SET status=?1,result=?2,error=?3,expires=0,lease=NULL
                 WHERE request_id=?4 AND lease=?5 AND status='running' AND expires>unixepoch()
                   AND project=?6 AND session_id=?7 AND origin=?8 AND claim_index=?9 AND claim_hash=?10",
                params![status, result, error, request_id, lease, key.project,
                        key.session_id, origin, key.claim_index, key.hash()],
            ).map_err(db)?;
            if changed != 1 {
                return Err("补查已清除或执行已过期，请重新读取记录。".into());
            }
            let finished = by_id(&tx, &request_id)?;
            tx.commit().map_err(db)?;
            Ok(finished)
        }).await
    }
}

#[cfg(test)]
mod tests;

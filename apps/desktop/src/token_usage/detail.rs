use super::{Totals, TABLE};
use crate::models::CredentialSnapshot;
use rusqlite::{params, Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const UNKNOWN: &str = "unattributed";
const NO_PROJECT: &str = "no-project";
const PAGE: usize = 20;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Selection {
    pub(super) workspace: Option<String>,
    pub(super) session_id: Option<i64>,
    page: u32,
}
impl Selection {
    pub(super) fn validate(&self) -> Result<(), String> {
        if let Some(key) = self.workspace.as_deref() {
            if key != UNKNOWN
                && key != NO_PROJECT
                && !(key.len() == 64 && key.bytes().all(|c| c.is_ascii_hexdigit()))
            {
                return Err("用量工作区标识无效。".into());
            }
        }
        if self
            .session_id
            .is_some_and(|id| id <= 0 || self.workspace.is_none())
        {
            return Err("请选择用量工作区中的有效会话。".into());
        }
        Ok(())
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Group {
    Workspace {
        key: String,
        label: String,
        path: Option<String>,
        #[serde(flatten)]
        totals: Totals,
    },
    Session {
        id: Option<i64>,
        #[serde(flatten)]
        totals: Totals,
    },
}

fn has_columns(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT COUNT(*)=4 FROM pragma_table_info('model_usage')
         WHERE name IN ('scope_key','display_path','session_id','origin')",
        [],
        |row| row.get(0),
    )
}

// The caller holds an IMMEDIATE transaction during migration. Old records retain
// all their original counts and NULL attribution. Retention still deletes one row.
pub(super) fn schema(conn: &Connection) -> Result<(), String> {
    if has_columns(conn).map_err(|e| e.to_string())? {
        return Ok(());
    }
    conn.execute_batch(TABLE).map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare("SELECT name FROM pragma_table_info('model_usage')")
        .map_err(|e| e.to_string())?;
    let existing = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);
    for (name, kind) in [
        ("scope_key", "TEXT"),
        ("display_path", "TEXT"),
        ("session_id", "INTEGER"),
        ("origin", "TEXT"),
    ] {
        if !existing.iter().any(|n| n == name) {
            conn.execute_batch(&format!("ALTER TABLE model_usage ADD COLUMN {name} {kind}"))
                .map_err(|e| e.to_string())?;
        }
    }
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS model_usage_scope ON model_usage(scope_key,session_id,day)",
    )
    .map_err(|e| e.to_string())
}
pub(super) fn migrate(conn: &mut Connection) -> Result<(), String> {
    if !has_columns(conn).map_err(|e| e.to_string())? {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        schema(&tx)?;
        tx.commit().map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub(super) fn project(path: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(path) = path else {
        return (Some(NO_PROJECT.into()), None);
    };
    #[cfg(windows)]
    let valid = kagent_core::agent::research::valid_local_research_path(path);
    #[cfg(not(windows))]
    let valid = std::path::Path::new(path).is_absolute();
    if !valid || path.len() > 2048 || path.chars().any(char::is_control) {
        return (None, None);
    }
    // Desktop projects and pairing scopes pass their registered canonical path.
    // Treat Windows separator spellings identically without merging case-sensitive folders.
    #[cfg(windows)]
    let path = path.replace('/', "\\");
    let key = format!("{:x}", Sha256::digest(path.as_bytes()));
    let label = (!CredentialSnapshot::read().contains_key(path.as_ref())).then(|| path.to_string());
    (Some(key), label)
}

pub(super) fn query(title: &str, tail: &str) -> String {
    format!("SELECT {title} COUNT(*),COUNT(CASE WHEN input IS NOT NULL OR output IS NOT NULL THEN 1 END),
        COALESCE(SUM(input),0),COALESCE(SUM(output),0),COALESCE(SUM(cached),0),COUNT(CASE WHEN origin='remote' THEN 1 END)
        FROM model_usage WHERE (?1 IS NULL OR day BETWEEN ?1 AND ?2)
        AND (?3 IS NULL OR COALESCE(scope_key,'unattributed')=?3) AND (?4 IS NULL OR session_id=?4) {tail}")
}

pub(super) fn groups(
    conn: &Connection,
    selected: &Selection,
    start: &Option<String>,
    end: &Option<String>,
) -> Result<(Vec<Group>, bool), String> {
    if selected.session_id.is_some() {
        return Ok((vec![], false));
    }
    let workspace = selected.workspace.is_none();
    let sql = if workspace {
        query(
            "COALESCE(scope_key,'unattributed') AS workspace,MAX(display_path),",
            "GROUP BY workspace ORDER BY COUNT(*) DESC,workspace LIMIT 21 OFFSET ?5",
        )
    } else {
        query(
            "session_id,",
            "GROUP BY session_id ORDER BY COUNT(*) DESC,session_id DESC LIMIT 21 OFFSET ?5",
        )
    };
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let keys = CredentialSnapshot::read();
    let rows = stmt
        .query_map(
            params![
                start,
                end,
                selected.workspace,
                selected.session_id,
                i64::from(selected.page) * PAGE as i64
            ],
            |r| {
                if !workspace {
                    return Ok(Group::Session {
                        id: r.get(0)?,
                        totals: Totals::from_row(r, 1)?,
                    });
                }
                let key: String = r.get(0)?;
                let path: Option<String> = r
                    .get::<_, Option<String>>(1)?
                    .filter(|p| !keys.contains_key(p));
                let label = match key.as_str() {
                    UNKNOWN => "未记录项目归属".to_string(),
                    NO_PROJECT => "无项目".to_string(),
                    _ => path
                        .as_deref()
                        .and_then(|p| p.rsplit(['\\', '/']).find(|part| !part.is_empty()))
                        .map(str::to_owned)
                        .unwrap_or_else(|| {
                            format!("项目 {}", key.chars().take(8).collect::<String>())
                        }),
                };
                Ok(Group::Workspace {
                    key,
                    label,
                    path,
                    totals: Totals::from_row(r, 2)?,
                })
            },
        )
        .map_err(|e| e.to_string())?;
    let mut items = rows
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    let more = items.len() > PAGE;
    items.truncate(PAGE);
    Ok((items, more))
}

#[cfg(test)]
mod tests;

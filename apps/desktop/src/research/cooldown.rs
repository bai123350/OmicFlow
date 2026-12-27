//! Read-only literature transports share a durable per-origin cooldown.
//! No query, URL, security token or retry payload goes into this database.
use chrono::{DateTime, Utc};
use reqwest::{header::RETRY_AFTER, Response, Url};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

static FILE: OnceLock<PathBuf> = OnceLock::new();
#[cfg(test)]
tokio::task_local! { pub(super) static TEST_FILE: PathBuf; }

fn database() -> Option<PathBuf> {
    #[cfg(test)]
    if let Ok(file) = TEST_FILE.try_with(Clone::clone) {
        return Some(file);
    }
    FILE.get().cloned()
}
const DB: &str = "无法核对检索限流记录，未继续请求。";
pub(crate) fn configure(directory: &Path) {
    let _ = FILE.set(directory.join("literature-cooldown.sqlite3"));
}
fn open(path: &Path) -> Result<Connection, String> {
    let c = Connection::open(path).map_err(|_| DB)?;
    c.execute_batch("CREATE TABLE IF NOT EXISTS limits(scope TEXT PRIMARY KEY, until_ms INTEGER NOT NULL, status INTEGER NOT NULL, lease INTEGER NOT NULL DEFAULT 0)").map_err(|_|DB)?;
    Ok(c)
}

fn wait_message(code: u16, deadline: i64, now: i64) -> String {
    let seconds = deadline.saturating_sub(now).saturating_add(999) / 1000;
    let time = DateTime::from_timestamp_millis(deadline)
        .map(|t| t.to_rfc3339())
        .unwrap_or_else(|| "待核".into());
    format!(
        "检索服务暂时限流（HTTP {code}），最早 {time} 再试，剩余 {seconds} 秒。其他文献库可继续。"
    )
}
fn deadline(now: i64, value: Option<&str>) -> i64 {
    let at = value.map(str::trim).and_then(|v| {
        if v.bytes().all(|b| b.is_ascii_digit()) && !v.is_empty() {
            Some(now.saturating_add(v.parse::<i64>().unwrap_or(i64::MAX).saturating_mul(1000)))
        } else {
            DateTime::parse_from_rfc2822(v)
                .ok()
                .map(|d| d.timestamp_millis())
        }
    });
    at.unwrap_or_else(|| now.saturating_add(60000)).max(now)
}
fn reserve(c: &mut Connection, scope: &str, now: i64) -> Result<i64, String> {
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| DB)?;
    let row: Option<(i64, u16, i64)> = tx
        .query_row(
            "SELECT until_ms,status,lease FROM limits WHERE scope=?1",
            [scope],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|_| DB)?;
    let Some((at, status, lease)) = row else {
        return Ok(0);
    };
    if now < at.max(lease) {
        return Err(wait_message(status, at.max(lease), now));
    }
    // Only one caller probes after expiry. A lost response never starts a replay.
    let token = now.saturating_add(60000);
    tx.execute(
        "UPDATE limits SET lease=?1 WHERE scope=?2",
        params![token, scope],
    )
    .map_err(|_| DB)?;
    tx.commit().map_err(|_| DB)?;
    Ok(token)
}
fn finish(
    c: &Connection,
    scope: &str,
    token: i64,
    status: u16,
    retry: Option<&str>,
    now: i64,
) -> Result<(), String> {
    if status == 429 || (status == 503 && retry.is_some()) {
        let at = deadline(now, retry);
        c.execute("INSERT INTO limits(scope,until_ms,status) VALUES(?1,?2,?3)
 ON CONFLICT(scope) DO UPDATE SET until_ms=max(limits.until_ms,excluded.until_ms),status=excluded.status,lease=0",params![scope,at,status]).map_err(|_|DB)?;
        return Err(wait_message(status, at, now));
    }
    if token != 0 {
        c.execute(
            "DELETE FROM limits WHERE scope=?1 AND lease=?2",
            params![scope, token],
        )
        .map_err(|_| DB)?;
    }
    Ok(())
}
pub(super) struct Ticket {
    scope: String,
    token: i64,
}
impl Ticket {
    pub(super) fn begin(endpoint: &str) -> Result<Self, String> {
        let url = Url::parse(endpoint).map_err(|_| "文献库地址无效。")?;
        let scope = format!("{:x}", Sha256::digest(url.origin().ascii_serialization()));
        let token = match database() {
            Some(path) => reserve(&mut open(&path)?, &scope, Utc::now().timestamp_millis())?,
            None => 0,
        };
        Ok(Self { scope, token })
    }
    pub(super) fn check(self, r: &Response) -> Result<(), String> {
        let status = r.status().as_u16();
        if self.token == 0 && !matches!(status, 429 | 503) {
            return Ok(());
        }
        let Some(path) = database() else {
            return Ok(());
        };
        finish(
            &open(&path)?,
            &self.scope,
            self.token,
            status,
            r.headers().get(RETRY_AFTER).and_then(|v| v.to_str().ok()),
            Utc::now().timestamp_millis(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_one_probe_after_reopen_and_never_delay_a_different_provider() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wait.sqlite");
        let now = 1_000_001;
        let mut a = open(&path).unwrap();
        assert_eq!(reserve(&mut a, "crossref", now).unwrap(), 0);
        assert!(finish(&a, "crossref", 0, 429, Some("60"), now)
            .unwrap_err()
            .contains("60 秒"));
        drop(a);
        let mut b = open(&path).unwrap();
        assert_eq!(reserve(&mut b, "pubmed", now).unwrap(), 0);
        for t in 0..60 {
            assert!(reserve(&mut b, "crossref", now + t * 1000).is_err());
        }
        let claim = reserve(&mut b, "crossref", now + 60000).unwrap();
        let mut a = open(&path).unwrap();
        assert!(reserve(&mut a, "crossref", now + 60000).is_err());
        finish(&b, "crossref", claim, 200, None, now + 60000).unwrap();
        assert_eq!(reserve(&mut a, "crossref", now + 60001).unwrap(), 0);
        for code in [401, 403] {
            finish(&a, "crossref", 0, code, Some("60"), now).unwrap();
        }
        assert_eq!(reserve(&mut a, "crossref", now).unwrap(), 0);
        assert_eq!(deadline(0, Some("Thu, 01 Jan 1970 00:01:00 GMT")), 60000);
        assert_eq!(deadline(now, None), now + 60000);
    }
}

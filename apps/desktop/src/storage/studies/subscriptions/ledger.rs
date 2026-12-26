use super::*;
use std::collections::{BTreeMap, BTreeSet};

const NOTICE_TYPES: [&str; 4] = ["retraction", "concern", "correction", "notice"];

fn reason(p: &Paper, first: bool, known: bool) -> &'static str {
    for kind in NOTICE_TYPES {
        if p.notices.iter().any(|n| n.kind == kind) {
            return kind;
        }
    }
    if first {
        "baseline"
    } else if known {
        "changed"
    } else {
        "new"
    }
}

fn article_keys(paper: &Paper) -> impl Iterator<Item = String> + '_ {
    paper
        .doi
        .iter()
        .map(|v| format!("doi:{}", v.to_ascii_lowercase()))
        .chain(paper.pmid.iter().map(|v| format!("pmid:{v}")))
}

fn affected(paper: &Paper, index: &validation::ArticleKeys) -> Vec<Impact> {
    article_keys(paper)
        .flat_map(|key| index.get(&key).into_iter().flatten().copied())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|(study, version)| Impact { study, version })
        .collect()
}

fn citation_key(url: &str) -> Option<String> {
    if let Some(id) = crate::research::pubmed::id_from_url(url) {
        return Some(format!("pmid:{id}"));
    }
    let doi = url.strip_prefix("https://doi.org/").unwrap_or(url);
    doi.starts_with("10.")
        .then(|| format!("doi:{}", doi.to_ascii_lowercase()))
}

fn cited(draft: &manuscripts::Draft, paper: &Paper) -> Vec<usize> {
    let ids = article_keys(paper).collect::<BTreeSet<_>>();
    draft
        .citation_urls()
        .filter_map(|(section, url)| ids.contains(&citation_key(url)?).then_some(section))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

// A citation may be added long after a notice arrived. Rejoin the selected
// revision against local snapshots, never against their old section numbers.
// Only matched URLs and notice categories leave storage, not search terms.
type Notices = BTreeMap<String, BTreeSet<&'static str>>;

pub(in crate::storage::studies) fn publication_notices(
    c: &Connection,
    project: &str,
    session: i64,
    draft: &manuscripts::Draft,
) -> Result<Notices, String> {
    let mut index = Notices::new();
    if !exists(c, "desktop_research_subscriptions")? {
        return Ok(index);
    }
    for sub in read_many(c, project, session)? {
        let mut seen = BTreeSet::new();
        // Newest first, with the same article identity as the poll ledger.
        // A newer clean snapshot also supersedes an earlier notice.
        for update in sub.updates {
            let paper = update.paper;
            let id = paper
                .pmid
                .as_ref()
                .or(paper.doi.as_ref())
                .ok_or("订阅记录缺少标识。")?;
            if !seen.insert(id.clone()) || paper.notices.is_empty() {
                continue;
            }
            for key in article_keys(&paper) {
                index.entry(key).or_default().extend(
                    NOTICE_TYPES
                        .into_iter()
                        .filter(|kind| paper.notices.iter().any(|n| n.kind == *kind)),
                );
            }
        }
    }
    Ok(draft
        .citation_urls()
        .filter_map(|(_, url)| {
            let notices = index.get(&citation_key(url)?)?;
            Some((url.to_owned(), notices.clone()))
        })
        .collect())
}

pub(super) fn finish(
    c: &Connection,
    job: &Job,
    result: Result<Vec<Paper>, String>,
) -> Result<(), String> {
    let now: i64 = c
        .query_row("SELECT unixepoch()", [], |r| r.get(0))
        .map_err(db)?;
    let keys = CredentialSnapshot::read();
    let result = result.and_then(|items| {
        if items.iter().any(|p| secret(&json!(p), &keys)) {
            return Err("订阅响应包含凭据，已丢弃。".into());
        }
        Ok(items)
    });
    // A pause, deletion or later claim revokes this token. In particular, an
    // old request must never repopulate a deleted subscription.
    let error = result.as_ref().err().map(|s| {
        if keys.contains_key(s) {
            "订阅检查失败。"
        } else {
            s.as_str()
        }
    });
    let n=c.execute("UPDATE desktop_research_subscriptions SET token=NULL,lease=0,error=?3,
        checked=CASE WHEN ?3 IS NULL THEN ?4 ELSE checked END,
        next_check=?4+CASE WHEN ?3 IS NULL THEN interval_hours*3600 ELSE 3600 END
        WHERE id=?1 AND token=?2 AND paused=0 AND project=?5 AND session_id=?6 AND kind=?7 AND term=?8",
        params![job.id,job.token,error,now,job.project,job.session,job.kind,job.term]).map_err(db)?;
    if n == 0 {
        return Ok(());
    }
    let Ok(papers) = result else { return Ok(()) };
    let mut changes = Vec::new();
    for paper in papers {
        let key = paper
            .pmid
            .as_ref()
            .or(paper.doi.as_ref())
            .ok_or("缺少论文标识。")?;
        let fingerprint = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&paper).map_err(|_| "订阅记录序列化失败。")?)
        );
        let prev=c.query_row("SELECT fingerprint FROM desktop_research_seen WHERE subscription=?1 AND article=?2",
            params![job.id,key],|r|r.get::<_,String>(0)).optional().map_err(db)?;
        if prev.as_ref() == Some(&fingerprint) {
            continue;
        }
        c.execute("INSERT OR REPLACE INTO desktop_research_seen(subscription,article,fingerprint) VALUES(?1,?2,?3)",
            params![job.id,key,fingerprint]).map_err(db)?;
        changes.push((paper, prev.is_some()));
    }
    if changes.is_empty() {
        return Ok(());
    }
    let index = validation::recent_article_keys(c, &job.project, job.session)?;
    let revision = if exists(c, "desktop_manuscripts")? {
        Some(manuscripts::latest(c, &job.project)?).filter(|n| *n > 0)
    } else {
        None
    };
    let draft = revision.and_then(|r| {
        manuscripts::load(c, &job.project, r)
            .ok()
            .map(|(d, _, _)| d)
    });
    for (paper, known) in changes {
        let update = Update {
            created: now,
            kind: reason(&paper, job.first, known).into(),
            impact: affected(&paper, &index),
            sections: draft.as_ref().map(|d| cited(d, &paper)).unwrap_or_default(),
            revision,
            manuscript_unavailable: revision.is_some() && draft.is_none(),
            paper,
        };
        let encoded = serde_json::to_string(&update).map_err(|_| "订阅记录序列化失败。")?;
        c.execute(
            "INSERT INTO desktop_research_updates(subscription,created,payload) VALUES(?1,?2,?3)",
            params![job.id, now, encoded],
        )
        .map_err(db)?;
    }
    c.execute(
        "DELETE FROM desktop_research_updates WHERE subscription=?1 AND id NOT IN (
        SELECT id FROM desktop_research_updates WHERE subscription=?1 ORDER BY id DESC LIMIT 20)",
        [&job.id],
    )
    .map_err(db)?;
    Ok(())
}

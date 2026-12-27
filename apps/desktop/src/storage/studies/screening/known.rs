//! Blind known-item audit. The frozen list is separate from the research
//! archive and from retrieval prompts. Each check names one exact response.
use super::*;
use crate::research::{doi, pubmed};

const INVALID: &str = "已知论文清单缺失或摘要不符，无法核验。";
const BAD_ID: &str = "每行填写一个有效的 DOI 或 PMID，同一标识只能出现一次。";

fn identifier(text: &str) -> Option<String> {
    let lower = text.trim().to_ascii_lowercase();
    let raw = lower.as_str();
    let id = raw.strip_prefix("pmid:").map(str::trim).unwrap_or(raw);
    if let Some(pmid) = pubmed::id_from_url(raw)
        .or_else(|| kagent_core::agent::research_loop::valid_pmid(id).then_some(id))
    {
        return Some(format!("pmid:{pmid}"));
    }
    let id = raw
        .strip_prefix("doi:")
        .map(str::trim)
        .or_else(|| raw.strip_prefix("https://doi.org/"))
        .or_else(|| raw.strip_prefix("https://dx.doi.org/"))
        .unwrap_or(raw);
    if id.contains(['?', '#']) {
        return None;
    }
    doi::resolver_url(id)?;
    Some(format!("doi:{id}"))
}

fn parse(raw: &str) -> Result<Vec<String>, String> {
    if raw.len() > 32768 || crate::models::contains_provider_key(raw) {
        return Err("清单过长或包含凭据。".into());
    }
    let mut ids = Vec::new();
    for line in raw.lines().map(str::trim).filter(|v| !v.is_empty()) {
        let id = identifier(line).ok_or(BAD_ID)?;
        if ids.contains(&id) {
            return Err(BAD_ID.into());
        }
        ids.push(id);
    }
    if ids.is_empty() || ids.len() > 100 || secret(&json!(ids), &CredentialSnapshot::read()) {
        return Err("请提供 1 至 100 个不含凭据的已知标识。".into());
    }
    Ok(ids)
}

pub(super) struct Scope<'a> {
    pub c: &'a Connection,
    pub project: &'a str,
    pub study: i64,
    pub session: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Frozen {
    cutoff: i64,
    manuscript: i64,
    ids: Vec<String>,
    created: String,
}

impl Scope<'_> {
    fn ensure(&self) -> Result<(), String> {
        self.c
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS desktop_known_papers(
            project TEXT NOT NULL, study INTEGER NOT NULL, session INTEGER NOT NULL,
            sequence INTEGER NOT NULL, body TEXT NOT NULL, stamp TEXT NOT NULL,
            PRIMARY KEY(project,study,session,sequence),
            FOREIGN KEY(project,study) REFERENCES desktop_studies(project,id) ON DELETE CASCADE)",
            )
            .map_err(db)
    }

    fn stamp(&self, n: i64, raw: &str) -> String {
        ledger::stamp((self.project, self.study, self.session, n, raw))
    }

    pub(super) fn list(&self) -> Result<Vec<Value>, String> {
        self.ensure()?;
        let mut stmt = self
            .c
            .prepare(
                "SELECT sequence,body,stamp FROM desktop_known_papers
            WHERE project=?1 AND study=?2 AND session=?3 ORDER BY sequence DESC",
            )
            .map_err(db)?;
        let mut rows = stmt
            .query(params![self.project, self.study, self.session])
            .map_err(db)?;
        let mut out = vec![];
        while let Some(row) = rows.next().map_err(db)? {
            let n = row.get(0).map_err(db)?;
            let raw: String = row.get(1).map_err(db)?;
            let stamp: String = row.get(2).map_err(db)?;
            let Ok(f) = serde_json::from_str::<Frozen>(&raw) else {
                out.push(json!({"id":n,"invalid":true}));
                continue;
            };
            if self.stamp(n, &raw) != stamp {
                out.push(json!({"id":n,"invalid":true}));
                continue;
            }
            // No registered identifiers on routine reads.
            out.push(json!({"id":n,"cutoff":f.cutoff,"count":f.ids.len(),"created":f.created}));
        }
        Ok(out)
    }

    pub(super) fn lock(&self, after: i64, entries: &str) -> Result<Vec<Value>, String> {
        if self
            .list()?
            .first()
            .and_then(|v| v["id"].as_i64())
            .unwrap_or(0)
            != after
        {
            return Err("已有新清单，请刷新后重新锁定。".into());
        }
        let ids = parse(entries)?;
        let (cutoff,created)=self.c.query_row(
            "SELECT coalesce(max(id),0),strftime('%Y-%m-%dT%H:%M:%fZ','now') FROM desktop_study_versions",
            [],|r|Ok((r.get(0)?,r.get(1)?))).map_err(db)?;
        manuscripts::ensure(self.c)?;
        let f = Frozen {
            cutoff,
            created,
            ids,
            manuscript: manuscripts::latest(self.c, self.project)?,
        };
        let n = after + 1;
        let body = serde_json::to_string(&f).map_err(|e| e.to_string())?;
        self.c
            .execute(
                "INSERT INTO desktop_known_papers VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    self.project,
                    self.study,
                    self.session,
                    n,
                    body,
                    self.stamp(n, &body)
                ],
            )
            .map_err(db)?;
        self.list()
    }

    fn load(&self, n: i64, version: i64) -> Result<Frozen, String> {
        self.ensure()?;
        let (raw,stamp):(String,String)=self.c.query_row(
            "SELECT body,stamp FROM desktop_known_papers WHERE project=?1 AND study=?2 AND session=?3 AND sequence=?4",
            params![self.project,self.study,self.session,n],|r|Ok((r.get(0)?,r.get(1)?))).map_err(|_|INVALID)?;
        if stamp != self.stamp(n, &raw) {
            return Err(INVALID.into());
        }
        let frozen: Frozen = serde_json::from_str(&raw).map_err(|_| INVALID)?;
        if parse(&frozen.ids.join("\n"))? != frozen.ids {
            return Err(INVALID.into());
        }
        // Re-saving an older search must not turn it into a prospective test.
        let eligible:bool=self.c.query_row("SELECT EXISTS(SELECT 1 FROM desktop_study_versions v
            WHERE v.project=?1 AND v.study=?2 AND v.session=?3 AND v.id=?4 AND v.id>?5
            AND v.kind IN ('discovery','literature') AND NOT EXISTS(
                SELECT 1 FROM desktop_study_versions old WHERE old.project=v.project
                AND old.session=v.session AND old.kind=v.kind AND old.origin=v.origin AND old.id<=?5))",
            params![self.project,self.study,self.session,version,frozen.cutoff],|r|r.get(0)).map_err(db)?;
        if !eligible {
            return Err("仅可核验锁定后在本会话中新归档的检索，历史检索的新版回执不可用。".into());
        }
        Ok(frozen)
    }

    pub(super) fn check(&self, n: i64, version: i64, round: Option<i64>) -> Result<Value, String> {
        let f = self.load(n, version)?;
        let (digest, papers) =
            candidates::audit_snapshot(self.c, self.project, self.study, version)
                .map_err(|_| "原始检索回执缺失、不完整或无法读取，不能核验。")?;
        let cycle = round
            .map(|number| Round::load(self.c, self.study, number))
            .transpose()?
            .filter(|r| {
                r.pins
                    .iter()
                    .any(|pin| pin.version == version && pin.digest == digest)
            });
        let screened = cycle
            .as_ref()
            .map(|r| rows(self.c, self.project, r))
            .transpose()?;
        let cited = manuscripts::verified_text_citations(self.c, self.project, f.manuscript)?;
        let mut hits = HashMap::<String, Vec<&Paper>>::new();
        let mut missing_ids = false;
        let mut aliases = HashSet::new();
        let registered: HashSet<_> = f.ids.iter().collect();
        for paper in &papers {
            let ids: BTreeSet<_> = paper.urls.iter().filter_map(|s| identifier(s)).collect();
            missing_ids |= ids.is_empty();
            if ids.iter().filter(|s| registered.contains(*s)).count() > 1 {
                aliases.extend(ids.iter().cloned());
            }
            for key in ids {
                hits.entry(key).or_default().push(paper);
            }
        }
        let mut found = 0;
        let mut admitted = 0;
        let mut used = 0;
        let mut rows_out = vec![];
        for key in &f.ids {
            let mut item = json!({"identifier":key});
            let Some(records) = hits.get(key) else {
                item["first"] = json!(if missing_ids { "unknown" } else { "not_found" });
                rows_out.push(item);
                continue;
            };
            if aliases.contains(key) {
                item["first"] = json!("alias");
                rows_out.push(item);
                continue;
            }
            found += 1;
            let locators: HashSet<_> = records
                .iter()
                .flat_map(|p| p.sources.iter().map(|s| s.locator.as_str()))
                .collect();
            item["locators"] = json!(locators.iter().copied().collect::<BTreeSet<_>>());
            let matches: Vec<_> = screened
                .iter()
                .flatten()
                .filter(|row| {
                    row.paper
                        .sources
                        .iter()
                        .any(|s| s.version == version && locators.contains(s.locator.as_str()))
                })
                .collect();
            let first = match matches.as_slice() {
                [] => "unscreened",
                [r] if r.blocked
                    || !r.paper.sources.iter().any(|s| {
                        s.version == version && !s.blocked && locators.contains(s.locator.as_str())
                    }) =>
                {
                    "blocked"
                }
                [r] => {
                    if let Some(entry) = r.history.first() {
                        item["reason"] = json!(entry.reason);
                    }
                    match r.decision {
                        Decision::Exclude => "excluded",
                        Decision::Review => "review",
                        Decision::Pending => "pending",
                        Decision::Include => {
                            admitted += 1;
                            if let Some((_, citations)) = &cited {
                                let used_here =
                                    citations.iter().any(|(v, id, url)| {
                                        r.paper.sources.iter().any(|s| {
                                            !s.blocked && s.version == *v && s.locator == *id
                                        }) || identifier(url).as_ref() == Some(key)
                                    });
                                if used_here {
                                    used += 1;
                                    "cited"
                                } else {
                                    "uncited"
                                }
                            } else {
                                "no_manuscript"
                            }
                        }
                    }
                }
                _ => "blocked",
            };
            item["first"] = json!(first);
            rows_out.push(item);
        }
        let result = json!({"id":n,"version":version,"digest":digest,"round":cycle.as_ref().map(|r|r.round),
            "manuscript":cited.as_ref().map(|d|d.0),"total":f.ids.len(),"found":found,
            "included":screened.as_ref().map(|_|admitted),"cited":screened.as_ref().and(cited.as_ref()).map(|_|used),
            "unresolved":rows_out.iter().filter(|r|r["first"]=="unknown"||r["first"]=="alias").count(),"rows":rows_out});
        if secret(&result, &CredentialSnapshot::read()) {
            return Err(INVALID.into());
        }
        Ok(result)
    }
}

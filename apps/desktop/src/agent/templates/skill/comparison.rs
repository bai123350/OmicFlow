//! Offline instruction checks. Positive training feedback can seed an editable
//! candidate. Holdout checks only inspect the resulting text, never generate it.
use super::*;
use crate::storage::studies::{
    self,
    regression::{self, Case, Split},
};
use sha2::{Digest, Sha256};
mod answers;
pub(crate) use answers::Submission;

const CHANGED: &str = "课题、评估样例或技能对照已变化，请重新打开并预览草稿。";

pub(super) fn schema(c: &Connection) -> Result<(), String> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS workflow_skill_bases(
        proposal INTEGER PRIMARY KEY REFERENCES workflow_skill_proposals(id) ON DELETE CASCADE,
        revision INTEGER NOT NULL, body TEXT NOT NULL, hash TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS workflow_skill_comparisons(
        proposal INTEGER NOT NULL REFERENCES workflow_skill_proposals(id) ON DELETE CASCADE,
        revision INTEGER NOT NULL, digest TEXT NOT NULL, parent TEXT NOT NULL,
        dataset TEXT NOT NULL, report TEXT NOT NULL, approved INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY(proposal,revision));
        CREATE TABLE IF NOT EXISTS workflow_skill_answers(
        proposal INTEGER NOT NULL, revision INTEGER NOT NULL, body TEXT NOT NULL, hash TEXT NOT NULL,
        PRIMARY KEY(proposal,revision), FOREIGN KEY(proposal,revision)
        REFERENCES workflow_skill_comparisons(proposal,revision) ON DELETE CASCADE);",
    )
    .map_err(db)
}

fn hash(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn fields(d: &Draft) -> [&str; 4] {
    [&d.description, &d.inputs, &d.procedure, &d.failures]
}

fn has(d: &Draft, needle: &str) -> bool {
    let phrase = needle.to_lowercase();
    fields(d).iter().any(|s| s.to_lowercase().contains(&phrase))
}

fn check(case: &Case, contains: impl Fn(&str) -> bool) -> Value {
    let required = &case.spec.require;
    let forbidden = &case.spec.avoid;
    let missing = !required.is_empty() && !contains(required);
    let prohibited = !forbidden.is_empty() && contains(forbidden);
    json!({"pass":!missing&&!prohibited,"missing":missing,"prohibited":prohibited})
}

pub(super) struct Dataset {
    study: Option<i64>,
    key: String,
    cases: Vec<Case>,
    overlap: Value,
}

impl Dataset {
    pub(super) fn load(c: &Connection, project: &str, session: i64) -> Result<Self, String> {
        let study = studies::selected(c, project, session, false)?;
        let cases = regression::current(c, project, session, study)?;
        let hashes = cases.iter().map(|r| &r.hash).collect::<Vec<_>>();
        let overlap = regression::overlap::audit(c, project, session, study, &cases)?;
        let key = hash(&json!([project, session, study, hashes, overlap]).to_string());
        Ok(Self {
            study,
            key,
            cases,
            overlap,
        })
    }

    fn training(&self) -> impl Iterator<Item = &Case> {
        self.cases
            .iter()
            .filter(|r| r.spec.split == Split::Train && !r.spec.require.is_empty())
    }

    fn held_out(&self) -> impl Iterator<Item = &Case> {
        self.cases.iter().filter(|r| {
            r.spec.split == Split::Holdout
                && (!r.spec.require.is_empty() || !r.spec.avoid.is_empty())
        })
    }

    pub(super) fn summary(&self) -> Value {
        let all_holdout = self
            .cases
            .iter()
            .filter(|r| r.spec.split == Split::Holdout)
            .count();
        json!({"study":self.study,"key":self.key,"training":self.training().count(),
            "holdout":self.held_out().count(),"eligible":self.held_out().filter(|case|self.overlap[&case.hash]["eligible"]==true).count(),"no_rule":all_holdout-self.held_out().count()})
    }

    pub(super) fn verify(&self, key: Option<&str>) -> Result<(), String> {
        if key == Some(self.key.as_str()) || (key.is_none() && self.study.is_none()) {
            Ok(())
        } else {
            Err(CHANGED.into())
        }
    }

    pub(super) fn suggest(
        &self,
        mut draft: Draft,
        name: &str,
        receipt: &str,
    ) -> Result<Value, String> {
        let mut applied = vec![];
        for case in self.training() {
            let rule = &case.spec.require;
            if !has(&draft, rule) {
                draft.failures.push_str("\n- ");
                draft.failures.push_str(rule);
                applied.push(
                    json!({"label":case.spec.label,"hash":case.hash,"revision":case.revision}),
                );
            }
        }
        draft.markdown(name, receipt)?;
        Ok(json!({"draft":draft,"applied":applied}))
    }

    fn report(&self, baseline: &Draft, candidate: &Draft, revision: i64) -> Value {
        let mut before = 0;
        let mut after = 0;
        let mut regressions = 0;
        let mut checks = vec![];
        for case in self.held_out() {
            let previous = check(case, |needle| has(baseline, needle));
            let current = check(case, |needle| has(candidate, needle));
            if previous["pass"] == true {
                before += 1;
            }
            if current["pass"] == true {
                after += 1;
            }
            let regression = previous["pass"] == true && current["pass"] == false;
            if regression {
                regressions += 1;
            }
            let replay = case.report();
            checks.push(
                json!({"label":case.spec.label,"role":case.spec.role,"revision":case.revision,
                "source":replay["source"],"historical_replay":replay["pass"],
                "hash":case.hash,"overlap":self.overlap[&case.hash],"before":previous,"after":current,"regression":regression,
                "require":case.spec.require,"avoid":case.spec.avoid}),
            );
        }
        let changed: Vec<_> = ["description", "inputs", "procedure", "failures"]
            .into_iter()
            .zip(fields(baseline).into_iter().zip(fields(candidate)))
            .filter_map(|(key, (a, b))| (a.trim() != b.trim()).then_some(key))
            .collect();
        json!({"dataset":self.summary(),"baseline_revision":revision,"before":before,"after":after,"independent":independent(&checks),
            "model_execution":"not_run","instruction_checks":if checks.is_empty(){"not_run"}else{"completed"},
            "regressions":regressions,"changed":changed,"checks":checks})
    }

    pub(super) fn preview(
        &self,
        c: &Connection,
        id: i64,
        revision: i64,
        previous: &Draft,
        candidate: &Draft,
        digest: &str,
    ) -> Result<Value, String> {
        let encoded = previous.encode()?;
        let parent = hash(&encoded);
        c.execute(
            "INSERT OR IGNORE INTO workflow_skill_bases(proposal,revision,body,hash)
            VALUES(?1,?2,?3,?4)",
            params![id, revision - 1, encoded, parent],
        )
        .map_err(db)?;
        let (base_rev, base, markdown) = baseline(c, id)?;
        let report = self.report(&base, candidate, base_rev);
        c.execute(
            "INSERT INTO workflow_skill_comparisons(proposal,revision,digest,parent,dataset,report)
            VALUES(?1,?2,?3,?4,?5,?6)",
            params![id, revision, digest, parent, self.key, report.to_string()],
        )
        .map_err(db)?;
        Ok(
            json!({"report":report,"baseline":base,"baseline_markdown":markdown,
            "baseline_digest":hash(&markdown),"parent":parent}),
        )
    }

    pub(super) fn approve(
        &self,
        c: &Connection,
        id: i64,
        revision: i64,
        candidate: &Draft,
        digest: &str,
        answer_hash: Option<&str>,
    ) -> Result<(), String> {
        let (base_rev, base, markdown) = baseline(c, id)?;
        match (answers::read(c, id, revision)?, answer_hash) {
            (None, None) => {}
            (Some((token, r)), Some(expected))
                if token == expected
                    && r["baseline_digest"] == hash(&markdown)
                    && r["candidate_digest"] == digest
                    && r["dataset"] == self.key => {}
            _ => return Err(CHANGED.into()),
        }
        let report = self.report(&base, candidate, base_rev);
        let n=c.execute("UPDATE workflow_skill_comparisons SET approved=1
            WHERE proposal=?1 AND revision=?2 AND digest=?3 AND dataset=?4 AND report=?5 AND approved=0",
            params![id,revision,digest,self.key,report.to_string()]).map_err(db)?;
        if n != 1 {
            return Err(CHANGED.into());
        }
        Ok(())
    }
}

fn independent(checks: &[Value]) -> Value {
    let eligible: Vec<_> = checks
        .iter()
        .filter(|row| row["overlap"]["eligible"] == true)
        .collect();
    let passes = |key: &str| {
        eligible
            .iter()
            .filter(|row| row[key]["pass"] == true)
            .count()
    };
    json!({"count":eligible.len(),"before":passes("before"),"after":passes("after")})
}

fn baseline(c: &Connection, id: i64) -> Result<(i64, Draft, String), String> {
    let (rev, body, expected, receipt): (i64, String, String, String) = c
        .query_row(
            "SELECT b.revision,b.body,b.hash,p.receipt FROM workflow_skill_bases b
        JOIN workflow_skill_proposals p ON p.id=b.proposal WHERE b.proposal=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(db)?
        .ok_or(CHANGED)?;
    if hash(&body) != expected || crate::models::contains_provider_key(&body) {
        return Err(CHANGED.into());
    }
    let draft: Draft = serde_json::from_str(&body).map_err(|_| CHANGED)?;
    let markdown = draft.render(&format!("workflow-{id}"), &receipt)?;
    Ok((rev, draft, markdown))
}

pub(super) fn history(c: &Connection, id: i64) -> Result<Value, String> {
    let mut stmt = c
        .prepare(
            "SELECT revision,digest,parent,report,approved FROM workflow_skill_comparisons
        WHERE proposal=?1 ORDER BY revision DESC LIMIT 20",
        )
        .map_err(db)?;
    let mut rows = stmt.query([id]).map_err(db)?;
    let mut list = vec![];
    while let Some(r) = rows.next().map_err(db)? {
        let body: String = r.get(3).map_err(db)?;
        let report: Value = serde_json::from_str(&body).map_err(|_| CHANGED)?;
        let observed=answers::read(c,id,r.get(0).map_err(db)?)?.map(|(_,v)|json!({
            "count":v["count"],"before":v["before"],"after":v["after"],"regressions":v["regressions"]}));
        list.push(json!({"revision":r.get::<_,i64>(0).map_err(db)?,"digest":r.get::<_,String>(1).map_err(db)?,
            "parent":r.get::<_,String>(2).map_err(db)?,"approved":r.get::<_,bool>(4).map_err(db)?,
            "before":report["before"],"after":report["after"],"count":report["dataset"]["holdout"],
            "regressions":report["regressions"],"answers":observed}));
    }
    Ok(json!(list))
}

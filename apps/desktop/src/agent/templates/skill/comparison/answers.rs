//! Optional human-supplied observations from two independent runs. The host
//! evaluates the text locally and retains hashes and checks, never the answers.
use super::*;
use std::collections::HashSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Submission {
    baseline_digest: String,
    dataset: String,
    baseline_run: String,
    candidate_run: String,
    confirmed: bool,
    pairs: Vec<Pair>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pair {
    hash: String,
    revision: i64,
    baseline: String,
    candidate: String,
}

fn alias(text: &str) -> bool {
    validate_text(text, 48, true)
        && text
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        && !text.to_ascii_lowercase().starts_with("sk-")
}

fn observed(text: &str, case: &Case) -> Result<Value, String> {
    let text = text.trim();
    let lower = text.to_lowercase();
    if !validate_text(text, 6000, true)
        || text.contains(['@', '\\'])
        || lower.contains("://")
        || lower.contains("sk-")
        || lower.contains("bearer ")
        || text
            .split(|c: char| !c.is_ascii_digit())
            .any(|n| n.len() >= 10)
    {
        return Err("每项须填写两份脱敏回答，各限 6000 字。请移除地址、凭据和长编号。".into());
    }
    let mut result = check(case, |phrase| lower.contains(&phrase.to_lowercase()));
    result["sha256"] = json!(hash(text));
    Ok(result)
}

impl Dataset {
    pub(in crate::agent::templates::skill) fn record_answers(
        &self,
        c: &Connection,
        id: i64,
        revision: i64,
        candidate: &Draft,
        digest: &str,
        input: Submission,
    ) -> Result<Value, String> {
        self.verify(Some(&input.dataset))?;
        let (base_rev, base, markdown) = baseline(c, id)?;
        let baseline_digest = hash(&markdown);
        if baseline_digest != input.baseline_digest {
            return Err(CHANGED.into());
        }
        if !input.confirmed
            || !alias(&input.baseline_run)
            || !alias(&input.candidate_run)
            || input
                .baseline_run
                .eq_ignore_ascii_case(&input.candidate_run)
        {
            return Err("请为两次独立运行填写不同的匿名代号，并确认已经脱敏。".into());
        }
        if input.pairs.is_empty() || input.pairs.len() > self.held_out().count() {
            return Err("请选择至少一条有检查要求的留出样例。".into());
        }
        let expected = self.report(&base, candidate, base_rev);
        let valid=c.query_row("SELECT EXISTS(SELECT 1 FROM workflow_skill_comparisons
            WHERE proposal=?1 AND revision=?2 AND digest=?3 AND dataset=?4 AND report=?5 AND approved=0)",
            params![id,revision,digest,self.key,expected.to_string()],|r|r.get::<_,bool>(0)).map_err(db)?;
        if !valid {
            return Err(CHANGED.into());
        }
        let mut seen = HashSet::new();
        let mut checks = vec![];
        let (mut before, mut after, mut regressions) = (0, 0, 0);
        for pair in input.pairs {
            let case = self
                .held_out()
                .find(|v| v.hash == pair.hash && v.revision == pair.revision)
                .ok_or(CHANGED)?;
            if !seen.insert(pair.hash) {
                return Err("请勿重复提交同一留出样例。".into());
            }
            let old = observed(&pair.baseline, case)?;
            let new = observed(&pair.candidate, case)?;
            let regression = old["pass"] == true && new["pass"] == false;
            if old["pass"] == true {
                before += 1;
            }
            if new["pass"] == true {
                after += 1;
            }
            if regression {
                regressions += 1;
            }
            checks.push(
                json!({"hash":case.hash,"revision":case.revision,"role":case.spec.role,"overlap":self.overlap[&case.hash],
                "before":old,"after":new,"regression":regression}),
            );
        }
        let report = json!({"source":"manual","baseline_run":input.baseline_run,"candidate_run":input.candidate_run,
            "baseline_digest":baseline_digest,"candidate_digest":digest,"dataset":self.key,
            "before":before,"after":after,"regressions":regressions,"count":checks.len(),
            "total":self.held_out().count(),"independent":super::independent(&checks),"checks":checks});
        let body = report.to_string();
        let token = stamp(id, revision, &body);
        let n = c
            .execute(
                "INSERT OR IGNORE INTO workflow_skill_answers(proposal,revision,body,hash)
            VALUES(?1,?2,?3,?4)",
                params![id, revision, body, token],
            )
            .map_err(db)?;
        if n != 1 {
            return Err("本版已有回答对照，请重新预览新版本后再录入。".into());
        }
        Ok(json!({"report":report,"hash":token}))
    }
}

fn stamp(id: i64, revision: i64, body: &str) -> String {
    hash(&json!([id, revision, body]).to_string())
}

pub(super) fn read(
    c: &Connection,
    id: i64,
    revision: i64,
) -> Result<Option<(String, Value)>, String> {
    let row: Option<(String, String)> = c
        .query_row(
            "SELECT hash,body FROM workflow_skill_answers
        WHERE proposal=?1 AND revision=?2",
            params![id, revision],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db)?;
    let Some((token, body)) = row else {
        return Ok(None);
    };
    if token != stamp(id, revision, &body) {
        return Err(CHANGED.into());
    }
    Ok(Some((
        token,
        serde_json::from_str(&body).map_err(|_| CHANGED)?,
    )))
}

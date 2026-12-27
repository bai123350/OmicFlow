//! In-memory screening of authorised evidence only. A matching fragment is a
//! review candidate, not proof that the questions or their answers are identical.
use super::*;
use std::collections::{BTreeSet, HashSet};

#[derive(Default)]
struct Material {
    papers: BTreeSet<String>,
    locations: HashSet<[u8; 32]>,
    texts: HashSet<[u8; 32]>,
    grams: HashSet<[u8; 32]>,
    incomplete: bool,
}
fn hash(s: &str) -> [u8; 32] {
    Sha256::digest(s.as_bytes()).into()
}

fn inspect(scope: &Scope<'_>, session: i64, case: &Case) -> Result<Material, String> {
    let unknown = || Material {
        incomplete: true,
        ..Default::default()
    };
    let Some(r) = receipt(scope, session, case.source.id)? else {
        return Ok(unknown());
    };
    if r.digest != case.source.digest || r.target != case.source.target {
        return Ok(unknown());
    }
    let v = scope.load(r.target)?;
    if unavailable(&v) || v.session != session || scope.warning(&v, None, 0)?.is_some() {
        return Ok(unknown());
    }
    let mut info = Material {
        papers: identity::keys(&v, None, false),
        ..Default::default()
    };
    let sources = v.data["evidence"]["sources"].as_array();
    if let Some(items) = sources {
        info.incomplete = items.len() > 64;
        for row in items.iter().take(64) {
            if row["hidden"] == true || row["withdrawn"] == true || row["authorized"] == false {
                info.incomplete = true;
                continue;
            }
            if let (Some(version), Some(locator)) = (
                row["sha256"]
                    .as_str()
                    .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())),
                row["locator"].as_str().filter(|s| !s.is_empty()),
            ) {
                info.locations
                    .insert(hash(&json!([version, locator]).to_string()));
            }
            let Some(text) = row["text"].as_str().filter(|v| !v.trim().is_empty()) else {
                info.incomplete = true;
                continue;
            };
            if text.len() > 128 * 1024 {
                info.incomplete = true;
                continue;
            }
            let normalized = text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase();
            info.texts.insert(hash(&normalized));
            if info.grams.len() >= 4096 {
                continue;
            }
            let letters = normalized
                .chars()
                .filter(|c| c.is_alphanumeric())
                .take(4096)
                .collect::<Vec<_>>();
            for w in letters.windows(16).step_by(4).take(4096 - info.grams.len()) {
                info.grams.insert(hash(&w.iter().collect::<String>()));
            }
        }
    }
    // Only typed and bound evidence links count. Ignore prompts, labels and common templates.
    if let Some(links) = v.data["evidence"].as_array() {
        for l in links {
            if let (Some(id), Some(sha), Some(loc)) = (
                l["version"].as_i64(),
                l["digest"].as_str(),
                l["locator"].as_str().filter(|s| !s.is_empty()),
            ) {
                let parent = scope.load(id)?;
                if parent.digest == sha
                    && parent.session == session
                    && !unavailable(&parent)
                    && scope.warning(&parent, None, 0)?.is_none()
                {
                    info.locations.insert(hash(&json!([sha, loc]).to_string()));
                } else {
                    info.incomplete = true
                }
            }
        }
    }
    info.incomplete |= info.texts.is_empty() && info.locations.is_empty();
    Ok(info)
}

fn relation(a: &Material, b: &Material) -> Option<&'static str> {
    if !a.locations.is_disjoint(&b.locations) {
        return Some("location");
    }
    if !a.texts.is_disjoint(&b.texts) {
        return Some("passage");
    }
    let n = a.grams.len().min(b.grams.len());
    if n >= 10 && a.grams.intersection(&b.grams).count() * 5 >= 4 * n {
        return Some("similar");
    }
    if !a.papers.is_disjoint(&b.papers) {
        return Some("paper");
    }
    None
}

fn init(c: &Connection) -> Result<(), String> {
    c.execute_batch("CREATE TABLE IF NOT EXISTS desktop_overlap_reviews(
 seq INTEGER PRIMARY KEY,project TEXT NOT NULL,study INTEGER NOT NULL,session INTEGER NOT NULL,
 binding TEXT NOT NULL,reason TEXT NOT NULL,
 FOREIGN KEY(project,study) REFERENCES desktop_studies(project,id) ON DELETE CASCADE);
 CREATE INDEX IF NOT EXISTS overlap_binding ON desktop_overlap_reviews(project,study,session,binding,seq);").map_err(db)
}
pub(crate) fn audit(
    c: &Connection,
    p: &str,
    s: i64,
    study: Option<i64>,
    cases: &[Case],
) -> Result<Value, String> {
    let Some(study) = study else {
        return Ok(json!({}));
    };
    init(c)?;
    let scope = Scope::new(c, p, study)?;
    let material = |r: &Case| {
        inspect(&scope, s, r).unwrap_or_else(|_| Material {
            incomplete: true,
            ..Default::default()
        })
    };
    let train: Vec<_> = cases
        .iter()
        .filter(|v| v.spec.split == Split::Train)
        .map(|v| (v, material(v)))
        .collect();
    let sources: Vec<_> = train.iter().map(|(v, _)| &v.hash).collect();
    let mut out = json!({});
    for case in cases.iter().filter(|v| v.spec.split == Split::Holdout) {
        let row = material(case);
        let mut matches = vec![];
        for (other, m) in &train {
            if let Some(reason) = relation(&row, m) {
                matches.push(
                    json!({"source":other.source.id,"revision":other.revision,"kind":reason}),
                );
            }
        }
        let binding = format!(
            "{:x}",
            Sha256::digest(json!([1, p, s, study, case.hash, sources, matches]).to_string())
        );
        let missing = row.incomplete || train.iter().any(|(_, m)| m.incomplete);
        let state = if missing {
            "unchecked"
        } else if matches.is_empty() {
            "clear"
        } else {
            "review"
        };
        let review: Option<(i64, String)> = if state == "review" {
            c.query_row("SELECT seq,reason FROM desktop_overlap_reviews WHERE project=?1 AND study=?2 AND session=?3 AND binding=?4 ORDER BY seq DESC LIMIT 1",params![p,study,s,binding],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(db)?
        } else {
            None
        };
        let (seq, reason) = review.unwrap_or_default();
        let eligible = state == "clear"
            || matches!(
                reason.as_str(),
                "different_question" | "common_template" | "distinct_material"
            );
        out[&case.hash] = json!({"source":case.source.id,"state":state,"eligible":eligible,"matches":matches,"reason":reason,"binding":binding,"revision":seq});
    }
    Ok(out)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Review {
    pub study: i64,
    binding: String,
    revision: i64,
    reason: String,
}
pub(crate) fn review(c: &Connection, p: &str, s: i64, r: Review) -> Result<(), String> {
    let cases = current(c, p, s, Some(r.study))?;
    let report = audit(c, p, s, Some(r.study), &cases)?;
    if !matches!(
        r.reason.as_str(),
        "shared_evidence"
            | "different_question"
            | "common_template"
            | "distinct_material"
            | "defer"
    ) || !report.as_object().is_some_and(|rows| {
        rows.values().any(|v| {
            v["binding"] == r.binding && v["revision"] == r.revision && v["state"] == "review"
        })
    }) {
        return Err(STALE.into());
    }
    c.execute("INSERT INTO desktop_overlap_reviews(project,study,session,binding,reason) VALUES(?1,?2,?3,?4,?5)",params![p,r.study,s,r.binding,r.reason]).map_err(db)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_receipts_using_the_same_evidence_require_scoped_review() {
        let c = crate::storage::test_connection();
        let st = create(&c, "A", 1, "study").unwrap();
        let scope = Scope::new(&c, "A", st).unwrap();
        let make = |origin: &str, split: Split, text: &str| {
            let v=scope.save("literature",1,origin,json!({"status":"failed","question":"shared prompt","evidence":{"sources":[{"id":1,"text":text,"urls":["https://doi.org/10.1234/test"]}]}})).unwrap();
            save(
                &c,
                "A",
                1,
                st,
                Change {
                    source: v.id,
                    digest: v.digest,
                    revision: 0,
                    confirmed: true,
                    spec: Some(Spec {
                        split,
                        role: "support".into(),
                        label: "test".into(),
                        require: "evidence".into(),
                        avoid: String::new(),
                        expected: vec![],
                        failed: true,
                    }),
                },
            )
            .unwrap();
        };
        make("a", Split::Train, "Confidential evidence 32");
        make("b", Split::Holdout, "Confidential evidence 32");
        make("c", Split::Holdout, "Other finding");
        make("d", Split::Holdout, "");
        let check = || {
            let cases = current(&c, "A", 1, Some(st)).unwrap();
            audit(&c, "A", 1, Some(st), &cases).unwrap()
        };
        let report = check();
        assert!(!report.to_string().contains("Confidential"));
        let all = report.as_object().unwrap();
        assert!(all
            .values()
            .any(|v| v["state"] == "unchecked" && v["eligible"] == false));
        assert!(all.values().any(|v| v["matches"][0]["kind"] == "paper"));
        let risk = all
            .values()
            .find(|v| v["matches"][0]["kind"] == "passage")
            .unwrap();
        assert_eq!(risk["eligible"], false);
        let decide = || Review {
            study: st,
            binding: risk["binding"].as_str().unwrap().to_owned(),
            revision: 0,
            reason: "different_question".into(),
        };
        review(&c, "A", 1, decide()).unwrap();
        assert!(review(&c, "A", 1, decide()).is_err());
        assert_eq!(
            check()
                .as_object()
                .unwrap()
                .values()
                .filter(|v| v["eligible"] == true)
                .count(),
            1
        );
        make("e", Split::Train, "Another document");
        assert!(!check()
            .as_object()
            .unwrap()
            .values()
            .any(|v| v["eligible"] == true));
    }
}

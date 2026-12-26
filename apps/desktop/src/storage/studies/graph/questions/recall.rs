//! Evaluate the actual full ranking before the six-result presentation cap.
//! Only author-supplied relevance labels are stored, not matching quotes.
use super::*;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Expected {
    paper: String,
    role: Role,
}

#[derive(Serialize, Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Role {
    Support,
    Counter,
    Condition,
}

#[cfg(test)]
#[test]
fn a_counterexample_below_the_cutoff_is_not_scored_as_found() {
    let included = (1..=7)
        .map(|n| {
            let source = Source {
                database: "test".into(),
                version: n,
                locator: "1".into(),
                digest: "a".repeat(64),
                level: "abstract".into(),
                text: "Shade reduced heat.".into(),
                page: None,
                blocked: false,
            };
            Paper {
                id: n.to_string(),
                title: format!("Article {n}"),
                urls: vec![],
                zotero_key: None,
                sources: vec![source.clone(), source],
            }
        })
        .collect();
    let scope = Scope {
        study: 1,
        round: 1,
        title: "Fixture".into(),
        revision: "x".into(),
        included,
        blocked: 0,
        dates: BTreeMap::new(),
    };
    let expected = [2, 5, 7].map(|n| Expected {
        paper: format!("paper:{n}"),
        role: if n == 7 { Role::Counter } else { Role::Support },
    });
    let answer = scope.ask("x", "shade", Some(&expected)).unwrap();
    assert_eq!(answer["total"], 7);
    assert_eq!(answer["answers"].as_array().unwrap().len(), 6);
    let result = &answer["recall"];
    assert_eq!(result["first"], 2);
    assert_eq!(
        result["overall"],
        json!({"count":3,"found":[0,1,2],"original":[0,1,2]})
    );
    assert_eq!(
        result["counter"],
        json!({"count":1,"found":[0,0,0],"original":[0,0,0]})
    );
    assert_eq!(result["papers"][2]["rank"], 7);
    assert_eq!(result["papers"][2]["title"], "Article 7");
    assert_eq!(
        scope.ask("x", "night", Some(&expected)).unwrap()["recall"]["first"],
        Value::Null
    );
}

impl Scope {
    pub(super) fn recall(
        &self,
        expected: &[Expected],
        hits: &[(usize, Value)],
    ) -> Result<Value, String> {
        if expected.is_empty() || expected.len() > self.included.len() {
            return Err("请至少标注一篇范围内的论文。".into());
        }
        let eligible: HashMap<_, _> = self
            .included
            .iter()
            .map(|p| (paper_id(p), p.title.as_str()))
            .collect();
        let ranked: HashMap<_, _> = hits
            .iter()
            .enumerate()
            .filter_map(|(i, (_, hit))| Some((hit["paper"].as_str()?, i + 1)))
            .collect();
        let baseline: HashMap<_, _> = self
            .included
            .iter()
            .map(paper_id)
            .filter(|id| ranked.contains_key(id.as_str()))
            .enumerate()
            .map(|(i, id)| (id, i + 1))
            .collect();
        let mut seen = BTreeSet::new();
        let mut rows = Vec::with_capacity(expected.len());
        let mut first: Option<usize> = None;
        for e in expected {
            let title = eligible
                .get(&e.paper)
                .ok_or("标注范围已变化，请刷新后重新标注。")?;
            if !seen.insert(&e.paper) {
                return Err("每篇论文只能标注一次。".into());
            }
            let rank = ranked.get(e.paper.as_str()).copied();
            if let Some(r) = rank {
                first = Some(first.map_or(r, |n| n.min(r)));
            }
            rows.push(json!({"paper":e.paper,"role":e.role,"rank":rank,"title":title}));
        }
        let breakdown = |role: Option<Role>| {
            let targets: Vec<_> = expected
                .iter()
                .filter(|e| role.is_none_or(|r| e.role == r))
                .collect();
            let counts = [1, 3, 6].map(|limit| {
                targets
                    .iter()
                    .filter(|e| ranked.get(e.paper.as_str()).is_some_and(|r| *r <= limit))
                    .count()
            });
            let original = [1, 3, 6].map(|limit| {
                targets
                    .iter()
                    .filter(|e| baseline.get(&e.paper).is_some_and(|r| *r <= limit))
                    .count()
            });
            json!({"count":targets.len(),"found":counts,"original":original})
        };
        Ok(
            json!({"papers":rows,"first":first,"overall":breakdown(None),
                  "support":breakdown(Some(Role::Support)),"counter":breakdown(Some(Role::Counter)),
                  "condition":breakdown(Some(Role::Condition))}),
        )
    }

    pub(in crate::storage::studies::graph) fn save_labels(
        &self,
        c: &Connection,
        p: &str,
        session: i64,
        q: &str,
        expected: &[Expected],
    ) -> Result<(), String> {
        c.execute_batch("CREATE TABLE IF NOT EXISTS desktop_graph_judgments(
          project TEXT NOT NULL, session INTEGER NOT NULL, study INTEGER NOT NULL, round INTEGER NOT NULL,
          revision TEXT NOT NULL, question TEXT NOT NULL, labels TEXT NOT NULL, digest TEXT NOT NULL UNIQUE,
          FOREIGN KEY(project,study) REFERENCES desktop_studies(project,id) ON DELETE CASCADE);
          CREATE INDEX IF NOT EXISTS graph_judgment_scope ON desktop_graph_judgments(project,session,study,round)").map_err(db)?;
        let body = json!(expected).to_string();
        let hash = fingerprint((&self.revision, q, &body))?;
        c.execute("INSERT INTO desktop_graph_judgments(project,session,study,round,revision,question,labels,digest)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(digest) DO NOTHING",
            params![p,session,self.study,self.round,self.revision,q,body,hash]).map_err(db)?;
        Ok(())
    }

    pub(in crate::storage::studies::graph) fn labels(
        &self,
        c: &Connection,
        p: &str,
        session: i64,
    ) -> Result<Value, String> {
        if !exists(c, "desktop_graph_judgments")? {
            return Ok(json!({"current":[],"stale":0}));
        }
        let mut query = c
            .prepare(
                "SELECT rowid,revision,question,labels,digest FROM desktop_graph_judgments
          WHERE project=?1 AND session=?2 AND study=?3 AND round=?4 ORDER BY rowid DESC LIMIT 30",
            )
            .map_err(db)?;
        let mut rows = query
            .query(params![p, session, self.study, self.round])
            .map_err(db)?;
        let mut current = Vec::new();
        let mut stale = 0;
        let keys = CredentialSnapshot::read();
        while let Some(r) = rows.next().map_err(db)? {
            let revision: String = r.get(1).map_err(db)?;
            let question: String = r.get(2).map_err(db)?;
            let labels: String = r.get(3).map_err(db)?;
            let digest: String = r.get(4).map_err(db)?;
            if revision != self.revision
                || keys.contains_key(&question)
                || keys.contains_key(&labels)
                || fingerprint((&revision, &question, &labels))? != digest
            {
                stale += 1;
                continue;
            }
            let id: i64 = r.get(0).map_err(db)?;
            let expected: Vec<Expected> = serde_json::from_str(&labels).map_err(|_| STALE)?;
            current.push(json!({"id":id,"question":question,"expected":expected}));
        }
        Ok(json!({"current":current,"stale":stale}))
    }
}

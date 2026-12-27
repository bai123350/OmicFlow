//! A locked family is the denominator. Never infer p-values from scores or tolerances.
use super::{catalog::db, records, ChatStore, ProjectStore};
use crate::storage::studies;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use tauri::State;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Test {
    id: String,
    hypothesis: String,
    method: String,
    unit: String,
    assumptions: String,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Procedure {
    Bh,
    Holm,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Family {
    name: String,
    procedure: Procedure,
    alpha: f64,
    dependence: String,
    tests: Vec<Test>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Evidence {
    id: String,
    p: String,
    source: String,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    Read,
    Lock {
        study: i64,
        family: Family,
    },
    Evaluate {
        study: i64,
        digest: String,
        evidence: Vec<Evidence>,
        confirmed: bool,
    },
}

fn valid(text: &str) -> bool {
    !text.is_empty()
        && text.trim() == text
        && text.chars().count() <= 256
        && !text.chars().any(char::is_control)
}

fn validate(f: &Family) -> Result<(), String> {
    let mut ids = BTreeSet::new();
    if !valid(&f.name)
        || !valid(&f.dependence)
        || !f.alpha.is_finite()
        || f.alpha <= 0.
        || f.alpha >= 1.
        || !(2..=100).contains(&f.tests.len())
        || f.tests.iter().any(|t| {
            !ids.insert(&t.id)
                || [&t.id, &t.hypothesis, &t.method, &t.unit, &t.assumptions]
                    .iter()
                    .any(|s| !valid(s))
        })
    {
        return Err(
            "请预先声明 2 至 100 项检验，编号唯一、各字段完整，错误率目标在 0 与 1 之间。".into(),
        );
    }
    Ok(())
}

fn adjust(procedure: Procedure, raw: &[f64]) -> Vec<f64> {
    let mut order = (0..raw.len()).collect::<Vec<_>>();
    order.sort_by(|&a, &b| raw[a].total_cmp(&raw[b]));
    let mut out = vec![0.; raw.len()];
    let m = raw.len() as f64;
    match procedure {
        Procedure::Bh => {
            let mut next = 1f64;
            for (rank, &i) in order.iter().enumerate().rev() {
                next = next.min(raw[i] * m / (rank + 1) as f64);
                out[i] = next;
            }
        }
        Procedure::Holm => {
            let mut previous = 0f64;
            for (rank, &i) in order.iter().enumerate() {
                previous = previous.max(raw[i] * (m - rank as f64)).min(1.);
                out[i] = previous;
            }
        }
    }
    out
}

fn evaluate(f: &Family, evidence: &[Evidence], confirmed: bool) -> Result<Value, String> {
    let mut ids = BTreeSet::new();
    let mut values = Vec::new();
    for item in evidence {
        if !ids.insert(&item.id) || !f.tests.iter().any(|test| test.id == item.id) {
            return Err("原始 p 值含重复或未登记的检验编号。".into());
        }
        if item.p.is_empty() {
            continue;
        }
        let p = item
            .p
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && (0.0..=1.0).contains(v))
            .ok_or("原始 p 值须在 0 到 1 之间。")?;
        let mantissa = item.p.split(['e', 'E']).next().unwrap_or_default();
        if !valid(&item.p)
            || (p == 0. && mantissa.contains(['1', '2', '3', '4', '5', '6', '7', '8', '9']))
            || !valid(&item.source)
        {
            return Err("请提供有效数值与每项检验的原始出处，过小的值不能按 0 处理。".into());
        }
        values.push((item, p));
    }
    let missing = f
        .tests
        .iter()
        .filter(|t| !values.iter().any(|(v, _)| v.id == t.id))
        .map(|t| &t.id)
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        return Ok(json!({"missing":missing,"total":f.tests.len()}));
    }
    if !confirmed {
        return Err("请先复核检验方法、适用条件和原始 p 值的出处。".into());
    }
    let adjusted = adjust(
        f.procedure,
        &values.iter().map(|(_, p)| *p).collect::<Vec<_>>(),
    );
    let rows = values
        .iter()
        .zip(adjusted)
        .map(|((item, _), p)| {
            json!({
                "id":item.id,"p":item.p,"source":item.source,"adjusted":p,"meets":p<=f.alpha
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({"rows":rows}))
}

const CHANGED: &str = "课题或检验组已更改，或该组已完成校正。请刷新后复核。";

fn execute(c: &Connection, project: &str, session: i64, request: Request) -> Result<Value, String> {
    records::check_active(c, session)?;
    c.execute_batch("CREATE TABLE IF NOT EXISTS desktop_testing_families(
        project TEXT NOT NULL, session INTEGER NOT NULL REFERENCES desktop_chat_sessions(id) ON DELETE CASCADE,
        study INTEGER NOT NULL, name TEXT NOT NULL, digest TEXT NOT NULL, plan TEXT NOT NULL,
        locked TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, result TEXT, evaluated TEXT,
        PRIMARY KEY(project,session,study,name), UNIQUE(project,session,study,digest),
        FOREIGN KEY(project,study) REFERENCES desktop_studies(project,id) ON DELETE CASCADE
    );").map_err(db)?;
    let Some(current) = studies::selected(c, project, session, false)? else {
        return if matches!(request, Request::Read) {
            Ok(json!({"study":null,"families":[]}))
        } else {
            Err(CHANGED.into())
        };
    };
    match request {
        Request::Read => {}
        Request::Lock { study, family } => {
            if current != study {
                return Err(CHANGED.into());
            }
            validate(&family)?;
            let plan = json!(family).to_string();
            let digest = format!("{:x}", Sha256::digest(plan.as_bytes()));
            if c.execute("INSERT OR IGNORE INTO desktop_testing_families(project,session,study,name,digest,plan)
                VALUES(?1,?2,?3,?4,?5,?6)",params![project,session,study,family.name,digest,plan]).map_err(db)?!=1{
                return Err("该课题下的同名检验组已锁定，不能覆盖。".into());
            }
        }
        Request::Evaluate {
            study,
            digest,
            evidence,
            confirmed,
        } => {
            if current != study {
                return Err(CHANGED.into());
            }
            let plan: String = c
                .query_row(
                    "SELECT plan FROM desktop_testing_families
                WHERE project=?1 AND session=?2 AND study=?3 AND digest=?4 AND result IS NULL",
                    params![project, session, study, digest],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db)?
                .ok_or(CHANGED)?;
            if format!("{:x}", Sha256::digest(plan.as_bytes())) != digest {
                return Err(CHANGED.into());
            }
            let family: Family = serde_json::from_str(&plan).map_err(|_| CHANGED)?;
            validate(&family)?;
            let result = evaluate(&family, &evidence, confirmed)?;
            if result.get("missing").is_some() {
                return Ok(result);
            }
            if c.execute(
                "UPDATE desktop_testing_families SET result=?5,evaluated=CURRENT_TIMESTAMP
                WHERE project=?1 AND session=?2 AND study=?3 AND digest=?4 AND result IS NULL",
                params![project, session, study, digest, result.to_string()],
            )
            .map_err(db)?
                != 1
            {
                return Err(CHANGED.into());
            }
        }
    }
    let mut stmt = c
        .prepare(
            "SELECT digest,plan,locked,result,evaluated FROM desktop_testing_families
        WHERE project=?1 AND session=?2 AND study=?3 ORDER BY rowid DESC",
        )
        .map_err(db)?;
    let mut rows = stmt.query(params![project, session, current]).map_err(db)?;
    let mut families = Vec::new();
    while let Some(row) = rows.next().map_err(db)? {
        let digest: String = row.get(0).map_err(db)?;
        let plan: String = row.get(1).map_err(db)?;
        if format!("{:x}", Sha256::digest(plan.as_bytes())) != digest {
            return Err(CHANGED.into());
        }
        let result: Option<String> = row.get(3).map_err(db)?;
        families.push(json!({
            "digest":digest,"plan":serde_json::from_str::<Family>(&plan).map_err(|_|CHANGED)?,
            "locked":row.get::<_,String>(2).map_err(db)?,
            "result":result.map(|s|serde_json::from_str::<Value>(&s)).transpose().map_err(|_|CHANGED)?,
            "evaluated":row.get::<_,Option<String>>(4).map_err(db)?
        }));
    }
    Ok(json!({"study":current,"families":families}))
}

#[tauri::command]
pub(crate) async fn research_multiplicity(
    project_path: String,
    session_id: i64,
    request: Request,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Value, String> {
    projects.registered_name(project_path.clone()).await?;
    let _guard = store.session_gate.read().await;
    store
        .run(move |mut c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            let result = execute(&tx, &project_path, session_id, request)?;
            tx.commit().map_err(db)?;
            Ok(result)
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    fn family() -> Family {
        Family {
            name: "Main".into(),
            procedure: Procedure::Bh,
            alpha: 0.05,
            dependence: "independent".into(),
            tests: ["A", "B", "C"]
                .map(|id| Test {
                    id: id.into(),
                    hypothesis: format!("H{id}"),
                    method: "Welch".into(),
                    unit: "station".into(),
                    assumptions: "independent".into(),
                })
                .into(),
        }
    }
    fn evidence() -> Vec<Evidence> {
        [("B", "0.04"), ("A", "0.01"), ("C", "0.90")]
            .map(|(id, p)| Evidence {
                id: id.into(),
                p: p.into(),
                source: "Table 1".into(),
            })
            .into()
    }
    #[test]
    fn bh_holm_ties_and_missing() {
        let r = evaluate(&family(), &evidence(), true).unwrap();
        assert_eq!(r["rows"][0]["adjusted"], 0.06);
        assert_eq!(r["rows"][1]["adjusted"], 0.03);
        assert_eq!(r["rows"][2]["adjusted"], 0.9);
        assert_eq!(
            r["rows"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| r["meets"] == true)
                .count(),
            1
        );
        assert_eq!(
            evaluate(&family(), &evidence()[..2], true).unwrap(),
            json!({"missing":["C"],"total":3})
        );
        assert_eq!(
            adjust(Procedure::Holm, &[0.9, 0.01, 0.04]),
            vec![0.9, 0.03, 0.08]
        );
        assert_eq!(
            adjust(Procedure::Bh, &[0.5, 0.2, 0.2]),
            vec![0.5, 0.2 * 3. / 2., 0.2 * 3. / 2.]
        );
    }
    #[test]
    fn invalid_inputs_never_reduce_denominator() {
        for p in ["NaN", "-1", "1.1", "1e-900", "inf"] {
            let mut e = evidence();
            e[0].p = p.into();
            assert!(evaluate(&family(), &e, true).is_err());
        }
        let mut e = evidence();
        e[0].id = "A".into();
        assert!(evaluate(&family(), &e, true).is_err());
        e[0].id = "D".into();
        assert!(evaluate(&family(), &e, true).is_err());
        assert!(evaluate(&family(), &evidence(), false).is_err());
        let mut f = family();
        f.tests[1].id = "A".into();
        assert!(validate(&f).is_err());
    }
    #[test]
    fn lock_once_in_active_study() {
        let c = crate::storage::test_connection();
        c.execute_batch("INSERT INTO desktop_studies(project,title) VALUES('P','Trial');
          INSERT INTO desktop_study_selection(project,session,study) VALUES('P',1,last_insert_rowid());").unwrap();
        let study = studies::selected(&c, "P", 1, false).unwrap().unwrap();
        let lock = || Request::Lock {
            study,
            family: family(),
        };
        let view = execute(&c, "P", 1, lock()).unwrap();
        assert!(execute(&c, "P", 1, lock()).is_err());
        assert!(execute(&c, "P", 2, Request::Read).is_err());
        assert_eq!(
            execute(&c, "X", 1, Request::Read).unwrap()["families"],
            json!([])
        );
        let submit = || Request::Evaluate {
            study,
            digest: view["families"][0]["digest"].as_str().unwrap().into(),
            evidence: evidence(),
            confirmed: true,
        };
        assert!(execute(&c, "P", 1, submit()).unwrap()["families"][0]["result"]["rows"].is_array());
        assert!(execute(&c, "P", 1, submit()).is_err());
    }
}

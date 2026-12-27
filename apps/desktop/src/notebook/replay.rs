//! Reproduction has its own process and no write path to the saved notebook.
use super::*;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[derive(Default)]
pub(super) struct Reviews(Mutex<HashMap<Key, (Instant, String, String)>>);
impl Reviews {
    pub(super) fn preview(&self, key: &Key, mut plan: Value) -> Result<Value, String> {
        let mut tickets = self.0.lock().map_err(|_| BUSY)?;
        tickets.retain(|_, v| v.0.elapsed().as_secs() < 600);
        if tickets.len() >= 32 && !tickets.contains_key(key) {
            return Err(BUSY.into());
        }
        let token = Uuid::new_v4().to_string();
        tickets.insert(
            key.clone(),
            (Instant::now(), token.clone(), plan["digest"].to_string()),
        );
        plan["approval"] = json!(token);
        Ok(plan)
    }
    pub(super) fn consume(&self, key: &Key, plan: &Value, approval: &str) -> Result<(), String> {
        let Some((time, token, digest)) = self.0.lock().map_err(|_| BUSY)?.remove(key) else {
            return Err(STALE.into());
        };
        if time.elapsed().as_secs() >= 600
            || token != approval
            || digest != plan["digest"].to_string()
        {
            return Err(STALE.into());
        }
        Ok(())
    }
}

pub(super) fn plan(scope: &Key, record: &Record, tolerance: f64) -> Result<Value, String> {
    if !(0.0..=1e6).contains(&tolerance) {
        return Err("请提供 0 至 1000000 的有限绝对容差。".into());
    }
    let b = &record.book;
    let order: Vec<_> = b
        .cells
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.code.trim().is_empty())
        .map(|(n, _)| n + 1)
        .collect();
    if order.is_empty() {
        return Err("笔记没有可复核的单元。".into());
    }
    let bytes = serde_json::to_vec(&(
        &scope.project,
        scope.session,
        scope.language.name(),
        record,
        tolerance,
    ))
    .map_err(|e| e.to_string())?;
    let digest = format!("{:x}", Sha256::digest(bytes));
    Ok(
        json!({"digest":digest,"order":order,"seconds":order.len()*60,"host":b.host,"workdir":b.workdir,"revision":record.revision,
 "language":scope.language.name(),"tolerance":tolerance,"dependencies":dependencies::graph(scope.language,&b.cells)}),
    )
}

fn same_table(a: &str, b: &str, tol: f64) -> bool {
    if a == b {
        return true;
    }
    let mut left = a.lines();
    let mut right = b.lines();
    loop {
        let (x, y) = match (left.next(), right.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) => (x, y),
            _ => return false,
        };
        if x == y {
            continue;
        }
        // Retain empty fields, cell boundaries, labels and column counts.
        let sep = if x.contains('\t') {
            '\t'
        } else if x.contains(',') {
            ','
        } else {
            ' '
        };
        let mut other = y.split(sep);
        for token in x.split(sep) {
            let Some(t) = other.next() else { return false };
            if token == t {
                continue;
            }
            let (Ok(u), Ok(v)) = (token.trim().parse::<f64>(), t.trim().parse::<f64>()) else {
                return false;
            };
            if !u.is_finite() || !v.is_finite() || (u - v).abs() > tol {
                return false;
            }
        }
        if other.next().is_some() {
            return false;
        }
    }
}
fn compare(cell: &Cell, frame: kernel::Frame, tol: f64) -> Value {
    if !frame.ok {
        let error = if frame.text.contains("NameError:") {
            "NameError"
        } else if frame.text.contains("not found") {
            "missing"
        } else {
            "execution"
        };
        return json!({"state":"failed","error":error});
    }
    let Some(old) = cell.output.as_ref().filter(|o| o.ok && !cell.stale) else {
        return json!({"state":"unknown"});
    };
    let text = same_table(&old.text, &frame.text, tol);
    let image = old.image == frame.image;
    json!({"state":if !text{"different"}else if !image{"review"}else{"matched"},"text":text,"image":image})
}
pub(super) async fn run(
    book: &Book,
    language: Language,
    tolerance: f64,
    keys: &models::CredentialSnapshot,
    scope: Option<(&ChatStore, &Key, &Dispatcher)>,
) -> Result<Value, String> {
    let mut process = kernel::Process::start(book, language)?;
    let mut rows = Vec::new();
    let mut blocked = false;
    for (i, cell) in book.cells.iter().enumerate() {
        if cell.code.trim().is_empty() {
            continue;
        }
        let mut result = if blocked {
            json!({"state":"blocked"})
        } else {
            if let Some((store, key, routes)) = scope {
                project_permissions::ensure(store, Some(&key.project), Capability::PowerShell)
                    .await?;
                book.target(routes)?;
            }
            match process.cell(&cell.code).await {
                Ok(f) if keys.contains_key(&f.text) || keys.contains_key(&f.variables) => {
                    return Err(SENSITIVE.into())
                }
                Ok(f) => compare(cell, f, tolerance),
                Err(_) => json!({"state":"uncertain"}),
            }
        };
        blocked |= matches!(result["state"].as_str(), Some("failed" | "uncertain"));
        result["number"] = json!(i + 1);
        rows.push(result);
    }
    Ok(json!({"rows":rows}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compare_only_aligned_finite_numbers() {
        assert!(same_table("x,y\n1,3.1", "x,y\n1,3.11", 0.02));
        for changed in [
            "x,y\n1,3.2",
            "y,x\n1,3.1",
            "x,y\n1,NaN",
            "x,y\n1,3.1,",
            "x,y\n1,3.1\n2,0",
        ] {
            assert!(!same_table("x,y\n1,3.1", changed, 0.02))
        }
    }
    #[test]
    fn approval_is_one_time_and_covers_tolerance_and_code() {
        let approvals = Reviews::default();
        let key = Key {
            project: "A".into(),
            session: 1,
            language: Language::Python,
        };
        let mut record = Record {
            revision: 1,
            book: Book {
                host: "lab".into(),
                workdir: "/work".into(),
                cells: vec![Cell {
                    id: "one".into(),
                    code: "x".into(),
                    stale: false,
                    output: None,
                }],
            },
        };
        let first = plan(&key, &record, 0.).unwrap();
        let issue = || {
            approvals.preview(&key, first.clone()).unwrap()["approval"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let token = issue();
        approvals.consume(&key, &first, &token).unwrap();
        assert!(approvals.consume(&key, &first, &token).is_err());
        assert!(approvals
            .consume(&key, &plan(&key, &record, 0.1).unwrap(), &issue())
            .is_err());
        record.book.cells[0].code = "y".into();
        assert!(approvals
            .consume(&key, &plan(&key, &record, 0.).unwrap(), &issue())
            .is_err());
    }
}

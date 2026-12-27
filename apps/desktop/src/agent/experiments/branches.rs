//! A comparison is two independent reservations against one frozen baseline.
//! All launches go through the same durable dispatch queue as ordinary runs.
use super::*;
use crate::storage::studies;
use catalog::db;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

mod selection;
use selection::{Limit, Rate};
#[cfg(test)]
mod tests;
pub(crate) mod tree;

type Settings = BTreeMap<String, String>;
const CHANGED: &str = "课题、配方或基线已变化，请重新预览。";

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Plan {
    id: String,
    study: i64,
    baseline: String,
    metric: String,
    minimize: bool,
    threshold: f64,
    seconds: u32,
    variants: [Settings; 2],
    // Preserve the exact serialized plan used by pre-constraint approvals.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    limits: Vec<Limit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rate: Option<Rate>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    Read,
    Compare {
        plan: Box<Plan>,
        approval: Option<String>,
    },
}

fn initialize(c: &Connection) -> Result<(), String> {
    records::initialize(c)?;
    c.execute_batch("CREATE TABLE IF NOT EXISTS desktop_branch_plans(
        id TEXT PRIMARY KEY, project TEXT NOT NULL, session INTEGER NOT NULL, study INTEGER NOT NULL,
        baseline TEXT NOT NULL REFERENCES desktop_experiment_runs(run_id) ON DELETE CASCADE,
        plan TEXT NOT NULL, approval TEXT NOT NULL, left_run TEXT NOT NULL, right_run TEXT NOT NULL,
        created TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
        FOREIGN KEY(project,study) REFERENCES desktop_studies(project,id) ON DELETE CASCADE);
        CREATE INDEX IF NOT EXISTS desktop_branches_scope ON desktop_branch_plans(project,session,study);").map_err(db)
}

fn digest(value: impl Serialize) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&value).expect("serializable plan"))
    )
}

fn suggest(base: &Run) -> Vec<Settings> {
    base.recipe
        .parameters
        .iter()
        .flat_map(|(k, values)| {
            values.iter().filter_map(move |v| {
                if base.params.get(k) == Some(v) {
                    return None;
                }
                let mut variant = base.params.clone();
                variant.insert(k.clone(), v.clone());
                Some(variant)
            })
        })
        .take(2)
        .collect()
}

fn checked(
    c: &Connection,
    project: &str,
    session: i64,
    study: i64,
    id: &str,
) -> Result<Run, String> {
    records::check_id(id)?;
    let mut r = records::lookup(c, project, session, id)?.ok_or(CHANGED)?;
    if r.run_id != id
        || r.project != project
        || r.session_id != session
        || !c
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM desktop_study_versions
        WHERE project=?1 AND session=?2 AND study=?3 AND kind='analysis' AND origin=?4)",
                params![project, session, study, id],
                |r| r.get::<_, bool>(0),
            )
            .map_err(db)?
    {
        return Err(CHANGED.into());
    }
    r.recipe.validate()?;
    r.recipe
        .check_selection(&r.input, &r.params, r.timeout_seconds)?;
    if let Some(receipt) = r.receipt.take() {
        r.receipt = Some(transport::validated_receipt(&r, receipt)?);
    }
    if crate::models::contains_provider_key(&json!(r).to_string()) {
        return Err("运行含受保护的凭据。".into());
    }
    Ok(r)
}

fn eligible(c: &Connection, base: &Run, study: i64, ids: &[&str]) -> Result<bool, String> {
    Ok(eligibility(c, base, study, ids)?.into_iter().all(|ok| ok))
}

fn eligibility(c: &Connection, base: &Run, study: i64, ids: &[&str]) -> Result<Vec<bool>, String> {
    let mut query = c
        .prepare(
            "SELECT id FROM desktop_study_versions WHERE project=?1 AND session=?2
        AND study=?3 AND kind='analysis' AND origin=?4 ORDER BY id DESC LIMIT 1",
        )
        .map_err(db)?;
    let mut candidates = vec![];
    for id in std::iter::once(base.run_id.as_str()).chain(ids.iter().copied()) {
        let version = query
            .query_row(params![base.project, base.session_id, study, id], |r| {
                r.get(0)
            })
            .map_err(db)?;
        candidates.push((study, version, None));
    }
    studies::citable(c, &base.project, &candidates)
}

fn metric(r: &Run, name: &str) -> Option<f64> {
    let receipt = r.receipt.as_ref()?;
    if receipt["status"] != "succeeded" {
        return None;
    }
    receipt["metrics"][name].as_f64().filter(|v| v.is_finite())
}

fn child(base: &Run, p: &Plan, settings: &Settings, id: String) -> Result<Run, String> {
    if &base.params == settings {
        return Err("分支的参数必须与基线不同。".into());
    }
    base.recipe
        .check_selection(&base.input, settings, p.seconds)?;
    let sha = records::baseline_input(base, &base.recipe, &base.input, settings)?;
    let r = Run {
        run_id: id,
        params: settings.clone(),
        timeout_seconds: p.seconds,
        question: Some(format!("探索分支 · {}", p.id)),
        baseline_id: Some(base.run_id.clone()),
        expected_input_sha256: Some(sha),
        receipt: None,
        replication_id: None,
        ..base.clone()
    };
    crate::servers::ssh::validate_helper(&r.helper)?;
    transport::command(&r.recipe.host, &r.helper, "start", &run_packet(&r)?)?;
    Ok(r)
}

fn direction(value: f64, initial: f64, minimize: bool) -> &'static str {
    if (value < initial) == minimize {
        "better"
    } else {
        "worse"
    }
}

fn outcome(
    c: &Connection,
    base: &Run,
    p: &Plan,
    settings: &Settings,
    id: &str,
) -> Result<Value, String> {
    let mut r = checked(c, &base.project, base.session_id, p.study, id)?;
    let score = p.score(&r);
    let failed_limits: Vec<_> = p.limits.iter().filter(|limit| !limit.met(&r)).collect();
    let receipt = r.receipt.take().unwrap_or(Value::Null);
    if child(base, p, settings, id.to_owned())? != r {
        return Err(CHANGED.into());
    }
    let state = receipt["status"].as_str().unwrap_or("queued");
    let initial = p.score(base).ok_or(CHANGED)?;
    let delta = score.map(|s| s - initial).filter(|d| d.is_finite());
    let verdict = match score {
        Some(v) if within_tolerance(v, initial, p.threshold) => "within",
        Some(v) => direction(v, initial, p.minimize),
        None if state == "succeeded" => "missing",
        None => state,
    };
    let mut result = json!({"id":id,"state":state,"score":score,"delta":delta,"verdict":verdict,
        "metrics":receipt["metrics"],"error":receipt["error"],"params":settings});
    if state == "succeeded" && !p.limits.is_empty() {
        result["violations"] = json!(failed_limits);
    }
    Ok(result)
}

struct Group {
    base: Run,
    plan: Plan,
    ids: [String; 2],
    created: String,
}
impl Group {
    fn load(
        c: &Connection,
        project: &str,
        session: i64,
        study: i64,
        id: &str,
    ) -> Result<Self, String> {
        let (body, stamp, ids, created, baseline): (String, String, _, String, String) = c
            .query_row(
                "SELECT plan,approval,left_run,right_run,created,baseline FROM desktop_branch_plans
             WHERE project=?1 AND session=?2 AND study=?3 AND id=?4",
                params![project, session, study, id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        [r.get(2)?, r.get(3)?],
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .map_err(db)?;
        let plan: Plan = serde_json::from_str(&body).map_err(|_| CHANGED)?;
        let base = checked(c, project, session, study, &baseline)?;
        if plan.id != id
            || plan.study != study
            || plan.baseline != baseline
            || plan.validate_selection(&base).is_err()
            || digest((&plan, &base)) != stamp
        {
            return Err(CHANGED.into());
        }
        Ok(Self {
            base,
            plan,
            ids,
            created,
        })
    }
    fn results(&self, c: &Connection) -> Result<Vec<Value>, String> {
        self.plan
            .variants
            .iter()
            .zip(&self.ids)
            .map(|(s, id)| outcome(c, &self.base, &self.plan, s, id))
            .collect()
    }
    // Keep the read-only comparison separate from the immutable decision
    // history. A later notice must not rewrite an earlier tree node's digest.
    fn comparison(&self, c: &Connection, results: &[Value]) -> Result<Value, String> {
        let ids = results
            .iter()
            .map(|r| r["id"].as_str().ok_or(CHANGED))
            .collect::<Result<Vec<_>, _>>()?;
        let allowed = eligibility(c, &self.base, self.plan.study, &ids)?;
        let receipt = self.base.receipt.as_ref().ok_or(CHANGED)?;
        Ok(json!({"baseline":receipt["metrics"],"allowed":allowed,
            "locked":receipt["environment"]["sha256"].is_string()}))
    }
    fn view(&self, c: &Connection) -> Result<Value, String> {
        let results = self.results(c)?;
        Ok(
            json!({"plan":self.plan,"created":self.created,"base":self.plan.score(&self.base),
            "comparison":self.comparison(c,&results)?,
            "params":self.base.params,"name":self.base.recipe.name,"results":results}),
        )
    }
}

fn read(c: &Connection, project: &str, session: i64, study: i64) -> Result<Value, String> {
    let mut q = c
        .prepare(
            "SELECT DISTINCT origin FROM desktop_study_versions WHERE
        project=?1 AND session=?2 AND study=?3 AND kind='analysis' ORDER BY id DESC",
        )
        .map_err(db)?;
    let mut bases = vec![];
    for item in q
        .query_map(params![project, session, study], |r| r.get::<_, String>(0))
        .map_err(db)?
    {
        let Ok(r) = checked(c, project, session, study, &item.map_err(db)?) else {
            continue;
        };
        let Some(receipt) = r.receipt.as_ref().filter(|r| r["status"] == "succeeded") else {
            continue;
        };
        let variants = suggest(&r);
        if variants.len() < 2
            || receipt["metrics"].as_object().is_none_or(|v| v.is_empty())
            || !catalog::lookup(c, project, &r.recipe.name).is_ok_and(|x| x == r.recipe)
        {
            continue;
        }
        bases.push(
            json!({"id":r.run_id,"name":r.recipe.name,"host":r.recipe.host,"input":r.input,
            "metrics":receipt["metrics"],"params":r.params,"choices":r.recipe.parameters,
            "max":r.recipe.max_seconds,"seconds":r.timeout_seconds,"variants":variants}),
        );
    }
    let mut q=c.prepare("SELECT id FROM desktop_branch_plans WHERE project=?1 AND session=?2 AND study=?3 ORDER BY rowid DESC").map_err(db)?;
    let mut groups = vec![];
    for id in q
        .query_map(params![project, session, study], |r| r.get::<_, String>(0))
        .map_err(db)?
    {
        let id = id.map_err(db)?;
        groups.push(
            Group::load(c, project, session, study, &id)
                .and_then(|g| g.view(c))
                .unwrap_or_else(|_| json!({"id":id,"unavailable":true})),
        );
    }
    Ok(json!({"study":study,"baselines":bases,"groups":groups}))
}

fn execute(
    c: &Connection,
    project: &str,
    session: i64,
    request: Request,
    path: Option<&str>,
) -> Result<Value, String> {
    records::check_active(c, session)?;
    initialize(c)?;
    let Some(study) = studies::selected(c, project, session, false)? else {
        return if matches!(request, Request::Read) {
            Ok(json!({"study":null,"baselines":[],"groups":[]}))
        } else {
            Err(CHANGED.into())
        };
    };
    let Request::Compare { plan, approval } = request else {
        return read(c, project, session, study);
    };
    let p = *plan;
    records::check_id(&p.id)?;
    if p.study != study
        || p.variants[0] == p.variants[1]
        || !p.threshold.is_finite()
        || p.threshold < 0.
    {
        return Err("请核对课题、差异阈值与两组不同的分支参数。".into());
    }
    let base = checked(c, project, session, study, &p.baseline)?;
    if catalog::lookup(c, project, &base.recipe.name)? != base.recipe
        || path != Some(base.helper.as_str())
    {
        return Err(CHANGED.into());
    }
    if !eligible(c, &base, study, &[])? {
        return Err("基线关联的证据已变更，请先复核。".into());
    }
    let score = p.validate_selection(&base)?;
    let [a, b] = p
        .variants
        .each_ref()
        .map(|s| child(&base, &p, s, uuid::Uuid::new_v4().to_string()));
    let (a, b) = (a?, b?);
    let stamp = digest((&p, &base));
    let Some(approval) = approval else {
        return Ok(
            json!({"preview":{"plan":p,"approval":stamp,"score":score,"host":base.recipe.host,
            "script":base.recipe.script,"sha":base.recipe.script_sha256,"input":base.input,"input_sha":a.expected_input_sha256,
            "locked":base.recipe.environment_lock.is_some(),"budget":2*p.seconds}}),
        );
    };
    if approval != stamp {
        return Err(CHANGED.into());
    }
    let old: Option<String> = c
        .query_row(
            "SELECT approval FROM desktop_branch_plans WHERE id=?1",
            [&p.id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db)?;
    if let Some(old) = old {
        if old != stamp {
            return Err(CHANGED.into());
        }
    } else {
        c.execute("INSERT INTO desktop_branch_plans(id,project,session,study,baseline,plan,approval,left_run,right_run)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",params![p.id,project,session,study,p.baseline,json!(p).to_string(),stamp,a.run_id,b.run_id]).map_err(db)?;
        for run in [a, b] {
            records::insert(c, &run)?;
        }
    }
    read(c, project, session, study)
}

#[tauri::command]
pub(crate) async fn research_branches(
    project_path: String,
    session_id: i64,
    request: Request,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
    routes: State<'_, Dispatcher>,
) -> Result<Value, String> {
    projects.registered_name(project_path.clone()).await?;
    let _guard = store.session_gate.read().await;
    let path = match &request {
        Request::Compare { plan, .. } => {
            let r = records::get(&store, &project_path, session_id, &plan.baseline).await?;
            Some(helper(&routes, &r.recipe.host)?)
        }
        Request::Read => None,
    };
    store
        .run(move |mut c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            let reply = execute(&tx, &project_path, session_id, request, path.as_deref())?;
            tx.commit().map_err(db)?;
            Ok(reply)
        })
        .await
}

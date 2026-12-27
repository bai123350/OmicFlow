//! One opt-in continuation per approved comparison. Every decision and launch
//! is serialized by the same immediate SQLite transaction, including on restart.
use super::*;
use tauri::Manager;

#[cfg(test)]
mod tests;

#[derive(Serialize, Deserialize)]
struct Node {
    id: String,
    parent: String,
    params: Settings,
    // Bind the decision to the results available at that step.
    evidence: String,
}

#[derive(Serialize, Deserialize)]
struct Tree {
    limit: usize,
    nodes: Vec<Node>,
    state: String,
    revision: u32,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    Read,
    Enable { limit: usize },
    Pause,
    Resume,
}

#[derive(Deserialize)]
pub(crate) struct Command {
    id: String,
    study: i64,
    revision: Option<String>,
    #[serde(flatten)]
    action: Action,
}

fn ensure(c: &Connection) -> Result<(), String> {
    initialize(c)?;
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS desktop_experiment_trees(
        id TEXT PRIMARY KEY REFERENCES desktop_branch_plans(id) ON DELETE CASCADE,
        body TEXT NOT NULL, hash TEXT NOT NULL, active INTEGER NOT NULL)",
    )
    .map_err(db)
}

fn load(c: &Connection, g: &Group) -> Result<Option<Tree>, String> {
    let row: Option<(String, String)> = c
        .query_row(
            "SELECT body,hash FROM desktop_experiment_trees WHERE id=?1",
            [&g.plan.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db)?;
    let Some((body, hash)) = row else {
        return Ok(None);
    };
    if digest((&g.plan, &g.ids, &body)) != hash {
        return Err(CHANGED.into());
    }
    serde_json::from_str(&body)
        .map(Some)
        .map_err(|_| CHANGED.into())
}

// Older decisions hashed the entire displayed result, including the verdict
// computed from rounded endpoints. Only that field may differ on replay.
fn legacy_digest(g: &Group, prior: &[Value]) -> Result<String, String> {
    let initial = g.plan.score(&g.base).ok_or(CHANGED)?;
    let mut previous = prior.to_vec();
    for item in &mut previous {
        if let Some(v) = item["score"].as_f64() {
            item["verdict"] = json!(if v > initial + g.plan.threshold
                || v < initial - g.plan.threshold
            {
                direction(v, initial, g.plan.minimize)
            } else {
                "within"
            });
        }
    }
    Ok(digest(previous))
}

impl Tree {
    fn new(limit: usize) -> Result<Self, String> {
        if !(1..=12).contains(&limit) {
            return Err("追加预算限 1–12 次。".into());
        }
        Ok(Self {
            limit,
            nodes: vec![],
            state: "waiting".into(),
            revision: 0,
        })
    }
    fn save(&mut self, c: &Connection, g: &Group) -> Result<(), String> {
        self.revision += 1;
        let body = json!(self).to_string();
        let hash = digest((&g.plan, &g.ids, &body));
        c.execute(
            "INSERT INTO desktop_experiment_trees(id,body,hash,active) VALUES(?1,?2,?3,?4)
            ON CONFLICT(id) DO UPDATE SET body=?2,hash=?3,active=?4",
            params![g.plan.id, body, hash, self.state == "waiting"],
        )
        .map_err(db)?;
        Ok(())
    }
    fn results(&self, c: &Connection, g: &Group) -> Result<(Vec<Value>, bool), String> {
        let mut prior = g.results(c)?;
        let mut needs_review = false;
        for node in &self.nodes {
            if digest(&prior) != node.evidence {
                if legacy_digest(g, &prior)? != node.evidence {
                    return Err(CHANGED.into());
                }
                needs_review = true;
            }
            prior.push(outcome(c, &g.base, &g.plan, &node.params, &node.id)?);
        }
        // Finite scores of opposite signs can still overflow on subtraction.
        needs_review |= prior
            .iter()
            .any(|v| v["score"].is_number() && v["delta"].is_null());
        Ok((prior, needs_review))
    }
    fn step(&mut self, c: &Connection, g: &Group) -> Result<&'static str, String> {
        if self.state != "waiting" {
            return Ok("paused");
        }
        let (results, needs_review) = self.results(c, g)?;
        if needs_review {
            return Ok("review");
        }
        if results
            .iter()
            .any(|v| matches!(v["state"].as_str(), Some("queued" | "running")))
        {
            return Ok("waiting");
        }
        if self.nodes.len() >= self.limit {
            return Ok("budget");
        }
        // A score participates even when a different branch wins or the
        // comparison concludes that no improvement warrants another run.
        let scores = results.iter().filter(|r| r["score"].is_number());
        if scores.clone().next().is_some() {
            let base = &g.base;
            for id in
                std::iter::once(base.run_id.as_str()).chain(scores.filter_map(|r| r["id"].as_str()))
            {
                super::super::preregistration::exposure::event(
                    c,
                    &base.project,
                    base.session_id,
                    id,
                    "selected",
                )?;
            }
        }
        let mut best = None;
        let mut best_gain = f64::NEG_INFINITY;
        let mut feasible = false;
        let mut stalls = 0;
        for (i, item) in results.iter().enumerate() {
            let qualified = item["score"].as_f64().filter(|_| {
                g.plan.limits.is_empty() || item["violations"].as_array().is_some_and(Vec::is_empty)
            });
            feasible |= qualified.is_some();
            let gain = qualified.filter(|_| item["verdict"] == "better").map(|d| {
                if g.plan.minimize {
                    -d
                } else {
                    d
                }
            });
            if let Some(gain) = gain.filter(|d| *d > best_gain) {
                best = Some(item);
                best_gain = gain;
                stalls = 0;
            } else if i >= 2 {
                stalls += 1;
            }
        }
        let Some(winner) = best else {
            if !feasible && (!g.plan.limits.is_empty() || g.plan.rate.is_some()) {
                return Ok("constraints");
            }
            return Ok("no_gain");
        };
        if stalls >= 2 {
            return Ok("stalled");
        }
        let parent = winner["id"].as_str().ok_or(CHANGED)?.to_owned();
        let settings: Settings =
            serde_json::from_value(winner["params"].clone()).map_err(|_| CHANGED)?;
        let mut seen = std::collections::BTreeSet::from([&g.base.params]);
        seen.extend(&g.plan.variants);
        seen.extend(self.nodes.iter().map(|n| &n.params));
        // Categorical parameters have no intrinsic distance. Visit neighbors
        // in registered order, changing one factor at a time.
        for (key, values) in &g.base.recipe.parameters {
            for value in values {
                let mut next = settings.clone();
                next.insert(key.clone(), value.clone());
                if seen.contains(&next) {
                    continue;
                }
                let id = uuid::Uuid::new_v4().to_string();
                let run = child(&g.base, &g.plan, &next, id.clone())?;
                records::insert(c, &run)?;
                self.nodes.push(Node {
                    id,
                    parent,
                    params: next,
                    evidence: digest(&results),
                });
                return Ok("waiting");
            }
        }
        Ok("exhausted")
    }
}

fn view(c: &Connection, g: &Group) -> Result<Value, String> {
    let mut tree = load(c, g)?;
    let results = match &mut tree {
        Some(t) => {
            let (results, needs_review) = t.results(c, g)?;
            if needs_review {
                t.state = "review".into();
            }
            results
        }
        None => g.results(c)?,
    };
    Ok(
        json!({"revision":digest((&g.plan,&g.ids,&g.base,&tree,&results)),
        "comparison":g.comparison(c,&results)?,
        "plan":g.plan,"tree":tree,"results":results,"params":g.base.params,
        "score":g.plan.score(&g.base),"host":g.base.recipe.host,
        "script":g.base.recipe.script,"options":g.base.recipe.parameters}),
    )
}

fn change(c: &Connection, g: &Group, revision: &str, action: Action) -> Result<Value, String> {
    if view(c, g)?["revision"] != revision {
        return Err(CHANGED.into());
    }
    let mut tree = match (load(c, g)?, action) {
        (None, Action::Enable { limit }) => Tree::new(limit)?,
        (Some(mut t), Action::Pause) if t.state == "waiting" => {
            t.state = "paused".into();
            t
        }
        (Some(mut t), Action::Resume) if t.state == "paused" => {
            t.state = "waiting".into();
            t
        }
        _ => return Err(CHANGED.into()),
    };
    tree.save(c, g)?;
    view(c, g)
}

#[tauri::command]
pub(crate) async fn experiment_tree(
    project_path: String,
    session_id: i64,
    request: Command,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Value, String> {
    projects.registered_name(project_path.clone()).await?;
    let _guard = store.session_gate.read().await;
    store
        .run(move |mut conn| {
            let c = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            ensure(&c)?;
            records::check_active(&c, session_id)?;
            if studies::selected(&c, &project_path, session_id, false)? != Some(request.study) {
                return Err(CHANGED.into());
            }
            let g = Group::load(&c, &project_path, session_id, request.study, &request.id)?;
            let reply = match request.action {
                Action::Read => view(&c, &g)?,
                action => change(&c, &g, request.revision.as_deref().ok_or(CHANGED)?, action)?,
            };
            c.commit().map_err(db)?;
            Ok(reply)
        })
        .await
}

struct Due {
    id: String,
    project: String,
    session: i64,
    study: i64,
}

fn due(c: &Connection) -> Result<Vec<Due>, String> {
    ensure(c)?;
    let mut stmt = c
        .prepare(
            "SELECT p.id,p.project,p.session,p.study FROM desktop_branch_plans p
        JOIN desktop_experiment_trees t USING(id) JOIN desktop_chat_sessions s ON s.id=p.session
        WHERE t.active=1 AND s.snapshot IS NULL",
        )
        .map_err(db)?;
    let items = stmt
        .query_map([], |r| {
            Ok(Due {
                id: r.get(0)?,
                project: r.get(1)?,
                session: r.get(2)?,
                study: r.get(3)?,
            })
        })
        .map_err(db)?;
    items.collect::<Result<_, _>>().map_err(db)
}

fn advance(
    c: &Connection,
    d: &Due,
    route: impl FnOnce(&str) -> Result<String, String>,
) -> Result<(), String> {
    records::check_active(c, d.session)?;
    if studies::selected(c, &d.project, d.session, false)? != Some(d.study) {
        return Ok(());
    }
    let g = Group::load(c, &d.project, d.session, d.study, &d.id)?;
    let mut t = load(c, &g)?.ok_or(CHANGED)?;
    if t.state != "waiting" {
        return Ok(());
    }
    if catalog::lookup(c, &d.project, &g.base.recipe.name).as_ref() != Ok(&g.base.recipe) {
        t.state = "paused".into();
        return t.save(c, &g);
    }
    if !route(&g.base.recipe.host).is_ok_and(|path| path == g.base.helper) {
        t.state = "paused".into();
        return t.save(c, &g);
    }
    let ids = g
        .ids
        .iter()
        .chain(t.nodes.iter().map(|n| &n.id))
        .map(String::as_str)
        .collect::<Vec<_>>();
    if !eligible(c, &g.base, d.study, &ids)? {
        t.state = "review".into();
        return t.save(c, &g);
    }
    let before = t.nodes.len();
    let state = t.step(c, &g)?;
    if state != t.state || t.nodes.len() != before {
        t.state = state.into();
        t.save(c, &g)?;
    }
    Ok(())
}

pub(crate) async fn run_worker(app: tauri::AppHandle, store: ChatStore, projects: ProjectStore) {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(12)).await;
        let Ok(list) = store.run(|c| due(&c)).await else {
            continue;
        };
        for item in list {
            if projects
                .registered_name(item.project.clone())
                .await
                .is_err()
            {
                continue;
            }
            let app = app.clone();
            let _guard = store.session_gate.read().await;
            let _ = store
                .run(move |mut conn| {
                    let tx = conn
                        .transaction_with_behavior(TransactionBehavior::Immediate)
                        .map_err(db)?;
                    advance(&tx, &item, |host| helper(&app.state::<Dispatcher>(), host))?;
                    tx.commit().map_err(db)
                })
                .await;
        }
    }
}

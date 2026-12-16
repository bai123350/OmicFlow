use super::{catalog, dispatch, helper, observe, records, transport, Dispatcher, Recipe, Run};
use crate::{projects::ProjectStore, storage::chat::ChatStore};
use rusqlite::TransactionBehavior;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use tauri::State;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Repetitions {
    pub input: String,
    pub params: BTreeMap<String, String>,
    pub seeds: Vec<String>,
    pub timeout_seconds: u32,
    pub budget_seconds: u32,
}

impl Repetitions {
    fn selections(&self, recipe: &Recipe) -> Result<Vec<BTreeMap<String, String>>, String> {
        recipe.validate()?;
        if !(2..=128).contains(&self.seeds.len())
            || self.params.contains_key("seed")
            || self.seeds.iter().collect::<BTreeSet<_>>().len() != self.seeds.len()
        {
            return Err("复核需至少两个不同的已登记 seed 值，其他参数保持固定。".into());
        }
        if u64::from(self.timeout_seconds) * self.seeds.len() as u64
            > u64::from(self.budget_seconds)
        {
            return Err("各次运行时限之和超过复核总预算。".into());
        }
        self.seeds
            .iter()
            .map(|seed| {
                let mut params = self.params.clone();
                params.insert("seed".into(), seed.clone());
                recipe.check_selection(&self.input, &params, self.timeout_seconds)?;
                Ok(params)
            })
            .collect()
    }
}

pub(super) fn summary(runs: &[Run]) -> String {
    let first = &runs[0];
    let mut lines = vec![format!(
        "{} · {} 次种子复核\n复核组编号：{}\n输入：{}，每次限时 {} 秒，总运行时限 {} 秒",
        first.recipe.name,
        runs.len(),
        first.run_id,
        first.input,
        first.timeout_seconds,
        u64::from(first.timeout_seconds) * runs.len() as u64
    )];
    let mut ranges = BTreeMap::<&str, (usize, f64, f64)>::new();
    for run in runs {
        let receipt = run.receipt.as_ref().unwrap_or(&Value::Null);
        let state = match receipt["status"].as_str() {
            Some("succeeded") => "已完成",
            Some("failed") => "失败",
            Some("timed_out") => "超时",
            Some("running") => "运行中",
            _ => "待回执",
        };
        let mut line = format!("seed {} · {state} · {}", run.params["seed"], run.run_id);
        if receipt["status"] == "succeeded" {
            if let Some((path, hash)) = run.dataset_artifact() {
                line.push_str(&format!(" · 输出数据集 {path} · SHA-256 {hash}"));
            }
            if let Some(metrics) = receipt["metrics"].as_object() {
                for (name, value) in metrics {
                    if let Some(value) = value.as_f64() {
                        line.push_str(&format!(" · {name}={value}"));
                        let range = ranges.entry(name).or_insert((0, value, value));
                        range.0 += 1;
                        range.1 = range.1.min(value);
                        range.2 = range.2.max(value);
                    }
                }
            }
        } else if let Some(error) = receipt["error"].as_str() {
            line.push_str(&format!(" · {error}"));
        }
        lines.push(line);
    }
    for (name, (n, min, max)) in ranges {
        lines.push(format!("{name} 最小–最大：{min}–{max}（n={n}）"));
    }
    lines.join("\n")
}

pub(super) async fn refresh(
    store: &ChatStore,
    project: &str,
    session: i64,
    id: &str,
) -> Result<Vec<Run>, String> {
    records::check_id(id)?;
    let (project, id) = (project.to_owned(), id.to_owned());
    let runs = store
        .run(move |conn| {
            records::initialize(&conn)?;
            records::check_active(&conn, session)?;
            records::group(&conn, &project, session, &id)
        })
        .await?;
    if runs.is_empty() {
        return Err("当前项目和会话中没有这个复核组。".into());
    }
    let mut updated = Vec::with_capacity(runs.len());
    for run in runs {
        updated.push(observe(store, run).await?);
    }
    Ok(updated)
}

#[allow(clippy::too_many_arguments)]
async fn reserve(
    store: &ChatStore,
    project: &str,
    session: i64,
    id: &str,
    recipe: &Recipe,
    repetitions: &Repetitions,
    helper: &str,
    input_hash: &str,
) -> Result<Vec<Run>, String> {
    let selections = repetitions.selections(recipe)?;
    recipe.validate()?;
    if recipe.environment_lock.as_ref().is_some_and(|lock| {
        lock.inputs.get(&repetitions.input).map(String::as_str) != Some(input_hash)
    }) {
        return Err("输入版本与登记环境锁不符，已停止重复运行。".into());
    }
    records::check_id(id)?;
    let project = catalog::project_key(project)?;
    if !transport::digest(input_hash) {
        return Err("未取得可核验的输入 SHA-256。".into());
    }
    crate::servers::ssh::validate_helper(helper)?;
    let (id, recipe, selection, helper, hash) = (
        id.to_owned(),
        recipe.clone(),
        repetitions.clone(),
        helper.to_owned(),
        input_hash.to_owned(),
    );
    store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(catalog::db)?;
            records::initialize(&tx)?;
            records::check_active(&tx, session)?;
            if records::lookup(&tx, &project, session, &id)?.is_some() {
                let runs = records::group(&tx, &project, session, &id)?;
                if runs.len() != selections.len()
                    || !runs.iter().zip(&selections).all(|(run, params)| {
                        run.recipe == recipe
                            && run.input == selection.input
                            && run.params == *params
                            && run.timeout_seconds == selection.timeout_seconds
                    })
                {
                    return Err("该请求编号已绑定其他实验或种子组合。".into());
                }
                return Ok(runs);
            }
            if catalog::lookup(&tx, &project, &recipe.name)? != recipe {
                return Err("实验配方已更新，请重新检查后启动。".into());
            }
            let mut runs = Vec::with_capacity(selections.len());
            for params in selections {
                let run = Run {
                    run_id: if runs.is_empty() {
                        id.clone()
                    } else {
                        uuid::Uuid::new_v4().to_string()
                    },
                    replication_id: Some(id.clone()),
                    project: project.clone(),
                    session_id: session,
                    recipe: recipe.clone(),
                    input: selection.input.clone(),
                    params,
                    timeout_seconds: selection.timeout_seconds,
                    helper: helper.clone(),
                    question: None,
                    baseline_id: None,
                    expected_input_sha256: Some(hash.clone()),
                    receipt: None,
                };
                let mut packet = super::request_packet(
                    &recipe,
                    &run.run_id,
                    &run.input,
                    &run.params,
                    run.timeout_seconds,
                )?;
                packet["spec"]["expected_input_sha256"] = json!(hash);
                transport::command(&recipe.host, &helper, "start", &packet)?;
                records::insert(&tx, &run)?;
                runs.push(run);
            }
            tx.commit().map_err(catalog::db)?;
            Ok(runs)
        })
        .await
}

pub(super) async fn launch(
    store: &ChatStore,
    routes: &Dispatcher,
    project: &str,
    session: i64,
    id: &str,
    expected: &Recipe,
    repetitions: &Repetitions,
) -> Result<Vec<Run>, String> {
    repetitions.selections(expected)?;
    store.verify_session(Some(session)).await?;
    let (remote, hash) = if let Some(prior) = records::find(store, project, session, id).await? {
        (
            prior.helper,
            prior
                .expected_input_sha256
                .ok_or("该请求编号已用于其他实验。")?,
        )
    } else {
        if !catalog::recipes(store, project).await?.contains(expected) {
            return Err("实验配方已更新，请重新检查后启动。".into());
        }
        let remote = helper(routes, &expected.host)?;
        let packet = json!({"root":expected.root,"script":expected.script,"input":expected.inputs[&repetitions.input]});
        let inspected = transport::call(&expected.host, &remote, "inspect", packet).await?;
        if inspected["script_sha256"].as_str() != Some(&expected.script_sha256) {
            return Err("远端脚本与登记版本不一致。".into());
        }
        let hash = inspected["input_sha256"]
            .as_str()
            .filter(|s| transport::digest(s))
            .ok_or("远端未返回输入 SHA-256，请检查实验辅助程序版本。")?;
        (remote, hash.to_owned())
    };
    let runs = reserve(
        store,
        project,
        session,
        id,
        expected,
        repetitions,
        &remote,
        &hash,
    )
    .await?;
    let mut submitted = Vec::with_capacity(runs.len());
    for run in runs {
        submitted.push(dispatch::submit(store, run).await?);
    }
    Ok(submitted)
}

#[tauri::command]
pub(crate) async fn start_experiment_repetitions(
    project_path: String,
    session_id: i64,
    request_id: String,
    expected_recipe: Recipe,
    repetitions: Repetitions,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
    routes: State<'_, Dispatcher>,
) -> Result<Vec<Run>, String> {
    projects.registered_name(project_path.clone()).await?;
    launch(
        &store,
        &routes,
        &project_path,
        session_id,
        &request_id,
        &expected_recipe,
        &repetitions,
    )
    .await
}

#[cfg(test)]
mod tests;

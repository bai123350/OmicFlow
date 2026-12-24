use super::{catalog, dispatch, observe, records, replication, start, Choice, Run};
use crate::{agent::service::DesktopAgent, models, storage::chat::ChatStore};
use kagent_core::chat::{ChatTurn, Conversation};
use serde_json::{json, Value};

const SAME_DATA: &str = "用同一批数据再跑一次对照";
const PLAN: &str = "用户在项目中明确请求运行一个科学计算实验。选择一项已登记的脚本、输入别名、每个参数的一个已登记选项和合适的整数秒预算。按用户指定的脚本语言和输出文件格式匹配候选的 language 和 dataset_format。previous 是同会话上次运行的选择，可供同数据对照使用。禁止提供代码、命令、路径、自创新参数或输入。没有匹配项或用途、参数不清楚时返回 {\"clarify\":\"具体问题\"}。否则只返回 {\"name\":\"...\",\"input\":\"...\",\"params\":{},\"timeout_seconds\":60}。";

fn launch_request(question: &str) -> Option<&str> {
    for prefix in ["运行实验", "计算实验", "数据集计算"] {
        if let Some(rest) = question
            .strip_prefix(prefix)
            .and_then(|s| s.strip_prefix(['：', ':']))
        {
            return Some(rest.trim());
        }
    }
    (question.trim_end_matches(['。', '！', '!']) == SAME_DATA).then_some(question)
}

fn unique_control(base: &Run, recipe: &catalog::Recipe) -> Option<Choice> {
    let mut choices = recipe.parameters.iter().flat_map(|(key, values)| {
        values
            .iter()
            .filter(move |value| base.params.get(key) != Some(*value))
            .map(move |v| (key, v))
    });
    let (key, value) = choices.next()?;
    if choices.next().is_some() {
        return None;
    }
    let mut params = base.params.clone();
    params.insert(key.clone(), value.clone());
    Some(Choice {
        name: recipe.name.clone(),
        input: base.input.clone(),
        params,
        timeout_seconds: base.timeout_seconds.min(recipe.max_seconds),
    })
}

fn summary(run: &Run) -> String {
    let mut answer = format!(
        "实验 {} · {}\n输入：{}\n参数：{}\n耗时上限：{} 秒\n运行编号：{}",
        run.recipe.name,
        run.recipe.host,
        run.input,
        json!(run.params),
        run.timeout_seconds,
        run.run_id
    );
    if let Some(r) = &run.receipt {
        let status = match r["status"].as_str() {
            Some("succeeded") => "已完成",
            Some("failed") => "失败",
            Some("timed_out") => "超时",
            _ => "运行中",
        };
        answer.push_str(&format!("\n状态：{status}"));
        if r["status"] == "succeeded" {
            if let Some((path, hash)) = run.dataset_artifact() {
                answer.push_str(&format!("\n输出数据集：{path} · SHA-256 {hash}"));
            }
            if let Some(metrics) = r["metrics"].as_object() {
                for (name, value) in metrics {
                    answer.push_str(&format!("\n{name} = {value}"));
                }
            }
        }
        if let Some(error) = r["error"].as_str() {
            answer.push_str(&format!("\n{error}"));
        }
        if let Some(path) = r["run_dir"].as_str() {
            answer.push_str(&format!("\n结果目录：{path}"));
        }
    } else {
        answer.push_str("\n状态：尚未确认远端执行情况。本次查看没有启动实验。");
    }
    if let Some(base) = &run.baseline_id {
        answer.push_str(&format!("\n对照基线：{base}"));
    }
    answer.push_str("\n在「研究 → 运行项目实验」查看日志、文件和运行记录。");
    answer
}

fn byte_match(left: &str, right: &str) -> &'static str {
    if left == right {
        "相同"
    } else {
        "不同"
    }
}

fn compared_dataset(run: &Run) -> Result<(&str, &str, String), String> {
    if run.recipe.dataset_output.is_none() {
        return Err(format!("运行 {} 没有登记输出数据集。", run.run_id));
    }
    let (path, output) = run.dataset_artifact().ok_or_else(|| {
        format!(
            "运行 {} 缺少成功的数据集回执。可用「实验结果 {}」查看状态。",
            run.run_id, run.run_id
        )
    })?;
    let input = run
        .receipt
        .as_ref()
        .and_then(|r| r["input_sha256"].as_str())
        .filter(|s| super::transport::digest(s))
        .ok_or("回执缺少有效的输入 SHA-256。")?;
    let evidence = format!(
        "{} · {} · {}\n输入 {} · SHA-256 {input}\n输出 {path} · SHA-256 {output}",
        run.run_id, run.recipe.name, run.recipe.script, run.input
    );
    Ok((input, output, evidence))
}

async fn compare_datasets(
    store: &ChatStore,
    project: &str,
    session: i64,
    selection: &str,
) -> Result<String, String> {
    let mut ids = selection.split_whitespace();
    let (Some(first), Some(second), None) = (ids.next(), ids.next(), ids.next()) else {
        return Err("用法：比较数据集 <运行编号一> <运行编号二>。".into());
    };
    if first == second {
        return Err("请选择两个不同的运行编号。".into());
    }
    let left = records::get(store, project, session, first).await?;
    let right = records::get(store, project, session, second).await?;
    let (left_input, left_output, left_details) = compared_dataset(&left)?;
    let (right_input, right_output, right_details) = compared_dataset(&right)?;
    let inputs = byte_match(left_input, right_input);
    let outputs = byte_match(left_output, right_output);
    Ok(format!("按完成回执核对 SHA-256，输入文件字节{inputs}，输出数据集字节{outputs}。\n\n{left_details}\n\n{right_details}"))
}

async fn report(agent: &DesktopAgent<'_>, run: &Run) -> String {
    let mut answer = summary(run);
    let (Some(id), Some(r)) = (&run.baseline_id, &run.receipt) else {
        return answer;
    };
    if r["status"] != "succeeded" {
        return answer;
    }
    let Ok(base) = records::get(agent.store, &run.project, run.session_id, id).await else {
        return answer;
    };
    let (Some(old), Some(metrics)) = (&base.receipt, r["metrics"].as_object()) else {
        return answer;
    };
    if old["input_sha256"] != r["input_sha256"] || old["script_sha256"] != r["script_sha256"] {
        return answer;
    }
    if let (Some((base_path, before)), Some((path, after))) =
        (base.dataset_artifact(), run.dataset_artifact())
    {
        if base_path == path {
            answer.push_str(&format!(
                "\n与基线相比，输出数据集字节{}。基线 SHA-256 {before}",
                byte_match(before, after)
            ));
        }
    }
    for (name, value) in metrics {
        let (Some(a), Some(b)) = (old["metrics"][name].as_f64(), value.as_f64()) else {
            continue;
        };
        let difference = b - a;
        if difference.is_finite() {
            answer.push_str(&format!(
                "\n{name}：基线 {a}，对照 {b}，差值 {difference:+}"
            ));
        }
    }
    answer
}

struct PendingReply<'a> {
    store: &'a ChatStore,
    question: &'a str,
    revision: i64,
    transcript: Conversation,
}

impl PendingReply<'_> {
    async fn save(
        mut self,
        run_id: Option<&str>,
        answer: String,
    ) -> Result<Option<ChatTurn>, String> {
        let turn = match run_id {
            Some(id) => self
                .transcript
                .record_experiment_run(id, self.question, answer)?,
            None => self.transcript.record_job_report(self.question, answer),
        };
        self.store.save(self.revision, self.transcript).await?;
        Ok(Some(turn))
    }
}

pub(in crate::agent) async fn chat(
    agent: &DesktopAgent<'_>,
    question: &str,
    request_id: Option<&str>,
) -> Result<Option<ChatTurn>, String> {
    let request = launch_request(question);
    let lookup = question.strip_prefix("实验结果 ");
    let group_lookup = question.strip_prefix("复核结果 ");
    let comparison = question
        .strip_prefix("比较数据集")
        .filter(|s| s.is_empty() || s.starts_with(char::is_whitespace));
    if request.is_none() && lookup.is_none() && group_lookup.is_none() && comparison.is_none() {
        return Ok(None);
    }
    let dataset_only = question.starts_with("数据集计算");
    let project = agent.console.project.ok_or("请先打开已登记的科研项目。")?;
    agent.projects.registered_name(project.to_owned()).await?;
    let session = agent.session_id.ok_or("请在当前项目会话中发起实验。")?;
    // Capture the issuing session before any model or SSH work. A late
    // receipt remains attached to its run even if the chat has since changed.
    let (revision, transcript) = agent.store.load_for_session(Some(session)).await?;
    let reply = PendingReply {
        store: agent.store,
        question,
        revision,
        transcript,
    };
    if let Some(ids) = comparison {
        let answer = compare_datasets(agent.store, project, session, ids).await?;
        return reply.save(None, answer).await;
    }
    if let Some(id) = group_lookup {
        let group = replication::refresh(agent.store, project, session, id.trim()).await?;
        return reply.save(None, replication::summary(&group)).await;
    }
    if let Some(id) = lookup {
        let run = records::get(agent.store, project, session, id.trim()).await?;
        let run = observe(agent.store, run).await?;
        return reply.save(None, report(agent, &run).await).await;
    }
    let id = request_id.ok_or("运行实验需要有效的请求编号。")?;
    if let Some(mut fields) = request
        .and_then(|r| serde_json::from_str::<Value>(r).ok())
        .filter(|v| v.get("seeds").is_some())
    {
        let name = fields
            .as_object_mut()
            .and_then(|obj| obj.remove("name"))
            .and_then(|v| v.as_str().map(str::to_owned))
            .ok_or("请指定已登记实验的 name。")?;
        let repetitions = serde_json::from_value(fields).map_err(|_| {
            "种子复核需要 input、params、seeds、timeout_seconds 和 budget_seconds。"
        })?;
        let recipe = match records::find(agent.store, project, session, id).await? {
            Some(prior)
                if prior.recipe.name == name
                    && (!dataset_only || prior.recipe.dataset_output.is_some()) =>
            {
                prior.recipe
            }
            Some(_) => return Err("该编号已绑定其他实验。".into()),
            None => catalog::recipes(agent.store, project)
                .await?
                .into_iter()
                .find(|r| r.name == name && (!dataset_only || r.dataset_output.is_some()))
                .ok_or("当前项目未登记所选实验。")?,
        };
        let runs = replication::launch(
            agent.store,
            agent.routes,
            project,
            session,
            id,
            &recipe,
            &repetitions,
        )
        .await?;
        return reply.save(Some(id), replication::summary(&runs)).await;
    }
    if let Some(bound) = records::find(agent.store, project, session, id).await? {
        if bound.question.as_deref() != Some(question) {
            return Err("该编号已用于其他实验请求。".into());
        }
        let run = dispatch::submit(agent.store, bound).await?;
        return reply.save(Some(&run.run_id), summary(&run)).await;
    }
    let request = request.unwrap_or_default();
    let mut choices = catalog::recipes(agent.store, project).await?;
    if dataset_only {
        choices.retain(|r| r.dataset_output.is_some());
        if choices.is_empty() {
            return reply.save(None, "当前项目尚未登记会生成数据集的脚本。请在「研究 → 运行项目实验」登记脚本、输入和输出数据集路径。".into()).await;
        }
    }
    if choices.is_empty() {
        return reply.save(None, "当前项目还没有登记计算脚本。请打开「研究 → 运行项目实验」登记一个 Python 或 R 脚本及其输入。".into()).await;
    }
    let same_data = request
        .trim_end_matches(['。', '！', '!'])
        .starts_with(SAME_DATA);
    let mut baseline = None;
    let mut automatic_control = None;
    if same_data {
        let previous = records::latest_for_control(agent.store, project, session, dataset_only)
            .await?
            .ok_or(if dataset_only {
                "此会话还没有数据集运行可作为对照基线。"
            } else {
                "此会话还没有可用的基线实验。"
            })?;
        let previous = if previous
            .receipt
            .as_ref()
            .is_some_and(|r| r["status"] == "running")
        {
            observe(agent.store, previous).await?
        } else {
            previous
        };
        if !previous
            .receipt
            .as_ref()
            .is_some_and(|r| r["status"] == "succeeded")
        {
            return Err("最近一次实验尚无成功回执，请先在研究面板核对基线。".into());
        }
        let recipe = choices
            .iter()
            .find(|r| r.name == previous.recipe.name)
            .ok_or("基线脚本已不在项目登记表中。")?;
        if request.trim_end_matches(['。', '！', '!']) == SAME_DATA {
            automatic_control = unique_control(&previous, recipe);
        }
        baseline = Some(previous);
    }
    let choice: Choice = if let Some(simple) = automatic_control {
        simple
    } else if request.starts_with('{') {
        serde_json::from_str(request)
            .map_err(|_| "请提供 name、input、params、timeout_seconds 四个实验参数。")?
    } else {
        if request.is_empty() {
            return Err("请描述要运行的研究计算，或在「运行项目实验」中选择脚本和参数。".into());
        }
        let model = agent
            .store
            .model_for_session(Some(session), agent.model_selection)
            .await?;
        if model.provider == models::catalog::ModelProvider::Local {
            return reply.save(None, "用自然语言选择实验需要先选一个对话模型。也可直接在「研究 → 运行项目实验」选择脚本、输入与参数运行。".into()).await;
        }
        if models::contains_provider_key(request) {
            return Err("研究问题包含凭据，请移除后重试。".into());
        }
        let catalog: Vec<_> = choices
            .iter()
            .map(catalog::Recipe::selection_fields)
            .collect();
        let previous=baseline.as_ref().map(|r|json!({"name":r.recipe.name,"input":r.input,"params":r.params,"timeout_seconds":r.timeout_seconds}));
        let fields = json!({"question":request,"experiments":catalog,"previous":previous});
        if models::contains_provider_key(&fields.to_string()) {
            return Err("实验名称或参数选项包含凭据，请在项目中更正登记内容。".into());
        }
        let text =
            models::scoped_response(&model, "运行已登记实验", "选择实验输入和参数", PLAN, fields)
                .await?;
        let value: Value = serde_json::from_str(&text).map_err(|_| "模型未返回有效的实验选择。")?;
        if let Some(clarify) = value
            .get("clarify")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            let prefix = if dataset_only {
                "数据集计算"
            } else {
                "运行实验"
            };
            return reply
                .save(
                    None,
                    format!("{clarify}\n请用「{prefix}：」带上补充条件，或在实验面板选择参数。"),
                )
                .await;
        }
        serde_json::from_value(value).map_err(|_| "模型返回的实验参数格式无效。")?
    };
    let expected = choices
        .iter()
        .find(|r| r.name == choice.name)
        .ok_or("请求的脚本未登记在当前项目。")?;
    let run = start(
        agent.store,
        agent.routes,
        project,
        session,
        id,
        &choice,
        Some(question),
        baseline.as_ref().map(|r| r.run_id.as_str()),
        Some(expected),
    )
    .await?;
    reply.save(Some(&run.run_id), summary(&run)).await
}

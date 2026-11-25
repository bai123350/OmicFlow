use super::service::DesktopAgent;
use crate::{
    models::{self, catalog::ModelProvider, picker::ModelPicker, ModelSelection},
    storage::{chat::ChatStore, decision::DecisionView},
};
use kagent_core::{
    agent::mixed::{self, MixedPlan, MixedStep},
    chat::ChatTurn,
};
use serde::Serialize;

pub(super) async fn submit(
    agent: &DesktopAgent<'_>,
    id: &str,
    question: &str,
    plan: MixedPlan,
) -> Result<ChatTurn, String> {
    if models::contains_provider_key(&plan.query)
        || models::contains_provider_key(&plan.goal)
        || plan
            .required_metrics
            .iter()
            .any(|field| models::contains_provider_key(field))
    {
        return Err("科研目标或检索词包含模型凭据，请移除后再提交。".into());
    }
    let project = agent
        .console
        .project
        .ok_or("请先打开科研项目，再创建跨节点计划。")?;
    if let Some(turn) = agent
        .store
        .previous_request(id.into(), question.into())
        .await?
    {
        let saved = agent
            .store
            .mixed_plan(id.into())
            .await?
            .ok_or("该编号已用于其他任务。")?;
        if saved.project != project {
            return Err("该研究计划属于其他项目。".into());
        }
        return Ok(turn);
    }
    let helpers = agent.routes.helpers();
    let mut targets = Vec::new();
    let mut answer = format!(
        "已登记跨节点研究「{}」。\n任务编号：{id}\nWindows 本机检索 Crossref 书目。",
        plan.goal
    );
    for target in plan.targets {
        let helper = helpers
            .get(&target.host)
            .ok_or_else(|| format!("请先在工作台添加服务器 {}，再提交跨节点研究。", target.host))?;
        answer.push_str(&format!(
            "\n{} · {} · 汇总 metrics.csv",
            target.host, target.workdir
        ));
        targets.push((target.host, target.workdir, helper.clone()));
    }
    let model = agent.store.model_for_turn(agent.model_selection).await?;
    let budget = super::settings::for_review(agent.store, agent.max_iterations)
        .await?
        .max_iterations;
    if model.provider == ModelProvider::Local {
        answer.push_str("\n本机按显式计划执行。打开「研究计划」可查看证据或选择任务模型。");
    } else {
        models::validate_selection(&model)?;
        answer.push_str(&format!("\n任务模型 {} 将提出步骤，最多 {budget} 轮。在「研究计划」中可查看依据、回答问题或更换模型。", model.model.as_deref().unwrap_or_default()));
    }
    let (revision, mut conversation) = agent.store.load().await?;
    let turn = conversation.record_research_plan(id, question, answer);
    agent
        .store
        .reserve_mixed_with_decision(
            revision,
            conversation,
            turn,
            plan.query,
            project.to_owned(),
            targets,
            plan.goal,
            Some((model, budget)),
            plan.required_metrics,
        )
        .await
}

#[derive(Serialize)]
pub(crate) struct PlanView {
    task_id: String,
    topic: String,
    goal: String,
    project: String,
    phase: &'static str,
    steps: Vec<MixedStep>,
    report: String,
    source_urls: Vec<String>,
    decision: Option<DecisionView>,
}

async fn read(store: &ChatStore, id: &str) -> Result<Option<PlanView>, String> {
    let Some((plan, decision)) = store.mixed_plan_with_decision(id.into()).await? else {
        return Ok(None);
    };
    let collected = mixed::phase(&plan.steps);
    let mut phase = collected;
    let mut report = mixed::report(id, &plan.topic, &plan.steps);
    if let Some(d) = decision
        .as_ref()
        .filter(|d| d.model.provider != ModelProvider::Local)
    {
        use kagent_core::agent::decision::DecisionStatus;
        let state = &d.checkpoint;
        phase = if state.status == DecisionStatus::Completed && !state.verified(&plan.steps) {
            "待补证"
        } else {
            state.status.label()
        };
        let mut overview = format!(
            "科研目标 · {}\n科研决策 · {phase}\n模型 {} · 已用 {} / {} 轮",
            plan.goal,
            d.model.model.as_deref().unwrap_or_default(),
            state.rounds,
            state.limit
        );
        if !state.detail.is_empty() && state.question.is_none() {
            overview.push_str(&format!("\n{}", state.detail));
        }
        if let Some(question) = &state.question {
            overview.push_str(&format!(
                "\n待澄清 · {}\n在「研究计划」回答，或发送「回答澄清 {id} {}：你的回答」。",
                question.question, d.revision
            ));
        }
        report = format!("{overview}\n\n证据采集回执\n{report}");
    } else if plan.goal != plan.topic {
        report = format!("科研目标 · {}\n\n{report}", plan.goal);
    }
    if let Some(d) = &decision {
        if !d.checkpoint.answers.is_empty() {
            let answers: Vec<_> = d
                .checkpoint
                .answers
                .iter()
                .map(|(slot, answer)| format!("{} · {answer}", slot.label()))
                .collect();
            report = format!("已记录的研究口径\n{}\n\n{report}", answers.join("\n"));
        }
        if !d.checkpoint.required_metrics.is_empty() {
            let missing = kagent_core::agent::decision::missing_metrics(
                &plan.steps,
                &d.checkpoint.required_metrics,
            );
            let mut contract = format!(
                "每台服务器必需的指标列 · {}",
                d.checkpoint.required_metrics.join("、")
            );
            if !missing.is_empty() {
                let gaps: Vec<_> = missing
                    .iter()
                    .map(|(n, name)| format!("步骤 {n} · {name}"))
                    .collect();
                contract.push_str(&format!("\n尚缺数值证据 · {}", gaps.join("，")));
                if d.model.provider == ModelProvider::Local && collected == "已完成" {
                    phase = "待补证";
                }
            }
            if d.model.provider == ModelProvider::Local {
                contract = format!("科研验收 · {phase}\n{contract}");
            }
            report = format!("{contract}\n\n{report}");
        }
    }
    Ok(Some(PlanView {
        phase,
        report,
        source_urls: mixed::source_urls(&plan.steps),
        task_id: plan.id,
        topic: plan.topic,
        goal: plan.goal,
        project: plan.project,
        steps: plan.steps,
        decision,
    }))
}

#[tauri::command]
pub(crate) async fn select_research_model(
    task_id: String,
    expected_revision: i64,
    selection: ModelSelection,
    picker: tauri::State<'_, ModelPicker>,
    store: tauri::State<'_, ChatStore>,
) -> Result<DecisionView, String> {
    picker.require_known(&store, &selection).await?;
    let initial_limit = super::settings::load(&store).await?.max_iterations;
    store
        .decision_select_model(task_id, expected_revision, selection, initial_limit)
        .await
}

#[tauri::command]
pub(crate) async fn answer_research_question(
    task_id: String,
    expected_revision: i64,
    answer: String,
    store: tauri::State<'_, ChatStore>,
) -> Result<DecisionView, String> {
    validate_answer(&answer)?;
    store
        .decision_answer(task_id, expected_revision, answer)
        .await
}

pub(super) fn validate_answer(answer: &str) -> Result<(), String> {
    if models::contains_provider_key(answer) {
        return Err("回答中包含模型凭据，请移除后再提交。".into());
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn research_plan(
    task_id: String,
    store: tauri::State<'_, ChatStore>,
) -> Result<PlanView, String> {
    read(&store, &task_id)
        .await?
        .ok_or_else(|| "未找到该跨节点研究计划。".into())
}

pub(super) async fn answer(
    store: &ChatStore,
    id: &str,
    page: usize,
) -> Result<Option<(String, Vec<String>)>, String> {
    Ok(read(store, id).await?.map(|plan| {
        if page == 1 {
            (plan.report, plan.source_urls)
        } else {
            (
                format!("跨节点计划 {id} 的分支和证据在第 1 页。"),
                Vec::new(),
            )
        }
    }))
}

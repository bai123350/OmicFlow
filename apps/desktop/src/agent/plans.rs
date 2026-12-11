use super::service::DesktopAgent;
use crate::{
    models::{self, catalog::ModelProvider, picker::ModelPicker, ModelSelection},
    storage::{
        chat::ChatStore,
        control::{ControlView, ResearchSnapshot},
        decision::DecisionView,
        mixed::ResearchPlanRegistration,
    },
};
use kagent_core::{
    agent::comparison::{self, MetricComparison},
    agent::mixed::{self, MixedPlan, MixedStep},
    chat::ChatTurn,
};
use serde::Serialize;

mod delivery;
mod family;
pub(super) use delivery::export_chat;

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
    let labels = plan
        .databases
        .iter()
        .map(|db| db.label())
        .collect::<Vec<_>>()
        .join("、");
    let mut answer = format!(
        "已登记跨节点研究「{}」。\n任务编号：{id}\nWindows 本机检索 {labels} 书目。",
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
    let budget = agent.run_settings().await?.max_iterations;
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
            ResearchPlanRegistration {
                databases: plan.databases,
                topic: plan.query,
                goal: plan.goal,
                project: project.to_owned(),
                targets,
                config: Some((model, budget)),
                required_metrics: plan.required_metrics,
            },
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
    /// Byte offset of the raw step receipts; the Markdown exporter renders those with provenance.
    #[serde(skip)]
    receipt_start: usize,
    comparisons: Vec<MetricComparison>,
    report_sources: std::collections::BTreeMap<usize, usize>,
    source_urls: Vec<String>,
    decision: Option<DecisionView>,
    control: ControlView,
    provenance: Vec<super::provenance::StepProvenance>,
}

async fn read(store: &ChatStore, id: &str) -> Result<Option<PlanView>, String> {
    Ok(store.research_snapshot(id.into()).await?.map(view))
}

fn view((plan, decision, control, logs, captures): ResearchSnapshot) -> PlanView {
    let id = &plan.id;
    let collected = mixed::phase(&plan.steps);
    let mut phase = collected;
    let (receipts, anchors) = mixed::report_with_sources(id, &plan.topic, &plan.steps);
    let mut report = String::new();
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
        let label = if control.state == "active" {
            "科研决策"
        } else {
            "最近决策"
        };
        let mut overview = format!(
            "科研目标 · {}\n{label} · {phase}\n模型 {} · 已用 {} / {} 轮",
            plan.goal,
            d.model.model.as_deref().unwrap_or_default(),
            state.rounds,
            state.limit
        );
        if !state.detail.is_empty() && state.question.is_none() {
            overview.push_str(&format!("\n{}", state.detail));
        }
        if let Some(question) = state
            .question
            .as_ref()
            .filter(|_| control.state == "active")
        {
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
    let required = decision
        .as_ref()
        .map_or(&[][..], |d| d.checkpoint.required_metrics.as_slice());
    let provenance = super::provenance::build(&plan.steps, required, logs);
    let comparisons = comparison::compare(&plan.steps, required, &captures);
    let control_label = match control.state.as_str() {
        "paused" => Some("已暂停"),
        "cancelling" => Some("取消待确认"),
        "cancelled" => Some("已取消"),
        _ => None,
    };
    if let Some(label) = control_label {
        phase = label;
    }
    if !control.events.is_empty() {
        let mut history = format!("任务干预 · 控制修订 {}\n", control.revision);
        for event in &control.events {
            let label = match event.action.as_str() {
                "pause" => "暂停任务",
                "resume" => "恢复任务",
                "cancel" => "请求取消",
                "supplement" => "补充要求",
                "cancel_confirmed" => "已确认取消",
                other => other,
            };
            history.push_str(&format!("#{} {label} {}\n", event.revision, event.text));
        }
        report = format!("当前任务 · {phase}\n{history}\n{report}");
    }
    let receipt_start = report.len();
    let prefix_lines = report.matches('\n').count();
    report.push_str(&receipts);
    PlanView {
        report_sources: anchors
            .into_iter()
            .map(|(line, ordinal)| (line + prefix_lines, ordinal))
            .collect(),
        phase,
        receipt_start,
        report,
        comparisons,
        source_urls: mixed::source_urls(&plan.steps),
        task_id: plan.id,
        topic: plan.topic,
        goal: plan.goal,
        project: plan.project,
        steps: plan.steps,
        decision,
        control,
        provenance,
    }
}

pub(super) fn validate_control(text: &str) -> Result<(), String> {
    if models::contains_provider_key(text) {
        return Err("补充要求含有模型凭据，请移除后再提交。".into());
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn derive_research_experiment(
    project_path: String,
    session_id: i64,
    parent_id: String,
    request_id: String,
    changes: crate::storage::experiments::VariantChanges,
    store: tauri::State<'_, ChatStore>,
) -> Result<String, String> {
    let _scope = store.session_gate.read().await;
    store
        .derive_experiment(
            project_path,
            session_id,
            parent_id,
            request_id.clone(),
            changes,
        )
        .await?;
    Ok(request_id)
}

#[tauri::command]
pub(crate) async fn control_research_plan(
    task_id: String,
    expected_revision: i64,
    action: kagent_core::agent::intervention::ControlAction,
    text: String,
    request_id: String,
    store: tauri::State<'_, ChatStore>,
) -> Result<ControlView, String> {
    validate_control(&text)?;
    store
        .intervene(task_id, Some(expected_revision), action, text, request_id)
        .await
}

pub(super) async fn trace(
    store: &ChatStore,
    id: &str,
    step: Option<usize>,
) -> Result<(String, Vec<String>), String> {
    let plan = read(store, id).await?.ok_or("找不到该研究计划。")?;
    let (evidence, sources) = super::provenance::trace(&plan.provenance, step)?;
    Ok((
        format!("任务溯源 · {id}\n当前状态 · {}\n\n{evidence}", plan.phase),
        sources,
    ))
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
    store
        .decision_select_model(task_id, expected_revision, selection)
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
pub(crate) async fn export_research_report(
    task_id: String,
    project_path: String,
    session_id: Option<i64>,
    store: tauri::State<'_, ChatStore>,
    projects: tauri::State<'_, crate::projects::ProjectStore>,
) -> Result<crate::projects::delivery::ReportFile, String> {
    delivery::export(&store, &projects, &task_id, project_path, session_id).await
}

#[tauri::command]
pub(crate) async fn research_experiment_family(
    task_id: String,
    project_path: String,
    session_id: i64,
    store: tauri::State<'_, ChatStore>,
) -> Result<Option<family::FamilyView>, String> {
    Ok(store
        .plan_report_snapshot(task_id, session_id, project_path)
        .await?
        .map(|snapshot| {
            family::FamilyView::build(
                snapshot.family,
                &snapshot.current,
                snapshot.baseline.as_ref(),
            )
        }))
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
            let mut report = plan.report;
            if !plan.comparisons.is_empty() {
                report.push_str("\n\n跨节点实验指标\n");
                report.push_str(&comparison::render(&plan.comparisons));
            }
            (report, plan.source_urls)
        } else {
            (
                format!("跨节点计划 {id} 的分支和证据在第 1 页。"),
                Vec::new(),
            )
        }
    }))
}

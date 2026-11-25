use super::service::DesktopAgent;
use crate::storage::chat::ChatStore;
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
    if crate::models::contains_provider_key(&plan.query) {
        return Err("文献检索词包含模型凭据，请移除后再提交。".into());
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
        plan.query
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
    answer.push_str("\n各分支独立执行。打开「研究计划」可查看证据，离线节点会在恢复后继续。");
    let (revision, mut conversation) = agent.store.load().await?;
    let turn = conversation.record_research_plan(id, question, answer);
    agent
        .store
        .reserve_mixed(
            revision,
            conversation,
            turn,
            plan.query,
            project.to_owned(),
            targets,
        )
        .await
}

#[derive(Serialize)]
pub(crate) struct PlanView {
    task_id: String,
    topic: String,
    project: String,
    phase: &'static str,
    steps: Vec<MixedStep>,
    report: String,
    source_urls: Vec<String>,
}

async fn read(store: &ChatStore, id: &str) -> Result<Option<PlanView>, String> {
    let Some(plan) = store.mixed_plan(id.into()).await? else {
        return Ok(None);
    };
    Ok(Some(PlanView {
        phase: mixed::phase(&plan.steps),
        report: mixed::report(id, &plan.topic, &plan.steps),
        source_urls: mixed::source_urls(&plan.steps),
        task_id: plan.id,
        topic: plan.topic,
        project: plan.project,
        steps: plan.steps,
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
            (plan.report, plan.source_urls)
        } else {
            (
                format!("跨节点计划 {id} 的分支和证据在第 1 页。"),
                Vec::new(),
            )
        }
    }))
}

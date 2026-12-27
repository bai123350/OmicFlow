use super::{
    checkpoint::{self, Handle, Plan},
    find, valid_id, Step, WorkflowTemplate,
};
use crate::agent::{service::DesktopAgent, specialists};
use crate::models::{self, catalog::ModelProvider, ModelSelection};
use kagent_core::chat::trace::{AgentDispatch, StepInput, WorkflowAssignment};
use kagent_core::{
    agent::{
        research::MAX_PAPER_MATERIAL_BYTES,
        research_loop::{AgentRun, Phase, ResearchOutcome, StopReason},
    },
    chat::ChatTurn,
};
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU32, AtomicUsize, Ordering},
};

// Bound the total predecessor excerpts carried forward so the original user material fits.
fn assignment(
    workflow: &WorkflowTemplate,
    step: &Step,
    outputs: &BTreeMap<String, String>,
) -> WorkflowAssignment {
    let limit = 6144 / step.depends_on.len().max(1);
    let predecessors: Vec<_> = step
        .depends_on
        .iter()
        .map(|id| {
            let answer = &outputs[id];
            let excerpt = crate::research::byte_prefix(answer, limit);
            StepInput {
                step_id: id.clone(),
                answer: excerpt.to_owned(),
                excerpted: excerpt.len() < answer.len(),
            }
        })
        .collect();
    WorkflowAssignment {
        id: workflow.id.clone(),
        name: workflow.title.clone(),
        goal: workflow.description.clone(),
        step_id: step.id.clone(),
        title: step.title.clone(),
        predecessor_outputs: predecessors,
    }
}

struct Execution<'a, 'b> {
    agent: &'a DesktopAgent<'b>,
    model: &'a ModelSelection,
    template: &'a WorkflowTemplate,
    experts: BTreeMap<String, specialists::Specialist>,
    material: &'a str,
    calls: AtomicU32,
    run: AgentRun,
}

impl Execution<'_, '_> {
    async fn call(
        &self,
        index: usize,
        outputs: &BTreeMap<String, String>,
        stop: tokio::sync::watch::Receiver<bool>,
    ) -> Option<Result<String, String>> {
        if *stop.borrow() {
            return None;
        }
        let step = &self.template.steps[index];
        let mut instructions = step.instructions.clone();
        let expert = step
            .specialist_id
            .as_ref()
            .and_then(|id| self.experts.get(id));
        if let Some(expert) = expert {
            instructions.push_str("\n专家分工\n");
            instructions.push_str(&expert.instructions);
        }
        let response = models::run_agent_task(
            self.model,
            self.material,
            AgentDispatch {
                project: self.agent.console.project.map(str::to_owned),
                workflow: Some(assignment(self.template, step, outputs)),
                specialist: expert.map(specialists::Specialist::reference),
                instructions,
                reply: None,
            },
            || {
                let iterations = self.calls.fetch_add(1, Ordering::Relaxed) + 1;
                self.agent.report_progress(
                    &AgentRun {
                        iterations,
                        ..self.run
                    },
                    Phase::Thinking,
                    Some(&step.title),
                );
            },
        );
        crate::agent::research_stop::until_stopped(stop, response).await
    }
}

pub(crate) async fn execute(
    agent: &DesktopAgent<'_>,
    template_id: &str,
    question: &str,
    request_id: Option<&str>,
) -> Result<ChatTurn, String> {
    let request = request_id
        .filter(|id| kagent_core::agent::valid_request_id(id))
        .ok_or("运行工作流需要有效的请求编号。")?;
    let session = agent
        .session_id
        .filter(|id| *id > 0)
        .ok_or("请先打开科研会话再运行工作流。")?;
    let route = template_id;
    let (template_id, resume) = checkpoint::route(route)?;
    if !valid_id(template_id)
        || question.trim().is_empty()
        || question.len() > MAX_PAPER_MATERIAL_BYTES
        || models::contains_provider_key(question)
    {
        return Err("请提供有效工作流和不含凭据的目标或材料（最多 16 KiB）。".into());
    }
    if agent
        .console
        .project
        .is_some_and(|p| p.trim().is_empty() || p.len() > 2048)
    {
        return Err("项目路径无效，请重新打开项目。".into());
    }
    let selected = agent.store.model_for_turn(agent.model_selection).await?;
    let binding = json!([
        "workflow",
        route,
        agent.console.project,
        session,
        &selected,
        agent.max_iterations
    ])
    .to_string();
    let guard = agent.store.start_review(request)?;
    let (revision, mut chat) = agent.store.load().await?;
    if let Some(prior) = chat.cached_review(request, &binding, question)? {
        return Ok(prior);
    }
    if selected.provider == ModelProvider::Local {
        return Err("请在对话框选择已配置的模型，再运行工作流。".into());
    }
    models::validate_selection(&selected)?;
    let id = template_id.to_owned();
    let resume = resume.map(|(root, hash)| (root.to_owned(), hash.to_owned()));
    let model = selected.clone();
    let material = question.to_owned();
    let owner = request.to_owned();
    let project = agent.console.project.map(str::to_owned);
    let context = checkpoint::background()?;
    let store = agent.store.clone();
    let settings = agent.run_settings().await?;
    let max_iterations = settings.max_iterations;
    let (template, experts, checkpoint) = agent
        .store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            let template = find(&tx, &id)?;
            if template.steps.len() > max_iterations as usize {
                return Err(format!(
                    "此工作流需要 {} 轮模型调用，当前上限为 {}。可调高本次轮数后再发送。",
                    template.steps.len(),
                    max_iterations
                ));
            }
            let mut experts = BTreeMap::new();
            for id in template
                .steps
                .iter()
                .filter_map(|s| s.specialist_id.as_ref())
            {
                if !experts.contains_key(id) {
                    experts.insert(id.clone(), specialists::find(&tx, id)?);
                }
            }
            let checkpoint = Handle::begin(
                &tx,
                &store,
                project.as_deref(),
                session,
                &owner,
                resume
                    .as_ref()
                    .map(|(root, hash)| (root.as_str(), hash.as_str())),
                &template,
                &experts,
                &model,
                &material,
                &context,
            )?;
            tx.commit().map_err(|e| e.to_string())?;
            Ok((template, experts, checkpoint))
        })
        .await?;
    let layers = template.layers()?;
    let mut run = AgentRun {
        iterations: 0,
        ..AgentRun::single_decision(settings)
    };
    let execution = Execution {
        agent,
        model: &selected,
        template: &template,
        experts,
        material: question,
        calls: AtomicU32::new(0),
        run,
    };
    let mut outputs = BTreeMap::new();
    let mut sections = Vec::new();
    let stop = guard.allow_stop();
    for mut layer in layers {
        // A failed step blocks its descendants, while unrelated branches can still run.
        layer.retain(|&index| {
            template.steps[index]
                .depends_on
                .iter()
                .all(|id| outputs.contains_key(id))
        });
        let mut ready = Vec::new();
        let mut cached = Vec::new();
        for index in layer {
            let step = &template.steps[index];
            let plan = if let Some(handle) = &checkpoint {
                handle.plan(agent.store, &template, step, &outputs).await?
            } else {
                Plan::Send
            };
            match plan {
                Plan::Reuse(answer) => cached.push((index, Some(Ok(answer)))),
                Plan::Wait => {
                    sections.push((
                        index,
                        "等待人工审阅前置结果。请在工作流恢复页批准后继续。".into(),
                    ));
                    if run.stop_reason == StopReason::Completed {
                        run.stop_reason = StopReason::Checkpoint;
                    }
                }
                Plan::Send => ready.push(index),
            }
        }
        let next = AtomicUsize::new(0);
        let worker = || async {
            let mut results = Vec::new();
            while !*stop.borrow() {
                let Some(&index) = ready.get(next.fetch_add(1, Ordering::Relaxed)) else {
                    break;
                };
                let step = &template.steps[index];
                if let Some(handle) = &checkpoint {
                    handle.intent(agent.store, step, &outputs).await?;
                }
                let answer = Box::pin(execution.call(index, &outputs, stop.clone())).await;
                if let Some(handle) = &checkpoint {
                    handle.finish(agent.store, step, &outputs, &answer).await?;
                }
                results.push((index, answer));
            }
            Ok::<_, String>(results)
        };
        let (one, other) = crate::token_usage::budget::group(ready.len(), async {
            tokio::join!(worker(), worker())
        })
        .await?;
        let mut results = one?;
        results.extend(other?);
        results.extend(cached);
        // Keep report sections in the template's stage order regardless of response timing.
        results.sort_unstable_by_key(|(index, _)| *index);
        for (index, result) in results {
            let step = &template.steps[index];
            match result {
                Some(Ok(answer)) => {
                    sections.push((index, answer.clone()));
                    outputs.insert(step.id.clone(), answer);
                }
                Some(Err(error)) => {
                    sections.push((index, format!("执行失败：{error}")));
                    run.stop_reason = StopReason::ModelError;
                }
                None => {
                    sections.push((index, "已停止。".to_owned()));
                }
            }
        }
        if *stop.borrow() {
            break;
        }
    }
    if guard.finish_stop() {
        run.stop_reason = StopReason::UserStopped;
    }
    run.iterations = execution.calls.load(Ordering::Relaxed);
    let state = match run.stop_reason {
        StopReason::Checkpoint => "等待审阅",
        StopReason::UserStopped => "已停止",
        StopReason::ModelError => "执行中断",
        _ => "已完成",
    };
    let mut answer = format!(
        "## {}\n\n{state} · 完成 {} / {} 步",
        template.title,
        outputs.len(),
        template.steps.len()
    );
    let mut processed = vec![false; template.steps.len()];
    for (index, section) in sections {
        processed[index] = true;
        let step = &template.steps[index];
        answer.push_str(&format!("\n\n### {} (`{}`)", step.title, step.id));
        if !step.depends_on.is_empty() {
            answer.push_str(&format!("\n\n前置步骤 · {}", step.depends_on.join("、")));
        }
        answer.push_str(&format!("\n\n{section}"));
    }
    let skipped: Vec<_> = template
        .steps
        .iter()
        .zip(processed)
        .filter(|(_, done)| !done)
        .map(|(step, _)| format!("{} (`{}`)", step.title, step.id))
        .collect();
    if !skipped.is_empty() {
        answer.push_str(&format!("\n\n未执行步骤 · {}", skipped.join("、")));
    }
    let turn = chat.record_paper_reading(
        request,
        binding,
        question,
        ResearchOutcome {
            run,
            answer,
            source_urls: Vec::new(),
            research_tool: None,
        },
    );
    if let Some(project) = agent.console.project.filter(|_| {
        run.stop_reason == StopReason::Completed && outputs.len() == template.steps.len()
    }) {
        let source = super::skill::Source::capture(&template, &execution.experts, request)?;
        let project = project.to_owned();
        crate::servers::local_console::trace::attach(&mut chat);
        agent
            .store
            .run(move |mut conn| {
                let tx = conn.transaction().map_err(|e| e.to_string())?;
                crate::storage::chat::save_snapshot(&tx, revision, &mut chat)?;
                source.record(&tx, &project, session)?;
                if let Some(handle) = checkpoint {
                    handle.complete(&tx)?;
                }
                tx.commit().map_err(|e| e.to_string())
            })
            .await?;
    } else {
        agent.store.save(revision, chat).await?;
    }
    Ok(turn)
}

use super::{
    memory,
    mixed::{self, MixedPlan},
    research::{self, MAX_PAPER_MATERIAL_BYTES},
    research_loop::AgentRun,
    workflow::{parse_workflow, WorkflowPlan},
};
use crate::{
    chat::{validate_question, Action, ChatTurn, Conversation, DialogueScope, Plan},
    monitor::HostStatus,
};
use serde_json::Value;
use std::{collections::BTreeMap, future::Future};

pub enum ChatProposal {
    Plan(Plan, AgentRun, Option<crate::chat::ResearchFocus>),
    LocalClarification(String),
    NewTopic(Plan, AgentRun),
    Research(Box<ChatTurn>),
}

/// Application ports. Only an explicit, locally parsed workflow reaches dispatch.
/// Model adapters return a conversation plan and have no execution capability.
pub trait AgentServices: Sync {
    fn dialogue_scope(&self, _question: &str) -> DialogueScope<'_> {
        DialogueScope {
            depth: 3,
            ..Default::default()
        }
    }
    fn snapshots(&self) -> BTreeMap<String, HostStatus>;
    fn load(&self) -> impl Future<Output = Result<(i64, Conversation), String>> + Send;
    fn save(
        &self,
        revision: i64,
        conversation: Conversation,
    ) -> impl Future<Output = Result<(), String>> + Send;
    fn memory(
        &self,
        question: &str,
    ) -> impl Future<Output = Result<Option<ChatTurn>, String>> + Send;
    fn local_research(
        &self,
        question: &str,
        request_id: Option<&str>,
    ) -> impl Future<Output = Result<Option<ChatTurn>, String>> + Send;
    fn receipt_query(
        &self,
        question: &str,
    ) -> impl Future<Output = Result<Option<ChatTurn>, String>> + Send;
    fn submit_mixed(
        &self,
        id: &str,
        question: &str,
        plan: MixedPlan,
    ) -> impl Future<Output = Result<ChatTurn, String>> + Send;
    fn export_report(
        &self,
        task: Option<&str>,
        question: &str,
        request: &str,
    ) -> impl Future<Output = Result<ChatTurn, String>> + Send;
    fn answer_clarification(
        &self,
        task: &str,
        revision: i64,
        answer: &str,
        question: &str,
        request: &str,
    ) -> impl Future<Output = Result<ChatTurn, String>> + Send;
    fn intervene(
        &self,
        command: super::intervention::Intervention<'_>,
        question: &str,
        request: &str,
    ) -> impl Future<Output = Result<ChatTurn, String>> + Send;
    fn dispatch(
        &self,
        id: &str,
        question: &str,
        plan: Result<WorkflowPlan, String>,
    ) -> impl Future<Output = Result<ChatTurn, String>> + Send;
    fn propose(
        &self,
        question: &str,
        context: Value,
        conversation: &Conversation,
        revision: i64,
        request_id: Option<&str>,
    ) -> impl Future<Output = Result<Option<ChatProposal>, String>> + Send;
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

/// Shared entry point for a user turn. The revision is acquired before requesting
/// model context so a concurrent clear or memory change invalidates the response.
pub fn respond<'a>(
    services: &'a impl AgentServices,
    question: &'a str,
    request_id: Option<&'a str>,
) -> impl Future<Output = Result<ChatTurn, String>> + Send + 'a {
    // The turn includes large, mutually exclusive research and dispatch
    // futures. Keep that state off the stack of every tracing/timeout layer.
    Box::pin(respond_inner(services, question, request_id))
}

async fn respond_inner(
    services: &impl AgentServices,
    question: &str,
    request_id: Option<&str>,
) -> Result<ChatTurn, String> {
    if let Some(command) = research::paper_command(question).or_else(|| {
        // A conversational PubMed search can use the ordinary local-or-model route.
        research::natural_paper_command(question)
            .filter(|command| !matches!(command, research::PaperCommand::PubMedSearch(_)))
    }) {
        let question = question.trim();
        if let research::PaperCommand::Read { material, .. } = command {
            if material.len() > MAX_PAPER_MATERIAL_BYTES
                || question.len() > MAX_PAPER_MATERIAL_BYTES + 516
            {
                return Err("论文材料单次最多 16 KiB，请分段粘贴与问题有关的原文。".into());
            }
        } else {
            validate_question(question)?;
        }
        return services
            .local_research(question, request_id.filter(|id| valid_id(id)))
            .await?
            .ok_or_else(|| "当前客户端未接入此论文工具。".into());
    }
    if let Some((_, material)) = research::pasted_paper_request(question) {
        if material.len() > MAX_PAPER_MATERIAL_BYTES
            || question.trim().len() > MAX_PAPER_MATERIAL_BYTES + 516
        {
            return Err("论文材料单次最多 16 KiB，请分段粘贴与问题有关的原文。".into());
        }
        let (revision, mut conversation) = services.load().await?;
        let decision = services
            .propose(
                question.trim(),
                conversation
                    .planning_context(&services.snapshots(), services.dialogue_scope(question)),
                &conversation,
                revision,
                request_id.filter(|id| valid_id(id)),
            )
            .await?;
        return match decision {
            Some(ChatProposal::Research(turn)) => Ok(*turn),
            Some(ChatProposal::Plan(plan, run, _) | ChatProposal::NewTopic(plan, run))
                if matches!(plan.action, Action::Discuss | Action::Clarify) =>
            {
                let message = plan
                    .message
                    .filter(|text| !text.trim().is_empty())
                    .ok_or("请说明希望从材料中了解什么。")?;
                let turn = conversation.paper_comment(question.trim(), plan.action, message, run);
                services.save(revision, conversation).await?;
                Ok(turn)
            }
            _ => Err(
                "请确认已选择对话模型并启用相应的阅读技能，再说明想了解这篇论文的哪些内容。".into(),
            ),
        };
    }
    let question = validate_question(question)?;
    if let Some(target) = super::reports::parse_export(question) {
        let task = match target? {
            super::reports::ExportTarget::Latest => None,
            super::reports::ExportTarget::Task(id) => Some(id),
        };
        let request = request_id
            .filter(|id| valid_id(id))
            .ok_or("导出报告需要有效的请求编号，请重新发送。")?;
        return services.export_report(task, question, request).await;
    }
    if let Some(command) = super::intervention::parse(question) {
        let command = command?;
        let id = request_id
            .filter(|id| valid_id(id))
            .ok_or("任务干预需要有效的请求编号，请重新发送。")?;
        return services.intervene(command, question, id).await;
    }
    if let Some(rest) = question
        .strip_prefix("回答澄清")
        .filter(|s| s.is_empty() || s.starts_with(char::is_whitespace))
    {
        let usage = "请使用「回答澄清 任务编号 版本：你的回答」，版本随澄清问题显示。";
        let (target, answer) = rest.trim().split_once(['：', ':']).ok_or(usage)?;
        let mut fields = target.split_whitespace();
        let task = fields.next().filter(|id| valid_id(id)).ok_or(usage)?;
        let revision = fields
            .next()
            .and_then(|v| v.parse::<i64>().ok())
            .filter(|v| *v > 0)
            .ok_or(usage)?;
        if fields.next().is_some() || answer.trim().is_empty() {
            return Err(usage.into());
        }
        let request = request_id
            .filter(|id| valid_id(id))
            .ok_or("请重新发送这条澄清回答。")?;
        return services
            .answer_clarification(task, revision, answer.trim(), question, request)
            .await;
    }
    if let Some(turn) = services.memory(question).await? {
        return Ok(turn);
    }
    if !memory::is_scoped_discussion(question) {
        if let Some(plan) = mixed::parse(question) {
            let plan = plan?;
            let id = request_id
                .filter(|id| valid_id(id))
                .ok_or("跨节点研究需要有效的请求编号，请重新发送。")?;
            return services.submit_mixed(id, question, plan).await;
        }
        if let Some(turn) = services.receipt_query(question).await? {
            return Ok(turn);
        }
        if let Some(turn) = services
            .local_research(question, request_id.filter(|id| valid_id(id)))
            .await?
        {
            return Ok(turn);
        }
        let task = match parse_workflow(question) {
            Ok(None) => None,
            Ok(Some(plan)) => Some(Ok(plan)),
            Err(reason) => Some(Err(reason)),
        };
        if let Some(plan) = task {
            let id = request_id
                .filter(|id| valid_id(id))
                .ok_or("任务需要有效的请求编号，请刷新对话后重新发送。")?;
            return services.dispatch(id, question, plan).await;
        }
    }
    let (revision, mut conversation) = services.load().await?;
    let sources = services.snapshots();
    // Decide once, before inference. A monitoring query (including a
    // missing host) is answered immediately against this turn's snapshot.
    // A proposal for ordinary dialogue cannot become a monitor query.
    let local = conversation.local_plan(question, &sources);
    let mut scope = services.dialogue_scope(question);
    let decision = if local.action == Action::Discuss {
        services
            .propose(
                question,
                conversation.planning_context(&sources, scope),
                &conversation,
                revision,
                request_id.filter(|id| valid_id(id)),
            )
            .await?
    } else {
        None
    };
    let (proposal, mode, run, focus) = match decision {
        Some(ChatProposal::Research(turn)) => return Ok(*turn),
        Some(ChatProposal::LocalClarification(message)) => (
            Some(Plan {
                action: Action::Clarify,
                message: Some(message),
                host: None,
                metric: None,
                order: None,
            }),
            "local",
            None,
            None,
        ),
        Some(ChatProposal::NewTopic(plan, run)) => {
            scope.new_topic = true;
            (Some(plan), "model", Some(run), None)
        }
        Some(ChatProposal::Plan(plan, run, focus)) => (Some(plan), "model", Some(run), focus),
        None => (None, "local", None, None),
    };
    let turn = conversation.apply_with_run(local, proposal, question, &sources, mode, run)?;
    conversation.bind_latest_dialogue(scope);
    if let Some(focus) = focus.filter(|_| matches!(turn.action, Action::Discuss | Action::Clarify))
    {
        conversation.set_research_focus(focus);
    }
    services.save(revision, conversation).await?;
    Ok(turn)
}

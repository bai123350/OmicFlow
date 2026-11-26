use super::DesktopAgent;
use crate::{
    agent::settings,
    models::{self, catalog::ModelProvider},
    research::{paper_skills, pubmed},
    servers::local_console::Source,
};
use kagent_core::{
    agent::{
        research::PaperCommand,
        research_loop::{AgentRun, Phase, ResearchOutcome},
    },
    chat::ChatTurn,
};
use serde_json::json;

fn has_excerpt(text: &str) -> bool {
    let text = text.trim();
    if !text.chars().any(char::is_alphabetic) {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    !(!text.contains(char::is_whitespace)
        && (lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("10.")
            || lower.ends_with(".pdf")))
}

fn has_two_excerpts(material: &str) -> bool {
    let mut offset = 0;
    for line in material.split_inclusive('\n') {
        if line.trim() == "---"
            && has_excerpt(&material[..offset])
            && has_excerpt(&material[offset + line.len()..])
        {
            return true;
        }
        offset += line.len();
    }
    false
}

pub(super) async fn handle(
    agent: &DesktopAgent<'_>,
    question: &str,
    request_id: Option<&str>,
    command: PaperCommand<'_>,
) -> Result<ChatTurn, String> {
    if models::contains_provider_key(question) {
        return Err("输入包含模型凭据，请移除后再发送。".into());
    }
    match command {
        PaperCommand::Read { .. } => read(agent, question, request_id).await,
        PaperCommand::PubMedSearch(query) => {
            fetch_pubmed(agent, question, "PubMed · 检索书目", pubmed::search(query)).await
        }
        PaperCommand::PubMedAbstract(pmid) => {
            fetch_pubmed(
                agent,
                question,
                "PubMed · 读取摘要",
                pubmed::abstract_by_pmid(pmid),
            )
            .await
        }
    }
}

async fn read(
    agent: &DesktopAgent<'_>,
    question: &str,
    request_id: Option<&str>,
) -> Result<ChatTurn, String> {
    let (skill, material) = paper_skills::parse(question).ok_or("未找到对应的内置论文技能。")?;
    if skill.command == "论文对读" && !has_two_excerpts(material) {
        return Err("请粘贴两篇论文的原文片段或摘要，中间用单独一行 --- 分隔。".into());
    }
    if !has_excerpt(material) {
        return Err(format!(
            "请在「{}：」之后粘贴论文原文片段或摘要。",
            skill.command
        ));
    }
    let id = request_id.ok_or("论文解读需要有效请求编号，请重新发送。")?;
    let _running = agent.store.start_review(id)?;
    let binding = json!([skill.name, agent.console.project, agent.model_selection]).to_string();
    let (revision, mut chat) = agent.store.load().await?;
    if let Some(prior) = chat.cached_review(id, &binding, question)? {
        return Ok(prior);
    }
    let selected = agent.store.model_for_turn(agent.model_selection).await?;
    if selected.provider == ModelProvider::Local {
        return Err("请在对话框选择已配置的模型，再发送论文材料进行解读。".into());
    }
    let run =
        AgentRun::single_decision(settings::for_review(agent.store, agent.max_iterations).await?);
    let op = agent.console.start(Source::Research, skill.title)?;
    let answer = models::read_paper(
        &selected,
        skill.command,
        skill.instructions,
        material,
        || agent.report_progress(&run, Phase::Thinking),
    )
    .await;
    op.finish(answer.as_deref().map_err(String::as_str));
    let turn = chat.record_paper_reading(
        id,
        binding,
        question,
        ResearchOutcome {
            run,
            answer: answer?,
            source_urls: Vec::new(),
        },
    );
    // Hold the in-flight request through the revision-checked write.
    agent.store.save(revision, chat).await?;
    Ok(turn)
}

async fn fetch_pubmed(
    agent: &DesktopAgent<'_>,
    question: &str,
    label: &str,
    fetch: impl std::future::Future<Output = Result<String, String>>,
) -> Result<ChatTurn, String> {
    let (revision, mut chat) = agent.store.load().await?;
    let op = agent.console.start(Source::Research, label)?;
    let answer = fetch.await;
    op.finish(answer.as_deref().map_err(String::as_str));
    let turn = chat.record_research(question, answer?);
    agent.store.save(revision, chat).await?;
    Ok(turn)
}

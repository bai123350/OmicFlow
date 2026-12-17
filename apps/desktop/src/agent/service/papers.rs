use super::DesktopAgent;
use crate::{
    models::{self, catalog::ModelProvider, ModelSelection, PaperMaterial},
    research::{
        citation_evidence,
        extensions::ExtensionPreferences,
        paper_skills::{BuiltinSkill, PAPER_SKILLS},
        pubmed,
    },
    servers::local_console::Source,
};
use kagent_core::{
    agent::{
        research::{self, PaperCommand},
        research_loop::{
            AgentRun, AgentSettings, DatabaseSearch, Phase, PubmedBibliography, PubmedSource,
            ResearchOutcome, ResearchToolActivity, ResearchToolStatus, SearchKind, SourceEvidence,
            SourceProviders,
        },
    },
    chat::{ChatTurn, Conversation},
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

fn screening_input(input: &str) -> Result<(&str, &str), String> {
    let mut offset = 0;
    for line in input.split_inclusive('\n') {
        if line.trim() == "---" {
            let criteria = input[..offset].trim();
            let material = input[offset + line.len()..].trim();
            if has_excerpt(criteria) && has_excerpt(material) {
                return Ok((criteria, material));
            }
            break;
        }
        offset += line.len();
    }
    Err("请先粘贴筛选标准，再用单独一行 --- 分隔，并粘贴论文摘要或原文。".into())
}

pub(super) fn screening_available(question: &str, material: &str) -> bool {
    let head = research::paper_material(question).map_or(question, |(head, _)| head);
    ["筛选", "纳入", "排除"]
        .iter()
        .any(|word| head.contains(word))
        && screening_input(material).is_ok()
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
        PaperCommand::Read { command, material } => {
            let skill = PAPER_SKILLS
                .iter()
                .find(|s| s.command == command)
                .ok_or("未找到对应的内置论文技能。")?;
            read(
                agent,
                question,
                request_id,
                skill,
                PaperMaterial::Supplied(material),
                None,
            )
            .await
        }
        PaperCommand::PubMedSearch(query) => {
            let query = pubmed::Query::new(query);
            let input = query
                .as_ref()
                .map(|query| query.input())
                .unwrap_or_default();
            fetch_pubmed(
                agent,
                question,
                request_id,
                "PubMed · 检索书目",
                &input,
                async {
                    let query = query?;
                    let mut search = DatabaseSearch::planned("pubmed", "PubMed", SearchKind::Topic);
                    search.begin_batch(1, query.terms(), None);
                    let result = crate::servers::local_console::trace::topic_query(
                        &mut search,
                        pubmed::search(&query),
                    )
                    .await?;
                    let text = result.display(&query);
                    let no_matches = result.articles.is_empty();
                    let source_urls = result
                        .articles
                        .iter()
                        .flat_map(pubmed::Evidence::source_urls)
                        .collect();
                    let source_evidence = result
                        .articles
                        .iter()
                        .enumerate()
                        .map(|(i, article)| citation_evidence::pubmed_source(i + 1, article))
                        .collect();
                    let sources = result
                        .articles
                        .into_iter()
                        .enumerate()
                        .map(|(index, article)| PubmedSource {
                            id: index + 1,
                            pmid: article.id,
                        })
                        .collect();
                    Ok(PubmedResult {
                        text,
                        followup_material: None,
                        no_matches,
                        bibliography: Some((search, sources)),
                        source_urls,
                        source_evidence,
                    })
                },
            )
            .await
        }
        PaperCommand::PubMedAbstract(pmid) => {
            fetch_pubmed(
                agent,
                question,
                request_id,
                "PubMed · 读取摘要",
                &format!("PMID · {pmid}"),
                async {
                    let article = pubmed::abstract_by_pmid(pmid).await?;
                    Ok(PubmedResult {
                        text: article.display_abstract(None),
                        followup_material: article.followup_material(None),
                        no_matches: article.text.is_none(),
                        bibliography: None,
                        source_urls: article.source_urls().collect(),
                        source_evidence: Vec::new(),
                    })
                },
            )
            .await
        }
    }
}

pub(super) fn model_material<'a>(
    question: &'a str,
    chat: &'a Conversation,
    project: Option<&str>,
) -> Option<PaperMaterial<'a>> {
    if let Some((_, body)) = research::pasted_paper_request(question) {
        return has_excerpt(body).then_some(PaperMaterial::Supplied(body));
    }
    research::refers_to_paper(question)
        .then(|| remembered_paper(chat, project))
        .flatten()
}

fn remembered_paper<'a>(
    chat: &'a Conversation,
    project: Option<&str>,
) -> Option<PaperMaterial<'a>> {
    if let Some((material, abstract_start)) = chat.pubmed_paper_source(project) {
        return Some(PaperMaterial::Pubmed {
            material,
            abstract_start,
        });
    }
    chat.paper_source(project).map(PaperMaterial::Supplied)
}

pub(super) fn binding(
    agent: &DesktopAgent<'_>,
    skill: &BuiltinSkill,
    selected: &ModelSelection,
) -> String {
    json!([skill.name, agent.console.project, selected]).to_string()
}

pub(super) async fn read(
    agent: &DesktopAgent<'_>,
    question: &str,
    request_id: Option<&str>,
    skill: &BuiltinSkill,
    supplied: PaperMaterial<'_>,
    planned: Option<(i64, &ModelSelection, AgentSettings)>,
) -> Result<ChatTurn, String> {
    if models::contains_provider_key(question) {
        return Err("输入包含模型凭据，请移除后再发送。".into());
    }
    let _running = request_id
        .map(|id| agent.store.start_review(id))
        .transpose()?;
    let (revision, mut chat) = agent.store.load().await?;
    if planned.is_some_and(|(initial, _, _)| initial != revision) {
        return Err("对话已更新，请确认论文材料后重新发送。".into());
    }
    if !ExtensionPreferences::load(agent.store)
        .await?
        .enabled(skill.name)
    {
        return Err(format!(
            "「{}」已关闭，可在设置的 Skills 页面启用。",
            skill.title
        ));
    }
    let expected = planned
        .map(|(_, selected, _)| selected)
        .or(agent.model_selection);
    let selected = agent.store.model_for_turn(expected).await?;
    let binding = binding(agent, skill, &selected);
    if let Some(id) = request_id {
        if let Some(prior) = chat.cached_review(id, &binding, question)? {
            return Ok(prior);
        }
    }
    let paper = if supplied.text().is_empty()
        && research::paper_command(question).is_none()
        && research::refers_to_paper(question)
    {
        remembered_paper(&chat, agent.console.project).unwrap_or(supplied)
    } else {
        supplied
    };
    if paper.text().len() > research::MAX_PAPER_MATERIAL_BYTES {
        return Err("论文材料单次最多 16 KiB，请分段粘贴与问题有关的原文。".into());
    }
    let (criteria, paper) = if skill.command == research::PAPER_SCREENING_COMMAND {
        let (criteria, excerpt) = screening_input(paper.text())?;
        (Some(criteria), PaperMaterial::Supplied(excerpt))
    } else {
        (None, paper)
    };
    let material = paper.text();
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
    if selected.provider == ModelProvider::Local {
        return Err("请在对话框选择已配置的模型，再发送论文材料进行解读。".into());
    }
    let settings = match planned {
        Some((_, _, settings)) => settings,
        None => agent.run_settings().await?,
    };
    let mut run = AgentRun::single_decision(settings);
    if planned.is_some() {
        if run.max_iterations < 2 {
            return Err("当前轮数预算只够选择技能，执行阅读需要至少两轮。".into());
        }
        run.iterations = 2;
    }
    let op = agent.console.start(Source::Skill, skill.title)?;
    let on_send = || agent.report_progress(&run, Phase::Thinking, None);
    let answer = if let Some(criteria) = criteria {
        models::screen_paper(&selected, skill.instructions, criteria, material, on_send).await
    } else {
        models::read_paper(
            &selected,
            skill.command,
            skill.instructions,
            paper,
            research::paper_command(question)
                .is_none()
                .then(|| research::paper_material(question).map_or(question, |(head, _)| head)),
            on_send,
        )
        .await
    };
    op.finish(answer.as_deref().map_err(String::as_str));
    let from_pubmed = matches!(paper, PaperMaterial::Pubmed { .. });
    let material = material.to_owned();
    let turn = chat.record_paper_reading(
        id,
        binding,
        question,
        ResearchOutcome {
            run,
            answer: answer?,
            source_urls: Vec::new(),
            research_tool: None,
        },
    );
    if from_pubmed {
        chat.remember_pubmed_paper_source(agent.console.project, material);
    } else {
        chat.remember_paper_source(agent.console.project, material);
    }
    // Hold the in-flight request through the revision-checked write.
    agent.store.save(revision, chat).await?;
    Ok(turn)
}

struct PubmedResult {
    text: String,
    followup_material: Option<String>,
    no_matches: bool,
    bibliography: Option<(DatabaseSearch, Vec<PubmedSource>)>,
    source_urls: Vec<String>,
    source_evidence: Vec<SourceEvidence>,
}

async fn fetch_pubmed(
    agent: &DesktopAgent<'_>,
    question: &str,
    request_id: Option<&str>,
    label: &str,
    input: &str,
    fetch: impl std::future::Future<Output = Result<PubmedResult, String>>,
) -> Result<ChatTurn, String> {
    if !ExtensionPreferences::load(agent.store)
        .await?
        .enabled("pubmed")
    {
        return Err("PubMed 已关闭，可在设置的 MCP 页面启用。".into());
    }
    let _running = request_id
        .map(|id| agent.store.start_review(id))
        .transpose()?;
    let (revision, mut chat) = agent.store.load().await?;
    let receipt = request_id.map(|id| (id, json!(["pubmed", agent.console.project]).to_string()));
    if let Some((id, binding)) = &receipt {
        if let Some(prior) = chat.cached_review(id, binding, question)? {
            return Ok(prior);
        }
    }
    let op = agent.console.start(Source::Research, label)?;
    if !input.chars().any(char::is_control) {
        op.append(input);
    }
    let result = match fetch.await {
        Ok(result) => {
            if result.no_matches {
                op.no_results(&result.text);
            } else {
                op.finish(Ok(&result.text));
            }
            result
        }
        Err(error) => {
            op.finish(Err(&error));
            return Err(error);
        }
    };
    let activity = result.bibliography.map(|(mut search, sources)| {
        search.page(sources.len());
        let bibliography = PubmedBibliography::new(agent.console.project, sources);
        let source_providers: Vec<_> = bibliography
            .iter()
            .flat_map(|bib| &bib.sources)
            .map(|row| SourceProviders::single(row.id, "pubmed"))
            .collect();
        search.added = source_providers.len();
        ResearchToolActivity {
            database_searches: vec![search],
            source_providers,
            label: label.into(),
            status: if result.no_matches {
                ResearchToolStatus::NoResults
            } else {
                ResearchToolStatus::Succeeded
            },
            pubmed_bibliography: bibliography,
            pubmed_read: None,
            dataset_search: None,
            can_continue: false,
            continuation_project: None,
            source_relations: Vec::new(),
            synthesis_sources: None,
            source_evidence: citation_evidence::receipt(
                agent.console.project,
                result.source_evidence,
            ),
        }
    });
    let generated =
        (receipt.is_none() && activity.is_some()).then(|| uuid::Uuid::new_v4().to_string());
    let receipt = receipt.or_else(|| {
        generated
            .as_deref()
            .map(|id| (id, json!(["pubmed", agent.console.project]).to_string()))
    });
    let turn =
        chat.record_pubmed_result(receipt, question, result.text, result.source_urls, activity);
    if let Some(material) = result.followup_material {
        chat.remember_pubmed_paper_source(agent.console.project, material);
    }
    agent.store.save(revision, chat).await?;
    Ok(turn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_saved_pubmed_receipt_can_supply_a_trimmable_abstract() {
        let material = "PubMed 文献摘要\n题名\nPMID 123\n\n摘要正文。";
        let project = Some("论文项目");
        let question = "这篇论文报告了什么？";
        let mut chat = Conversation::default();
        chat.remember_pubmed_paper_source(project, material.into());
        let saved = serde_json::to_value(&chat).unwrap();
        let restored: Conversation = serde_json::from_value(saved.clone()).unwrap();
        assert!(matches!(
            model_material(question, &restored, project),
            Some(PaperMaterial::Pubmed { .. })
        ));
        assert!(model_material(question, &restored, Some("其他项目")).is_none());
        assert!(matches!(
            model_material(
                &format!("这篇论文报告了什么：{material}"),
                &restored,
                project
            ),
            Some(PaperMaterial::Supplied(_))
        ));

        let mut old = saved;
        old["paper_source"]
            .as_object_mut()
            .unwrap()
            .remove("pubmed_abstract_start");
        let restored: Conversation = serde_json::from_value(old).unwrap();
        assert!(matches!(
            model_material(question, &restored, project),
            Some(PaperMaterial::Supplied(_))
        ));
        chat.remember_paper_source(project, material.into());
        assert!(matches!(
            model_material(question, &chat, project),
            Some(PaperMaterial::Supplied(_))
        ));
    }
}

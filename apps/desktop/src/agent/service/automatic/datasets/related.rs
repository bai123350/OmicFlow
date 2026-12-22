//! Resolve a new dataset search from a public search already carried out.
//! Never construct repository queries from model text, paper titles or chat.
use super::*;
use crate::{
    agent::service::source_followup::active_origin,
    projects::literature_summary::reference_sources, session_context,
};
use kagent_core::{
    agent::{research_loop::BatchResult, AgentServices},
    chat::{Action, ResearchFocus},
};

// A paper search may have several indexes, subquestions or reformulations.
// Only an unambiguous successful public query is a reusable topic.
fn literature_topic(turn: &ChatTurn) -> Option<&str> {
    let tool = turn.research_tool.as_ref()?;
    if tool.dataset_search.is_some() || tool.status == ResearchToolStatus::Stopped {
        return None;
    }
    let mut found: Option<&str> = None;
    for search in tool
        .database_searches
        .iter()
        .filter(|s| s.kind == SearchKind::Topic)
    {
        if search.omitted_batches != 0
            || search.partial_history
            || !(search.database == "pubmed"
                || sources::find(&search.database)
                    .is_some_and(|s| !is_repository(s.id) && sources::supports_paging(s)))
        {
            return None;
        }
        for batch in &search.batches {
            if !matches!(batch.result, BatchResult::Succeeded { .. }) {
                continue;
            }
            let query = batch.query.trim();
            if found.is_some_and(|q| !q.eq_ignore_ascii_case(query))
                || query.contains(['〔', '〕'])
                || topics::split(query) != [query]
                || topics::named_repository(query).is_some()
            {
                return None;
            }
            found = Some(query);
        }
    }
    found
}

fn selected_group(task: &DatasetSearch, selected: Option<&[usize]>) -> Option<usize> {
    let Some(ids) = selected else {
        return (task.groups.len() == 1).then_some(0);
    };
    let mut matching = task
        .groups
        .iter()
        .enumerate()
        .filter(|(_, group)| !ids.is_empty() && ids.iter().all(|id| group.ids.contains(id)));
    let (index, _) = matching.next()?;
    matching.next().is_none().then_some(index)
}

pub(in crate::agent::service) async fn try_related(
    agent: &DesktopAgent<'_>,
    question: &str,
    request_id: Option<&str>,
) -> Result<Option<ChatTurn>, String> {
    let subject = topics::related_subject(question);
    let ordinal = topics::direction(subject.unwrap_or(question));
    if subject.is_none() && ordinal.is_none() {
        return Ok(None);
    }
    let depth = session_context::dialogue();
    agent.store.verify_session(agent.session_id).await?;
    let (revision, chat) = agent.store.load().await?;
    let Some((history, index)) = active_origin(agent, &chat, depth).await? else {
        return Ok(None);
    };
    let turn = &history.history()[index];
    let project = agent.console.project;
    let focus = chat
        .research_focus()
        .filter(|f| turn.request_id.as_ref() == Some(&f.origin));
    let request = if subject.is_some() {
        question
    } else {
        // Bare ordinals answer only our own immediately preceding question.
        let Some(last) = chat.history().last().filter(|t| {
            t.action == Action::Clarify
                && t.mode == "local"
                && focus.is_some_and(|f| f.awaiting_clarification)
                && topics::related_subject(&t.user).is_some()
        }) else {
            return Ok(None);
        };
        &last.user
    };
    let model = agent.store.model_for_turn(agent.model_selection).await?;
    if let Some(id) = request_id {
        if let Some(prior) = chat.cached_review(id, &binding(agent, &model), question)? {
            return Ok(Some(prior));
        }
    }
    if !turn.source_urls.is_empty() && reference_sources(&history, turn, project).is_none() {
        return Err("无法核对上次检索的记录，请写明本次要查的公开主题。".into());
    }
    let saved = task(turn);
    let label = if let Some(task) = &saved {
        let index = ordinal
            .map(|n| n - 1)
            .or_else(|| selected_group(task, focus.and_then(|f| f.selection.as_deref())));
        let Some(group) = index.and_then(|i| task.groups.get(i)) else {
            if subject.is_none() {
                return Err(format!(
                    "上次检索只有 {} 个方向，请按原方向编号选择。",
                    task.groups.len()
                ));
            }
            let choices = task
                .groups
                .iter()
                .enumerate()
                .map(|(i, g)| format!("第 {} 个方向「{}」", i + 1, g.label))
                .collect::<Vec<_>>()
                .join("、");
            let mut chat = chat.clone();
            let turn = chat.apply(
                kagent_core::chat::Plan {
                    action: Action::Clarify,
                    host: None,
                    metric: None,
                    order: None,
                    message: Some(format!(
                        "想按哪个方向找数据集？上次检索有{choices}。可以直接回复「第 1 个方向」。"
                    )),
                },
                question,
                &Default::default(),
                "local",
            )?;
            chat.bind_latest_dialogue(agent.dialogue_scope(question));
            if let Some(focus) = focus {
                chat.set_research_focus(ResearchFocus {
                    awaiting_clarification: true,
                    ..focus.clone()
                });
            }
            agent.store.save(revision, chat).await?;
            return Ok(Some(turn));
        };
        group.label.as_str()
    } else if let Some(query) = literature_topic(turn).filter(|_| ordinal.is_none()) {
        query
    } else {
        return Ok(None);
    };
    let named = topics::named_repository(request).or_else(|| saved.as_ref()?.repository.as_deref());
    let preferences = ExtensionPreferences::load(agent.store).await?;
    let catalog = Catalog::load(project, &preferences, agent.store).await;
    let source = catalog
        .sources
        .iter()
        .copied()
        .find(|s| is_repository(s.id) && named.is_none_or(|id| id == s.id))
        .ok_or("请在设置的连接中启用所需的数据集来源。")?;
    let call = Call::Source(source, label, PublicationYears::default());
    let mut plan = Plan::new(
        &catalog,
        request,
        Some(&call),
        coverage::from_question(request, false),
    )?
    .ok_or("请写明本次需要的数据集主题。")?;
    if named.is_some() {
        plan.repositories.truncate(1);
        plan.repository = Some(source.id.into());
    }
    if saved.as_ref().is_some_and(|t| t.omics) {
        plan.omics = true;
        plan.topics[0].single_cell_omics = topics::english(label) == Some("single-cell");
    }
    resume::run_plan(
        agent,
        question,
        request_id,
        revision,
        (&catalog, &model),
        plan,
        false,
    )
    .await
}

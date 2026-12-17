//! A quantity refinement applies to the saved search, not to a projection
//! (one link or a table) the user happened to request after the search.
use super::*;
use crate::{
    agent::service::source_followup::replay_in_project,
    projects::literature_summary::{belongs_to_project, reference_sources},
    session_context,
};
use kagent_core::{
    agent::research_loop::BatchResult,
    chat::{Action, Conversation},
};

/// Before typed groups were saved, the host wrote the directions immediately
/// before the numbered bibliography. Recover IDs only for topics independently
/// extracted from the original public request. Never use answer text as a query.
fn legacy(turn: &ChatTurn) -> Option<DatasetSearch> {
    let query = topics::explicit_topic(&turn.user)?;
    let mut groups = Vec::new();
    let summary = turn.answer.split("\n\n来源\n\n").next()?;
    for label in topics::split(query) {
        let line = summary
            .lines()
            .filter_map(|s| s.strip_prefix("- "))
            .filter_map(|s| s.strip_prefix(label))
            .find(|s| s.starts_with(['（', ' ']))?;
        let ids = line
            .split_whitespace()
            .filter_map(|s| s.strip_prefix('[')?.strip_suffix(']')?.parse().ok())
            .collect();
        groups.push(DatasetGroup {
            label: label.into(),
            ids,
            next_datacite_page: 0,
        });
    }
    Some(DatasetSearch {
        groups,
        repository: coverage::named_sources(&turn.user)
            .next()
            .map(str::to_owned),
        omics: turn.user.contains("组学"),
        minimum: None,
        per_topic: false,
    })
}

pub(in crate::agent::service) fn task(turn: &ChatTurn) -> Option<DatasetSearch> {
    let tool = turn.research_tool.as_ref()?;
    if tool.label != "数据集检索"
        || turn.mode == "replay"
        || tool.status == ResearchToolStatus::Stopped
    {
        return None;
    }
    let task = tool.dataset_search.clone().or_else(|| legacy(turn))?;
    // Both the planner and the model may only see public topics, even for
    // restored or imported conversations.
    task.groups
        .iter()
        .all(|group| {
            topics::split(&group.label) == [group.label.as_str()]
                && coverage::named_sources(&group.label).next().is_none()
        })
        .then_some(task)
}

fn restore(
    chat: &Conversation,
    turn: &ChatTurn,
    project: Option<&str>,
    catalog: &Catalog,
    goal: quota::Quota,
    inherit: bool,
) -> Option<Plan> {
    let tool = turn.research_tool.as_ref()?;
    let saved = task(turn)?;
    let mut previous = Vec::new();
    if !turn.source_urls.is_empty() {
        for row in reference_sources(chat, turn, project)? {
            let providers = &tool
                .source_providers
                .iter()
                .find(|p| p.id == row.id)?
                .providers;
            if providers.is_empty()
                || !providers.iter().all(|id| is_repository(id))
                || row.urls.len() != 1
                || row.level != "目录元数据"
            {
                return None;
            }
            previous.push(Evidence {
                providers: providers.clone(),
                bibliography: Default::default(),
                wisp_study: None,
                identity_urls: Vec::new(),
                pmid: None,
                locator: row.details,
                level: row.level,
                title: row.title,
                text: None,
                urls: row.urls,
            });
        }
    }
    let mut topics = Vec::new();
    let mut assigned = std::collections::HashSet::new();
    let legacy = tool.dataset_search.is_none();
    for group in saved.groups {
        let mut unique = std::collections::HashSet::new();
        if group
            .ids
            .iter()
            .any(|id| !(1..=previous.len()).contains(id) || !unique.insert(*id))
        {
            return None;
        }
        assigned.extend(unique);
        let mut part = Topic {
            single_cell_omics: saved.omics && topics::english(&group.label) == Some("single-cell"),
            label: group.label,
            ids: group.ids,
            next_datacite_page: group.next_datacite_page,
            ..Default::default()
        };
        if let Some(english) = topics::english(&part.label) {
            part.terms = english.into();
            if legacy {
                let query = part.query(&SOURCES[0]);
                if tool
                    .database_searches
                    .iter()
                    .filter(|s| s.database == "datacite")
                    .flat_map(|s| &s.batches)
                    .any(|batch| {
                        batch.page == 1
                            && batch.query == query
                            && matches!(batch.result, BatchResult::Succeeded { returned: 5 })
                    })
                {
                    part.next_datacite_page = 1;
                }
            }
        }
        topics.push(part);
    }
    if topics.is_empty() || assigned.len() != previous.len() {
        return None;
    }
    let repositories = catalog
        .sources
        .iter()
        .copied()
        .filter(|s| is_repository(s.id) && saved.repository.as_deref().is_none_or(|id| id == s.id))
        .collect();
    Some(Plan {
        topics,
        repositories,
        maximum: usize::MAX,
        minimum: Some(goal.count),
        per_topic: goal.per_topic || saved.per_topic || inherit,
        repository: saved.repository,
        omics: saved.omics,
        previous,
        searches: tool.database_searches.clone(),
    })
}

pub(in crate::agent::service) async fn try_extend(
    agent: &DesktopAgent<'_>,
    question: &str,
    request_id: Option<&str>,
) -> Result<Option<ChatTurn>, String> {
    let Some(goal) = quota::parse(question).filter(|q| q.search.is_none()) else {
        return Ok(None);
    };
    let depth = session_context::dialogue();
    if depth == 0 {
        return Ok(None);
    }
    agent.store.verify_session(agent.session_id).await?;
    let (revision, chat) = agent.store.load().await?;
    let project = agent.console.project;
    let model = agent.store.model_for_turn(agent.model_selection).await?;
    if let Some(id) = request_id {
        if let Some(turn) = chat.cached_review(id, &binding(agent, &model), question)? {
            return Ok(Some(turn));
        }
    }
    // Permit corrections of an earlier clarification, but never carry a
    // dataset request across a new research task or an unrelated conversation.
    let mut inherit = false;
    let mut recent = chat.history().iter().rev().take(depth);
    let anchor = recent.find(|turn| {
        if matches!(turn.action, Action::Discuss | Action::Clarify) {
            if let Some(q) = quota::parse(&turn.user) {
                inherit |= q.per_topic;
                return false;
            }
        }
        true
    });
    let Some(anchor) = anchor else {
        return Ok(None);
    };
    if !(replay_in_project(&chat, anchor, project)
        || (belongs_to_project(&chat, anchor, project) && task(anchor).is_some()))
    {
        return Ok(None);
    }
    let is_origin = |t: &&ChatTurn| t.mode != "replay" && t.research_tool.is_some();
    let archive;
    let history = if chat.history().iter().rev().find(is_origin).is_none() {
        archive = agent.store.active_transcript(agent.session_id).await?;
        &archive
    } else {
        &chat
    };
    let Some(turn) = history.history().iter().rev().find(is_origin) else {
        return Ok(None);
    };
    if !belongs_to_project(history, turn, project)
        || anchor
            .source_urls
            .iter()
            .any(|url| !turn.source_urls.contains(url))
    {
        return Ok(None);
    }
    let preferences = ExtensionPreferences::load(agent.store).await?;
    let catalog = Catalog::load(project, &preferences, agent.store).await;
    let Some(plan) = restore(history, turn, project, &catalog, goal, inherit) else {
        return Ok(None);
    };
    let settings = agent.run_settings().await?;
    let run = AgentRun {
        iterations: 0,
        max_search_pages: settings.max_search_pages,
        max_context_sources: settings.max_context_sources,
        ..AgentRun::single_decision(settings)
    };
    Box::pin(execute(
        agent,
        &catalog,
        Request {
            question,
            id: request_id,
            revision,
            model: &model,
            run,
            tool: None,
            skill: None,
            survey: false,
            secondary_index: None,
            subquestions: Vec::new(),
            resume: None,
            continue_from: None,
            dataset_plan: Some(plan),
            requested_on: local_today(),
        },
    ))
    .await
    .map(Some)
}

//! Reuse the saved public directions. Quantity refinements keep the search
//! state, whereas an explicit repository change starts a new bibliography.
use super::*;
use crate::{
    agent::service::source_followup::active_origin,
    projects::literature_summary::reference_sources, session_context,
};
use kagent_core::{
    agent::research_loop::BatchResult,
    chat::{Action, Conversation},
};

enum Change<'a> {
    Quota(quota::Quota<'a>),
    Repository(&'static sources::Source),
}

// Only consume an explicit instruction to search again, with no topic,
// conditions or links. The source name alone cannot authorize a search.
pub(in crate::agent::service::automatic) fn repository_change(
    question: &str,
) -> Option<&'static sources::Source> {
    if question.chars().any(char::is_control) {
        return None;
    }
    let compact = question.to_ascii_lowercase().replace(' ', "");
    let text = compact.trim_end_matches(['。', '！', '!']);
    let text = text.strip_prefix("请").unwrap_or(text);
    let text = text.strip_prefix("帮我").unwrap_or(text);
    let rest = ["换到", "换用", "改用", "换成", "用", "在", "去"]
        .into_iter()
        .find_map(|prefix| text.strip_prefix(prefix))?;
    let name = [
        "重新检索",
        "重新查找",
        "重新搜索",
        "重新查",
        "重新找",
        "再查一次",
        "再找一次",
        "重查",
        "再查",
        "再找",
    ]
    .into_iter()
    .find_map(|suffix| rest.strip_suffix(suffix))?;
    let id = match name.strip_suffix('上').unwrap_or(name) {
        "ncbi" | "ncbigeo" => "geo",
        name => name,
    };
    SOURCES.iter().find(|s| s.id == id)
}

fn requery(saved: DatasetSearch, source: &'static sources::Source) -> Plan {
    let target = match (saved.per_topic, saved.minimum) {
        (true, Some(n)) => Target::Each(n),
        (false, Some(n)) => Target::Total(n),
        (true, None) => saved
            .groups
            .iter()
            .map(|g| g.minimum)
            .collect::<Option<Vec<_>>>()
            .map(Target::Groups)
            .unwrap_or(Target::Discover),
        _ => Target::Discover,
    };
    Plan {
        topics: saved
            .groups
            .into_iter()
            .map(|g| Topic {
                single_cell_omics: saved.omics && topics::english(&g.label) == Some("single-cell"),
                label: g.label,
                ..Default::default()
            })
            .collect(),
        repositories: vec![source],
        cursor: None,
        maximum: usize::MAX,
        target,
        repository: Some(source.id.into()),
        omics: saved.omics,
        previous: Vec::new(),
        searches: Vec::new(),
    }
}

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
            datacite_query: None,
            minimum: None,
        });
    }
    Some(DatasetSearch {
        groups,
        records: None,
        cursor: None,
        repository: topics::named_repository(&turn.user).map(str::to_owned),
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
                && topics::named_repository(&group.label).is_none()
        })
        .then_some(task)
}

fn restore(
    chat: &Conversation,
    turn: &ChatTurn,
    saved: DatasetSearch,
    project: Option<&str>,
    catalog: &Catalog,
    goal: quota::Quota,
    prior_scope: quota::Scope,
) -> Option<Plan> {
    let tool = turn.research_tool.as_ref()?;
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
    let target = Target::resolve(goal, prior_scope, Some(&saved), previous.len())?;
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
            ..Default::default()
        };
        if let Some(english) = topics::english(&part.label) {
            part.terms = english.into();
        }
        let page = if legacy { 1 } else { group.next_datacite_page };
        if page > 0 {
            // A page number is meaningful only for the exact, unfiltered
            // query that produced it. Never interpolate imported search text
            // into DataCite field syntax or translate it again at this offset.
            let controlled = !part.terms.is_empty();
            let saved_query = group.datacite_query.as_deref();
            let query = if controlled {
                part.query(&SOURCES[0])
            } else {
                let local = pubmed::Query::new(&part.label).ok()?;
                saved_query
                    .filter(|q| local.needs_translation() && pubmed::valid_search_terms(q))
                    .unwrap_or(local.terms())
                    .to_owned()
            };
            let verified = saved_query.is_none_or(|q| q == query)
                && tool.database_searches.iter()
                    .filter(|s| s.database == "datacite")
                    .flat_map(|s| &s.batches)
                    .any(|batch| {
                        batch.page == u64::from(page)
                            && batch.query == query
                            && batch.filters.is_none()
                            && matches!(batch.result, BatchResult::Succeeded { returned } if !legacy || returned == 5)
                    });
            if verified {
                part.next_datacite_page = page;
                if !controlled {
                    part.terms = query;
                }
            }
        }
        topics.push(part);
    }
    if topics.is_empty() || assigned.len() != previous.len() {
        return None;
    }
    let mut repositories: Vec<_> = catalog
        .sources
        .iter()
        .copied()
        .filter(|s| is_repository(s.id) && saved.repository.as_deref().is_none_or(|id| id == s.id))
        .collect();
    // A changed goal can make completed groups eligible again. Resume the
    // exact queue only when the original goal and repository are still valid.
    let same_goal = goal.quantity == quota::Quantity::Continue
        || match &target {
            Target::Each(n) => saved.per_topic && saved.minimum == Some(*n),
            Target::Total(n) => !saved.per_topic && saved.minimum == Some(*n),
            _ => false,
        };
    let cursor = saved
        .cursor
        .filter(|cursor| {
            let mut seen = std::collections::HashSet::new();
            same_goal
                && turn
                    .agent_run
                    .as_ref()
                    .is_some_and(|run| run.stop_reason == StopReason::SearchPageLimit)
                && !cursor.pending.is_empty()
                && cursor.outcomes.len() == topics.len()
                && cursor.pending.iter().all(|&(index, stale)| {
                    index < topics.len()
                        && seen.insert(index)
                        && (stale == 0
                            || (cursor.repository == "datacite"
                                && stale < MAX_STALE_PAGES
                                && topics[index].next_datacite_page > 0))
                })
        })
        .and_then(|cursor| {
            let start = repositories
                .iter()
                .position(|source| source.id == cursor.repository)?;
            repositories.drain(..start);
            for (topic, &outcome) in topics.iter_mut().zip(&cursor.outcomes) {
                topic.outcome = outcome;
            }
            Some(cursor)
        });
    Some(Plan {
        topics,
        repositories,
        cursor,
        maximum: usize::MAX,
        target,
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
    let change = if let Some(source) = repository_change(question) {
        Change::Repository(source)
    } else if let Some(goal) = quota::parse(question).filter(|q| q.search.is_none()) {
        Change::Quota(goal)
    } else {
        return Ok(None);
    };
    let switching = matches!(change, Change::Repository(_));
    let result = extend(agent, question, request_id, change, None).await?;
    if result.is_none() && switching {
        return Err("当前没有可沿用的数据集检索方向。请写明公开主题和数据集来源。".into());
    }
    Ok(result)
}

pub(in crate::agent::service) async fn proposed_extension(
    agent: &DesktopAgent<'_>,
    question: &str,
    request_id: Option<&str>,
    origin: &str,
    revision: i64,
    proposal: models::DatasetGoal,
) -> Result<ChatTurn, String> {
    let goal = quota::validated(question, proposal)
        .ok_or("无法从本轮请求核对补查的数量和范围，本次未联网检索。")?;
    extend(
        agent,
        question,
        request_id,
        Change::Quota(goal),
        Some((origin, revision)),
    )
    .await?
    .ok_or_else(|| "原检索范围已变化，请重新选择要补查的清单。".into())
}

async fn extend(
    agent: &DesktopAgent<'_>,
    question: &str,
    request_id: Option<&str>,
    change: Change<'_>,
    expected: Option<(&str, i64)>,
) -> Result<Option<ChatTurn>, String> {
    let depth = session_context::dialogue();
    if depth == 0 {
        return Ok(None);
    }
    agent.store.verify_session(agent.session_id).await?;
    let (revision, chat) = agent.store.load().await?;
    let project = agent.console.project;
    let Some((history, index)) = active_origin(agent, &chat, depth).await? else {
        return Ok(None);
    };
    let turn = &history.history()[index];
    let Some(saved) = task(turn) else {
        return Ok(None);
    };
    if expected.is_some_and(|(origin, version)| {
        version != revision || turn.request_id.as_deref() != Some(origin)
    }) {
        return Ok(None);
    }
    let model = agent.store.model_for_turn(agent.model_selection).await?;
    if let Some(id) = request_id {
        if let Some(turn) = chat.cached_review(id, &binding(agent, &model), question)? {
            return Ok(Some(turn));
        }
    }
    // A short correction may clarify an older request whose scope did not
    // yet become part of a search. The shared resolver validates the origin.
    let prior_scope = history.history()[index + 1..]
        .iter()
        .rev()
        .take(depth)
        .take_while(|t| matches!(t.action, Action::Discuss | Action::Clarify))
        .map_while(|t| quota::parse(&t.user))
        .find(|q| q.search.is_none() && q.scope != quota::Scope::Inherit)
        .map_or(quota::Scope::Inherit, |q| q.scope);
    let preferences = ExtensionPreferences::load(agent.store).await?;
    let catalog = Catalog::load(project, &preferences, agent.store).await;
    let plan = match change {
        Change::Quota(goal) => {
            let Some(plan) = restore(&history, turn, saved, project, &catalog, goal, prior_scope)
            else {
                return Ok(None);
            };
            plan
        }
        Change::Repository(source) => {
            if !preferences.enabled(source.id) {
                return Err(format!("{} 已关闭，请先在设置的连接中启用。", source.title));
            }
            if saved.groups.is_empty()
                || (!turn.source_urls.is_empty()
                    && reference_sources(&history, turn, project).is_none())
            {
                return Err("无法核对上一次检索的来源，本次未联网。".into());
            }
            requery(saved, source)
        }
    };
    run_plan(
        agent,
        question,
        request_id,
        revision,
        (&catalog, &model),
        plan,
        expected.is_some(),
    )
    .await
}

pub(super) async fn run_plan(
    agent: &DesktopAgent<'_>,
    question: &str,
    request_id: Option<&str>,
    revision: i64,
    (catalog, model): (&Catalog, &ModelSelection),
    plan: Plan,
    inferred: bool,
) -> Result<Option<ChatTurn>, String> {
    let settings = agent.run_settings().await?;
    let run = AgentRun {
        iterations: u32::from(inferred),
        max_search_pages: settings.max_search_pages,
        max_context_sources: settings.max_context_sources,
        ..AgentRun::single_decision(settings)
    };
    Box::pin(execute(
        agent,
        catalog,
        Request {
            question,
            id: request_id,
            revision,
            model,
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

use super::super::numbered::read_binding;
use super::*;
use crate::projects::literature_summary::{
    belongs_to_project, reference_sources, sources_for_turn, SummarySource,
};
use kagent_core::{
    agent::research_loop::{EvidenceLevel, PubmedBibliography, SourceEvidence},
    chat::{Action, Conversation, ResearchFocus, SourceReply},
};
use std::collections::BTreeMap;

fn excerpt_address(row: &Evidence) -> Option<&str> {
    row.urls.first().map(String::as_str).or_else(|| {
        row.providers
            .iter()
            .any(|provider| provider == "wisp-study")
            .then_some(row.locator.as_str())
    })
}

pub(super) fn materials(fetched: &Retrieved) -> Vec<crate::storage::passages::Material> {
    fetched
        .evidence
        .iter()
        .enumerate()
        .filter_map(|(index, row)| {
            if !public_paper(row) || row.wisp_study.is_some() {
                return None;
            }
            // Merged records can have a DOI or OpenAlex link first. Keep the
            // address of the provider that actually supplied this abstract.
            let (address, text) =
                if row.level == "摘要" && row.providers.iter().any(|p| p == "pubmed") {
                    let pmid = row.pmid.as_deref()?;
                    let address = row
                        .urls
                        .iter()
                        .find(|s| pubmed::id_from_url(s) == Some(pmid))?;
                    (address, row.text.as_ref()?)
                } else if row.providers.iter().any(|p| p == "arxiv") {
                    row.urls
                        .iter()
                        .find_map(|url| fetched.arxiv_abstracts.get_key_value(url))?
                } else {
                    return None;
                };
            Some(crate::storage::passages::Material {
                number: index + 1,
                title: row.title.clone(),
                address: address.clone(),
                level: "摘要".into(),
                text: text.clone(),
            })
        })
        .collect()
}

// The ordinary synthesis window already bounds the amount of source text sent
// to a model. Keep at most one such window of excerpts after pagination ends.
pub(super) fn excerpts(rows: &[Evidence]) -> Value {
    let mut bytes = models::MAX_REQUEST_BYTES;
    let mut saved = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        if !matches!(row.level.as_str(), "摘要" | "全文节选") {
            continue;
        }
        let Some((raw, address)) = row.text.as_deref().zip(excerpt_address(row)) else {
            continue;
        };
        let text = source_excerpt(raw, &row.level, MAX_SOURCE_TEXT);
        let item = json!({"id":index+1,"address":address,"level":row.level,"text":text,
            "truncated":text.len()<raw.len() || text.contains(pubmed::ABSTRACT_GAP)});
        let Some(left) = bytes.checked_sub(item.to_string().len() + 1) else {
            break;
        };
        saved.push(item);
        bytes = left;
    }
    Value::Array(saved)
}

// A direct or exhausted bibliography has no live paging checkpoint. Only a
// successful, independently bound read can add an abstract to its numbered row.
fn numbered_abstract<'a>(
    chat: &Conversation,
    turn: &'a ChatTurn,
    origin: &str,
    bibliography: &PubmedBibliography,
) -> Option<(&'a SourceEvidence, &'a str)> {
    let tool = turn.research_tool.as_ref()?;
    let read = tool.pubmed_read.as_ref()?;
    let receipt = tool.source_evidence.as_ref()?;
    let [source] = receipt.sources.as_slice() else {
        return None;
    };
    let binding = chat.review_binding(turn.request_id.as_deref()?)?;
    (turn.action == Action::Research
        && turn.mode == "local"
        && tool.status == ResearchToolStatus::Succeeded
        && read.bibliography_request_id == origin
        && receipt.project == bibliography.project
        && binding == read_binding(bibliography.project.as_deref(), origin, read.source_id)
        && source.id == read.source_id
        && source.level == EvidenceLevel::Abstract
        && source.text.as_deref().is_some_and(|s| !s.trim().is_empty())
        && bibliography.pmid(source.id) == Some(&read.pmid)
        && pubmed::id_from_url(turn.source_urls.first()?) == Some(&read.pmid))
    .then_some((source, &read.pmid))
}

fn merge_numbered_reads(
    chat: &Conversation,
    project: Option<&str>,
    origin: &str,
    activity: &mut ResearchToolActivity,
    evidence: &mut [Evidence],
    truncated: &mut Vec<usize>,
) {
    let Some(bib) = activity
        .pubmed_bibliography
        .as_ref()
        .filter(|bib| bib.project.as_deref() == project)
    else {
        return;
    };
    let mut additions = BTreeMap::new();
    for turn in chat.history() {
        let Some((source, pmid)) = numbered_abstract(chat, turn, origin, bib) else {
            continue;
        };
        let Some(row) = source.id.checked_sub(1).and_then(|i| evidence.get_mut(i)) else {
            continue;
        };
        if row.pmid.as_deref() != Some(pmid) || row.level == "全文节选" {
            continue;
        }
        row.level = "摘要".into();
        row.text.clone_from(&source.text);
        truncated.retain(|n| *n != source.id);
        if source.truncated {
            truncated.push(source.id);
        }
        additions.insert(source.id, source.clone());
    }
    if additions.is_empty() {
        return;
    }
    // Keep the summary's quote checks aligned with the model's observations
    // without changing the original receipt or dropping unrelated evidence.
    let mut previous = activity.source_evidence.take();
    if let Some(receipt) = &mut previous {
        for source in receipt.sources.drain(..) {
            additions.entry(source.id).or_insert(source);
        }
    }
    activity.source_evidence = citation_evidence::receipt(project, additions.into_values());
    if let (Some(receipt), Some(previous)) = (&mut activity.source_evidence, previous) {
        receipt.facet_summary = previous.facet_summary;
        receipt.facets = previous.facets;
    }
}

fn original<'a>(
    chat: &'a Conversation,
    project: Option<&str>,
    focus: Option<&ResearchFocus>,
) -> Option<(&'a str, Retrieved, Vec<usize>)> {
    for turn in chat.history().iter().rev().chain(chat.latest_task()) {
        let Some(id) = turn.request_id.as_deref() else {
            continue;
        };
        if focus.is_some_and(|f| f.origin != id) {
            continue;
        }
        let binding: Option<Value> = chat
            .review_binding(id)
            .and_then(|s| serde_json::from_str(s).ok());
        if binding
            .as_ref()
            .is_some_and(|v| v[0] == "literature-summary")
        {
            continue;
        }
        let rows = if focus.is_some() && datasets::task(turn).is_some() {
            reference_sources(chat, turn, project)
        } else {
            sources_for_turn(chat, turn, project)
        };
        let Some(sources) = rows else {
            // An explicitly empty or damaged latest search must not resolve
            // "these papers" against an earlier, unrelated topic.
            let literature_search = turn.action == Action::LiteratureSearch
                || turn.answer.starts_with("PubMed 文献检索")
                || turn.research_tool.as_ref().is_some_and(|tool| {
                    tool.pubmed_bibliography.is_some()
                        || matches!(
                            tool.label.as_str(),
                            "PubMed MCP · 查题录"
                                | "Crossref"
                                | "OpenAlex"
                                | "arXiv"
                                | "Open Library"
                                | "DOAJ"
                                | "NASA NTRS"
                                | "WispStudy MCP · 查文献库"
                        )
                });
            if literature_search && belongs_to_project(chat, turn, project) {
                return None;
            }
            continue;
        };
        let mut projected = turn.clone();
        citation_evidence::scope_history(chat, &mut projected, project);
        let mut activity = projected.research_tool?;
        activity.can_continue = false;
        activity.continuation_project = None;
        activity.synthesis_sources = None;
        if let Some(receipt) = &mut activity.source_evidence {
            receipt.claims.clear();
        }
        let mut evidence = Vec::with_capacity(sources.len());
        // The citation numbers in a follow-up must retain their original meaning.
        let mut truncated = Vec::new();
        for source in sources {
            let SummarySource {
                id: number,
                title,
                urls,
                level,
                excerpt,
                details,
            } = source;
            if number != evidence.len() + 1 {
                return None;
            }
            let providers = activity
                .source_providers
                .iter()
                .find(|s| s.id == number)
                .map(|s| s.providers.clone())
                .unwrap_or_default();
            if urls.is_empty() && !providers.iter().any(|p| p == "wisp-study") {
                return None;
            }
            let (level, text) = if let Some(excerpt) = excerpt {
                truncated.push(number);
                (level, Some(excerpt))
            } else {
                (
                    "题录".into(),
                    (!details.is_empty()).then(|| details.clone()),
                )
            };
            evidence.push(Evidence {
                pmid: urls
                    .iter()
                    .find_map(|u| pubmed::id_from_url(u))
                    .map(str::to_owned),
                title,
                locator: if details.is_empty() {
                    "已保存的书目记录".into()
                } else {
                    details
                },
                urls,
                text,
                level,
                bibliography: Default::default(),
                wisp_study: None,
                identity_urls: Vec::new(),
                providers,
            });
        }
        // A numbered abstract read may have enriched a live checkpoint since
        // the search receipt was written. Old versions only retained that form.
        let live = chat
            .literature_cursor_for_receipt(project, id)
            .and_then(|cursor| Checkpoint::deserialize(cursor).ok())
            .map(|c| excerpts(&c.state.collected.evidence));
        let saved = live
            .as_ref()
            .or_else(|| chat.literature_excerpts(project, id));
        for item in saved.and_then(Value::as_array).into_iter().flatten() {
            let Some(index) = item["id"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .and_then(|n| n.checked_sub(1))
            else {
                continue;
            };
            let Some(row) = evidence.get_mut(index) else {
                continue;
            };
            let (Some(address), Some(level), Some(text)) = (
                item["address"].as_str(),
                item["level"].as_str(),
                item["text"].as_str(),
            ) else {
                continue;
            };
            if matches!(level, "摘要" | "全文节选")
                && (row.urls.iter().any(|u| u == address) || excerpt_address(row) == Some(address))
                && !text.trim().is_empty()
            {
                row.level = level.to_owned();
                row.text = Some(text.to_owned());
                truncated.retain(|n| *n != index + 1);
                if item["truncated"] == true {
                    truncated.push(index + 1);
                }
            }
        }
        merge_numbered_reads(
            chat,
            project,
            id,
            &mut activity,
            &mut evidence,
            &mut truncated,
        );
        return Some((
            id,
            Retrieved {
                evidence,
                research_tool: Some(activity),
                ..Default::default()
            },
            truncated,
        ));
    }
    None
}

// A reference to “these two papers” does not authorize forwarding local
// library excerpts, custom connector output or a pair of dataset records.
fn public_paper(row: &Evidence) -> bool {
    !row.urls.is_empty()
        && !row.providers.is_empty()
        && row.providers.iter().all(|id| {
            id == "pubmed"
                || (sources::find(id).is_some()
                    && !sources::datasets::SOURCES.iter().any(|s| s.id == id))
        })
}

pub(in crate::agent::service) async fn try_summarize(
    agent: &DesktopAgent<'_>,
    input: &super::super::TurnInput<'_>,
    request_id: Option<&str>,
) -> Result<Option<ChatTurn>, String> {
    let question = input.question;
    let compare_pair = super::followup_intent::compare_pair(input.intent());
    if !compare_pair && !super::followup_intent::requested(input.intent()) {
        return Ok(None);
    }
    if models::contains_provider_key(question) {
        return Err("输入包含模型凭据，请移除后再发送。".into());
    }
    let id = request_id.ok_or("整理文献需要有效的请求编号，请重新发送。")?;
    let running = agent.store.start_review(id)?;
    agent.store.verify_session(agent.session_id).await?;
    let (revision, mut chat) = agent.store.load().await?;
    let project = agent.console.project;
    let model = agent.store.model_for_turn(agent.model_selection).await?;
    let binding = |source: &str| {
        json!([
            "literature-summary",
            project,
            source,
            model,
            agent.max_iterations
        ])
        .to_string()
    };
    if let Some(previous) = chat.review_binding(id) {
        let original: Value =
            serde_json::from_str(previous).map_err(|_| "无法核对已保存的文献请求。")?;
        if compare_pair && original[0] != "literature-summary" {
            // A cached reading of pasted material belongs to the paper reader.
            return Ok(None);
        }
        let source = original.get(2).and_then(Value::as_str).unwrap_or("");
        return chat.cached_review(id, &binding(source), question);
    }
    if compare_pair
        && (chat.paper_source(project).is_some()
            || chat.research_focus().is_none()
            || !ExtensionPreferences::load(agent.store)
                .await?
                .enabled("paper-comparison"))
    {
        return Ok(None);
    }
    let scope =
        crate::agent::service::source_followup::summary_scope(agent, &chat, question).await?;
    let (history, focus) = match &scope {
        Some((history, focus)) => (history.as_ref(), Some(focus)),
        None => (&chat, None),
    };
    if compare_pair
        && !focus
            .zip(chat.research_focus())
            .is_some_and(|(f, active)| f.origin == active.origin)
    {
        // An implicit comparison cannot revive a different or older task.
        return Ok(None);
    }
    let (source, mut fetched, truncated) = original(history, project, focus)
        .ok_or("当前项目和会话没有可核对的文献检索结果。请先检索文献，或粘贴要总结的材料。")?;
    let selected = focus.and_then(|f| f.selection.as_deref());
    if let Some(ids) = selected {
        if ids.is_empty()
            || ids
                .iter()
                .any(|id| !(1..=fetched.evidence.len()).contains(id))
            || ids.iter().collect::<std::collections::HashSet<_>>().len() != ids.len()
        {
            return Err("当前选择为空或原编号无法核对，请指定需要总结的记录。".into());
        }
    }
    if compare_pair {
        if selected.map_or(fetched.evidence.len(), <[usize]>::len) != 2 {
            return Err("请指定要比较的两篇论文的原编号。".into());
        }
        if !selected
            .unwrap_or(&[1, 2])
            .iter()
            .all(|id| public_paper(&fetched.evidence[id - 1]))
        {
            return Ok(None);
        }
    }
    let selected = selected.filter(|ids| ids.len() < fetched.evidence.len());
    let retained = ResearchFocus {
        origin: source.into(),
        selection: selected.map(<[usize]>::to_vec),
        awaiting_clarification: false,
    };
    let binding = binding(source);
    if let Some(prior) = chat.cached_review(id, &binding, question)? {
        return Ok(Some(prior));
    }
    let settings = agent.run_settings().await?;
    let mut run = AgentRun {
        iterations: 0,
        max_context_sources: settings.max_context_sources,
        ..AgentRun::single_decision(settings)
    };
    let mut window = observations(
        &fetched.evidence,
        run.max_context_sources,
        question,
        None,
        selected.map_or(
            ObservationWindow::Synthesis(&[]),
            ObservationWindow::Selection,
        ),
        fetched.relations(),
    );
    if compare_pair && window.len() != 2 {
        return Err("当前模型上下文无法同时容纳两篇论文，请调整每轮可见来源数或缩短问题。".into());
    }
    for row in &mut window {
        if row["id"]
            .as_u64()
            .is_some_and(|id| truncated.contains(&(id as usize)))
        {
            row["text_truncated"] = true.into();
        }
    }
    let visible = window
        .iter()
        .map(SynthesisSource::deserialize)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "已保存的来源字段无效。")?;
    let readable: Vec<_> = visible
        .iter()
        .filter(|s| matches!(s.level.as_str(), "摘要" | "全文节选"))
        .collect();
    let checks = SynthesisChecks {
        require_readable_citation: !readable.is_empty(),
        progress: None,
    };
    let result = if input.offline() || model.provider == models::catalog::ModelProvider::Local {
        run.stop_reason = StopReason::LocalOnly;
        Ok(Delivery::SavedBibliography)
    } else {
        let context = json!({"observations":window,"source_count":selected.map_or(fetched.evidence.len(), <[usize]>::len),
            "require_readable_citation":checks.require_readable_citation});
        let result = crate::agent::research_stop::until_stopped(
            running.allow_stop(),
            synthesize(agent, question, context, &model, &mut run, &visible, checks),
        )
        .await;
        match (result, running.finish_stop()) {
            (Some(answer), false) => answer,
            _ => {
                run.stop_reason = StopReason::UserStopped;
                Err("已停止整理文献。".into())
            }
        }
    };
    if readable.is_empty() {
        fetched.append_note(
            "当前可见的资料只有题录，可核对研究主题和书目信息。研究发现仍需摘要或原文支持。",
        );
    }
    let label = if fetched
        .research_tool
        .as_ref()
        .is_some_and(|tool| tool.dataset_search.is_some())
    {
        "已保存的数据集"
    } else {
        "已保存的文献"
    };
    // Keep only validated synthesis prose. The rendered outcome also contains
    // source addresses and can include excerpts when synthesis fails.
    let discussion = match &result {
        Ok(Delivery::Model(answer, _))
            if !visible.is_empty() && !mentions_source_identifier(question) =>
        {
            Some(crate::research::byte_prefix(&answer.answer, 1600).to_owned())
        }
        _ => None,
    };
    let result =
        outcome_for_selection(run, result, fetched, Some(label), visible, checks, selected);
    // A non-contiguous projection must never be indexed as a new bibliography.
    let turn = if selected.is_some() {
        chat.replay_source_links(
            id,
            binding,
            question,
            SourceReply {
                answer: result.answer,
                urls: result.source_urls,
                discussion: None,
            },
            Some(result.run),
        )
    } else {
        chat.record_paper_reading(id, binding, question, result)
    };
    chat.set_summary_discussion(retained, discussion);
    agent.store.save(revision, chat).await?;
    Ok(Some(turn))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kagent_core::agent::research_loop::AgentSettings;

    #[test]
    fn public_reading_copies_are_scoped_to_actual_sources_and_never_expand_model_evidence() {
        let url = "https://arxiv.org/abs/2009.09863v1";
        let article = Evidence {
            providers: vec!["arxiv".into()],
            bibliography: Default::default(),
            wisp_study: None,
            identity_urls: vec![],
            pmid: None,
            locator: "arXiv".into(),
            level: "目录元数据".into(),
            title: "Study".into(),
            text: Some("预印本 · 2020".into()),
            urls: vec![url.into()],
        };
        let mut mixed = article.clone();
        mixed.providers.push("wisp-study".into());
        let mut pubmed = Evidence::from(pubmed::Evidence {
            id: "104".into(),
            title: "Study".into(),
            url: "https://pubmed.ncbi.nlm.nih.gov/104/".into(),
            doi_url: None,
            bibliography: Default::default(),
            text: Some("A measured result.".into()),
        });
        pubmed.urls.insert(0, "https://openalex.org/W104".into());
        let mut fetched = Retrieved::default();
        let mut page = Page::single(vec![mixed, article, pubmed]);
        page.arxiv_abstracts
            .insert(url.into(), "Only in the local copy".into());
        fetched.evidence = fetched.collect_passages(page).records;
        let items = materials(&fetched);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].number, 2);
        assert_eq!(items[0].text, "Only in the local copy");
        assert_eq!(items[0].address, url);
        assert_eq!(items[1].address, "https://pubmed.ncbi.nlm.nih.gov/104/");
        assert!(!serde_json::to_string(&fetched).unwrap().contains("Only in"));
        assert!(!excerpts(&fetched.evidence).to_string().contains("Only in"));
    }

    #[test]
    fn followup_recovers_local_library_excerpt_only_at_its_saved_paper_and_page() {
        let receipt = "00000000-0000-4000-8000-000000000501";
        let project = Some("reading group");
        let evidence = vec![Evidence {
            providers: vec!["wisp-study".into()],
            bibliography: Default::default(),
            wisp_study: None,
            identity_urls: vec![],
            pmid: None,
            locator: "WispStudy · graph-1 · 第 4 页".into(),
            level: "全文节选".into(),
            title: "Graph evaluation".into(),
            text: Some("A held-out graph is used to evaluate transfer.".into()),
            urls: vec![],
        }];
        let mut snippets = excerpts(&evidence);
        let run = AgentRun::single_decision(AgentSettings::default());
        let activity = ResearchToolActivity {
            label: "WispStudy MCP · 查文献库".into(),
            status: ResearchToolStatus::Succeeded,
            database_searches: Vec::new(),
            source_providers: vec![SourceProviders::single(1, "wisp-study")],
            pubmed_bibliography: None,
            pubmed_read: None,
            dataset_search: None,
            can_continue: false,
            continuation_project: None,
            source_relations: vec![],
            synthesis_sources: None,
            source_evidence: None,
        };
        let mut chat = Conversation::default();
        chat.record_paper_reading(
            receipt,
            json!(["automatic-research", project, ModelSelection::local(), null]).to_string(),
            "查项目文献库中的图泛化论文",
            outcome(
                run,
                Ok(Delivery::Bibliography),
                Retrieved {
                    evidence,
                    research_tool: Some(activity),
                    ..Default::default()
                },
                None,
                vec![],
                Default::default(),
            ),
        );
        chat.remember_literature_excerpts(project, receipt, snippets.clone());
        let (_, saved, _) = original(&chat, project, None).unwrap();
        assert!(!public_paper(&saved.evidence[0]));
        assert_eq!(saved.evidence[0].level, "全文节选");
        assert!(saved.evidence[0]
            .text
            .as_deref()
            .unwrap()
            .contains("held-out"));
        assert!(original(&chat, Some("other"), None).is_none());
        snippets[0]["address"] = "WispStudy · graph-1 · 第 5 页".into();
        chat.remember_literature_excerpts(project, receipt, snippets);
        let (_, saved, _) = original(&chat, project, None).unwrap();
        assert_eq!(saved.evidence[0].level, "题录");
        assert!(!saved.evidence[0]
            .text
            .as_deref()
            .unwrap_or("")
            .contains("held-out"));
    }
}

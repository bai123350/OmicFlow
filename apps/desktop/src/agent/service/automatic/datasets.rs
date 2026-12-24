//! Keep the user's research directions separate from the numbered results.
//! Search the missing directions in rounds before fetching additional pages.
mod quota;
mod related;
mod resume;
mod target;
mod topics;

use super::{citations::LiteratureSearch, retrieval::IndexCursor, *};
use kagent_core::agent::research_loop::{
    DatasetCursor, DatasetGroup, DatasetOutcome, DatasetRecord, DatasetSearch,
};
pub(in crate::agent::service) use related::try_related;
pub(super) use resume::repository_change;
pub(in crate::agent::service) use resume::{proposed_extension, task, try_extend};
use sources::datasets::SOURCES;
use target::Target;

const MAX_STALE_PAGES: u8 = 2;

pub(in crate::agent::service) fn is_quota_refinement(question: &str) -> bool {
    quota::parse(question)
        .is_some_and(|q| q.search.is_none() && q.quantity != quota::Quantity::Continue)
}

pub(in crate::agent::service) fn explicit_topic(question: &str) -> Option<&str> {
    // A quantity-only request cannot become a public keyword if no active
    // dataset task exists or the user has disabled history.
    if let Some(q) = quota::parse(question) {
        return q.search.and_then(topics::explicit_topic);
    }
    topics::explicit_topic(question)
}

pub(in crate::agent::service) use topics::needs_topic;

fn is_repository(id: &str) -> bool {
    SOURCES.iter().any(|source| source.id == id)
}

fn requested_repository(question: &str, topic: &str) -> Option<&'static str> {
    topics::named_repository(question)
        .or_else(|| sources::datasets::geo::requested_series(topic).map(|_| "geo"))
}

pub(in crate::agent::service) fn request(
    catalog: &Catalog,
    question: &str,
    topic: &str,
) -> Result<models::ChatDecision, String> {
    let named = requested_repository(question, topic);
    let source = catalog
        .sources
        .iter()
        .find(|s| is_repository(s.id) && named.is_none_or(|id| s.id == id))
        .ok_or("请在设置的连接中启用所需的数据集来源。")?;
    Ok(models::ChatDecision::Research {
        tool: Some(ResearchTool::SourceSearch {
            source: source.id.into(),
            query: topic.into(),
        }),
        skill: None,
        survey: false,
        secondary_index: None,
        subquestions: Vec::new(),
    })
}

#[derive(Default)]
struct Topic {
    label: String,
    terms: String,
    single_cell_omics: bool,
    ids: Vec<usize>,
    outcome: DatasetOutcome,
    next_datacite_page: u32,
}

impl Topic {
    async fn resolve(
        &mut self,
        agent: &DesktopAgent<'_>,
        model: &ModelSelection,
        run: &mut AgentRun,
    ) -> Result<(), String> {
        if let Some(english) = topics::english(&self.label) {
            self.terms = english.into();
            return Ok(());
        }
        let q = pubmed::Query::new(&self.label)?;
        self.terms = q.terms().into();
        if q.needs_translation()
            && run.iterations < run.max_iterations
            && model.provider != models::catalog::ModelProvider::Local
        {
            agent.store.model_for_turn(Some(model)).await?;
            if let Ok(Some(terms)) =
                models::reformulate_search("datasets", &self.label, None, model, || {
                    run.iterations += 1;
                    agent.report_progress(run, Phase::Thinking, None);
                })
                .await
            {
                self.terms = terms;
            }
        }
        Ok(())
    }

    fn query(&self, source: &sources::Source) -> String {
        // DataCite otherwise treats the words as optional across all metadata.
        // Only interpolate controlled terms into field search syntax.
        if source.id == "datacite" && self.single_cell_omics {
            r#"titles.title:("single-cell" AND (transcriptomics OR proteomics OR genomics OR "RNA-seq" OR "RNA sequencing" OR "multi-omics"))"#.into()
        } else if source.id == "datacite" && topics::english(&self.label).is_some() {
            format!("titles.title:\"{}\"", self.terms)
        } else {
            self.terms.clone()
        }
    }

    fn summary(&self, minimum: Option<usize>) -> String {
        let mut line = format!("- {}", self.label);
        if !self.terms.is_empty() && !self.label.eq_ignore_ascii_case(&self.terms) {
            line.push_str(&format!("（{}）", self.terms));
        }
        if let Some(target) = minimum {
            let have = self.ids.len();
            line.push_str(&format!(" · {have} 个"));
            if have < target {
                line.push_str(&format!("，还差 {} 个", target - have));
            } else {
                line.push_str("，已达标");
            }
        }
        if !self.ids.is_empty() {
            for id in &self.ids {
                line.push_str(&format!(" [{id}]"));
            }
        } else if !self.outcome.succeeded && !self.outcome.failed {
            line.push_str(" · 未查询");
        } else if !self.outcome.succeeded {
            line.push_str(" · 查询失败，未能核实");
        } else {
            line.push_str(" · 已查页面未找到匹配记录");
            if self.outcome.failed {
                line.push_str("，部分来源查询失败");
            }
        }
        line
    }
}

fn normalized(text: &str) -> String {
    text.to_ascii_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn select(records: &mut Vec<Evidence>, topic: &Topic, prior: &[Evidence]) {
    let phrase = topics::english(&topic.label).map(|term| format!(" {} ", normalized(term)));
    let mut titles: std::collections::HashSet<_> = topic
        .ids
        .iter()
        .map(|&id| format!(" {} ", normalized(&prior[id - 1].title)))
        .collect();
    records.retain(|row| {
        let title = format!(" {} ", normalized(&row.title));
        // A repository may also match descriptions, authors or a single
        // word. For mapped modalities require a matching title. Show one
        // representative per repeated title, keeping its own DOI intact.
        if phrase.as_ref().is_some_and(|term| !title.contains(term)) {
            return false;
        }
        // "Single-cell" alone also covers patch-clamp recordings and imaging.
        if topic.single_cell_omics
            && !["omics", "omic ", "rna seq", "rnaseq", "atac seq"]
                .iter()
                .any(|marker| title.contains(marker))
        {
            return false;
        }
        titles.insert(title)
    });
}

pub(in crate::agent::service) struct Plan {
    topics: Vec<Topic>,
    repositories: Vec<&'static sources::Source>,
    cursor: Option<DatasetCursor>,
    maximum: usize,
    target: Target,
    repository: Option<String>,
    omics: bool,
    previous: Vec<Evidence>,
    searches: Vec<DatabaseSearch>,
}

impl Plan {
    pub(super) fn new(
        catalog: &Catalog,
        question: &str,
        call: Option<&Call<'_>>,
        requested: coverage::Coverage,
    ) -> Result<Option<Self>, String> {
        let Some(Call::Source(primary, topic, _)) = call else {
            return Ok(None);
        };
        if !is_repository(primary.id) {
            return Ok(None);
        }
        let topics: Vec<_> = topics::split(topic)
            .into_iter()
            .map(|label| Topic {
                label: label.into(),
                single_cell_omics: question.contains("组学")
                    && topics::english(label) == Some("single-cell"),
                ..Default::default()
            })
            .collect();
        if topics.is_empty() {
            return Err("请提供公开的数据集主题，不要包含私人编号、文件或其他指令。".into());
        }
        let named = requested_repository(question, topic).is_some();
        let quota = quota::parse(question).filter(|q| q.search.is_some());
        let repositories = std::iter::once(*primary)
            .chain(
                catalog
                    .sources
                    .iter()
                    .copied()
                    .filter(|s| !named && s.id != primary.id && is_repository(s.id)),
            )
            .collect();
        Ok(Some(Self {
            repositories,
            topics,
            cursor: None,
            maximum: if quota.is_some() {
                usize::MAX
            } else {
                requested.max_sources.unwrap_or(usize::MAX)
            },
            target: quota
                .and_then(|q| Target::resolve(q, quota::Scope::Inherit, None, 0))
                .unwrap_or(Target::Discover),
            repository: named.then(|| primary.id.to_owned()),
            omics: question.contains("组学"),
            previous: Vec::new(),
            searches: Vec::new(),
        }))
    }

    pub(super) async fn collect(
        self,
        agent: &DesktopAgent<'_>,
        model: &ModelSelection,
        run: &mut AgentRun,
        fetched: &mut Retrieved,
        search: &mut LiteratureSearch,
    ) -> Result<String, String> {
        let Self {
            repositories,
            mut topics,
            mut cursor,
            maximum,
            target,
            repository,
            omics,
            previous,
            searches,
        } = self;
        let old_count = previous.len();
        for (index, row) in previous.into_iter().enumerate() {
            if search.add(&mut fetched.evidence, row, [], usize::MAX) != Some(index + 1) {
                return Err("原检索的记录编号冲突，已停止补查。".into());
            }
        }
        let quantified = !matches!(target, Target::Discover);
        fetched.research_tool = Some(ResearchToolActivity {
            label: "数据集检索".into(),
            status: ResearchToolStatus::Succeeded,
            database_searches: searches,
            source_providers: Vec::new(),
            pubmed_bibliography: None,
            pubmed_read: None,
            dataset_search: None,
            source_relations: Vec::new(),
            synthesis_sources: None,
            source_evidence: None,
            can_continue: false,
            continuation_project: None,
        });
        'repositories: for source in repositories {
            let mut pending = cursor.take().map(|c| c.pending).unwrap_or_else(|| {
                topics
                    .iter()
                    .enumerate()
                    .filter(|(index, part)| !target.satisfied(*index, part, fetched.evidence.len()))
                    .map(|(index, _)| (index, 0))
                    .collect()
            });
            while let Some((index, stale_pages)) = pending.pop_front() {
                let part = &mut topics[index];
                if target.satisfied(index, part, fetched.evidence.len()) {
                    continue;
                }
                let capacity = maximum.saturating_sub(fetched.evidence.len());
                if capacity == 0 {
                    break 'repositories;
                }
                let limit = fetched.evidence.len() + capacity.div_ceil(pending.len() + 1);
                let limit = target.limit(index, part, fetched.evidence.len(), limit);
                if run
                    .max_search_pages
                    .is_some_and(|limit| run.tool_calls >= limit)
                {
                    run.stop_reason = StopReason::SearchPageLimit;
                    pending.push_front((index, stale_pages));
                    cursor = Some(DatasetCursor {
                        repository: source.id.into(),
                        pending,
                        outcomes: topics.iter().map(|part| part.outcome).collect(),
                    });
                    break 'repositories;
                }
                if part.terms.is_empty() {
                    part.resolve(agent, model, run).await?;
                }
                let query = part.query(source);
                let mut call = Call::Source(source, &query, PublicationYears::default());
                if let Err(reason) = call.recheck_source(agent).await {
                    if let Some(row) = fetched.topic_search(call.topic_database()) {
                        row.stop(SearchStatus::Skipped, &reason);
                    }
                    fetched.publish_searches(None);
                    continue 'repositories;
                }
                let command = format!("{} · 数据集 · {}", source.title, part.label);
                let op = agent.console.start(Source::Research, &command)?;
                op.append(&call.input());
                let mut cursor = IndexCursor::default();
                if source.id == "datacite" {
                    cursor.next_page = part.next_datacite_page;
                }
                fetched.begin_topic(&call, &cursor);
                run.tool_calls += 1;
                agent.report_progress(run, Phase::Searching, Some(&command));
                match call
                    .fetch(cursor.next_page, pubmed::PAGE_SIZE, |_| {})
                    .await
                {
                    Ok(mut page) => {
                        part.outcome.succeeded = true;
                        if let Some(row) = fetched.topic_search(call.topic_database()) {
                            row.page(page.records.len());
                        }
                        select(&mut page.records, part, &fetched.evidence);
                        let before = fetched.evidence.len();
                        let prior_ids = part.ids.len();
                        cursor.accept(page, &call);
                        for id in cursor.take_records(&mut fetched.evidence, search, limit) {
                            if !part.ids.contains(&id) {
                                part.ids.push(id);
                            }
                        }
                        if let Some(&first) = part.ids.get(prior_ids) {
                            fetched.kept_sources.push(first);
                        }
                        // If a count stops partway through this page, keep
                        // the current offset and deduplicate it next turn.
                        if source.id == "datacite" && cursor.pending.is_empty() {
                            if cursor.has_more {
                                part.next_datacite_page = cursor.next_page;
                                // Give all topics a turn. Stop after two pages
                                // without a match and try another enabled source.
                                let stale = if part.ids.len() == prior_ids {
                                    stale_pages + 1
                                } else {
                                    0
                                };
                                if quantified
                                    && stale < MAX_STALE_PAGES
                                    && !target.satisfied(index, part, fetched.evidence.len())
                                {
                                    pending.push_back((index, stale));
                                }
                            } else {
                                part.next_datacite_page = 0;
                            }
                        }
                        let added = fetched.evidence.len() - before;
                        fetched.admit_topic(&call, &cursor, false, added);
                        if part.ids.len() == prior_ids {
                            op.no_results("本页未取得匹配的数据集。");
                        } else {
                            for &id in &part.ids[prior_ids..] {
                                op.append(&fetched.evidence[id - 1].console_output(id));
                            }
                            op.finish(Ok(&format!("新增 {added} 条数据集记录。")));
                        }
                    }
                    Err(error) => {
                        part.outcome.failed = true;
                        if let Some(row) = fetched.topic_search(call.topic_database()) {
                            row.stop(SearchStatus::Failed, &error);
                        }
                        op.finish(Err(&error));
                    }
                }
                fetched.publish_searches(None);
            }
        }
        let matched = topics.iter().filter(|p| !p.ids.is_empty()).count();
        let count = fetched.evidence.len();
        let met = topics
            .iter()
            .enumerate()
            .filter(|(i, p)| target.satisfied(*i, p, count))
            .count();
        let failed = topics
            .iter()
            .enumerate()
            .any(|(i, p)| !target.satisfied(i, p, count) && p.outcome.failed)
            || (met < topics.len() && run.tool_calls == 0 && maximum > 0);
        let mut summary = target.summary(met, topics.len(), matched, count, count - old_count);
        if run.stop_reason == StopReason::SearchPageLimit {
            summary.push_str("已达到本次检索页数上限。");
        } else if failed {
            run.stop_reason = StopReason::ToolError;
            if quantified {
                summary.push_str("部分来源查询失败，已保留核实过的记录。");
            }
        } else if fetched.evidence.len() >= maximum {
            summary.push_str("已达到本次收录数量上限。");
        } else if met < topics.len() {
            run.stop_reason = StopReason::EvidenceExhausted;
            if quantified {
                summary.push_str("已查页面的匹配记录不足。");
            }
        }
        if matched > 0 {
            summary.push_str("仅核对了目录记录，文件内容和访问权限尚未核实。");
        }
        if let Some(tool) = &mut fetched.research_tool {
            let mut records = Vec::with_capacity(fetched.evidence.len());
            for (index, row) in fetched.evidence.iter().enumerate() {
                let [url] = row.urls.as_slice() else {
                    return Err("无法核对数据集编号对应的唯一来源地址。".into());
                };
                records.push(DatasetRecord {
                    id: index + 1,
                    title: row.title.clone(),
                    locator: row.locator.clone(),
                    url: url.clone(),
                });
            }
            tool.dataset_search = Some(DatasetSearch {
                cursor,
                records: Some(records),
                groups: topics
                    .iter()
                    .enumerate()
                    .map(|(i, t)| DatasetGroup {
                        minimum: match &target {
                            Target::Groups(values) => Some(values[i]),
                            _ => None,
                        },
                        label: t.label.clone(),
                        ids: t.ids.clone(),
                        next_datacite_page: t.next_datacite_page,
                        datacite_query: (t.next_datacite_page > 0).then(|| t.query(&SOURCES[0])),
                    })
                    .collect(),
                repository,
                omics,
                per_topic: matches!(target, Target::Each(_) | Target::Groups(_)),
                minimum: match target {
                    Target::Each(n) | Target::Total(n) => Some(n),
                    _ => None,
                },
            });
            if failed {
                tool.status = ResearchToolStatus::Failed;
            } else if matched == 0 {
                tool.status = ResearchToolStatus::NoResults;
            }
        }
        summary.push('\n');
        for (i, part) in topics.into_iter().enumerate() {
            summary.push('\n');
            summary.push_str(&part.summary(target.topic_minimum(i)));
        }
        Ok(summary)
    }
}

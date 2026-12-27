use super::{
    checkpoint::{PageCheckpoint, Stage},
    citations::LiteratureSearch,
    retrieval::{revise_pubmed, IndexCursor, SearchProgress},
    synthesis_evidence::{promote_cached_abstract, Depth},
    *,
};
use kagent_core::agent::research_loop::{FacetCall, FacetTrace};
use serde::{Deserialize, Serialize};

/// Each cell owns a real upstream cursor. Cells in the first pass alternate
/// databases across questions, so a short budget still covers multiple facets.
#[derive(Default, Serialize, Deserialize)]
struct Cell {
    #[serde(flatten)]
    cursor: IndexCursor,
    ids: Vec<usize>,
    error: Option<String>,
    // The cursor holds the page number. Older checkpoints have no gain history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_page: Option<PageGain>,
    // A failed concurrent batch has an explicit paid slot even when neither
    // response succeeded. Plain sequential starts keep their old semantics.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    dispatched: bool,
}

#[derive(Serialize, Deserialize)]
struct PageGain {
    index: String,
    papers: usize,
    links: usize,
}

mod dispatch;

impl Cell {
    fn receive(&mut self, fetched: &mut Retrieved, call: &Call<'_>, mut page: Page) {
        if let Call::PubmedSearch(pages, _) = call {
            for record in &mut page.records {
                promote_cached_abstract(pages, record);
            }
        }
        if let Some(row) = fetched.topic_search(call.topic_database()) {
            row.page(page.records.len());
        }
        self.cursor.accept(fetched.collect_passages(page), call);
        self.error = None;
    }

    fn admit(
        &mut self,
        fetched: &mut Retrieved,
        search: &mut LiteratureSearch,
        call: &Call<'_>,
        admission_limit: usize,
        buffered: bool,
        depth: Depth,
    ) -> (usize, usize) {
        let (db, _) = call.topic_database().expect("validated facet index");
        let previous = fetched.evidence.len();
        let linked = self.ids.len();
        for id in self
            .cursor
            .take_records(&mut fetched.evidence, search, admission_limit)
        {
            if let Call::PubmedSearch(pages, _) = call {
                if depth != Depth::Bibliography
                    && fetched.evidence[id - 1]
                        .pmid
                        .as_deref()
                        .is_some_and(|pmid| {
                            pages.has_seen(pmid) && !pages.needs_abstract_lookup(pmid)
                        })
                {
                    search.abstracts_attempted.insert(id);
                }
            }
            if !self.ids.contains(&id) {
                self.ids.push(id);
            }
        }
        let added = fetched.evidence.len() - previous;
        let links = self.ids.len() - linked;
        if !buffered || self.last_page.is_none() {
            self.last_page = Some(PageGain {
                index: db.to_owned(),
                papers: 0,
                links: 0,
            });
        }
        if let Some(gain) = &mut self.last_page {
            gain.papers += added;
            gain.links += links;
        }
        fetched.admit_topic(call, &self.cursor, buffered, added);
        (added, links)
    }

    fn failed_first_page(&self) -> bool {
        self.cursor.next_page == 0 && self.error.is_some()
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Plan {
    // Older checkpoints cannot provide a complete trace on resumption.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trace: Option<FacetTrace>,
    labels: Vec<String>,
    cells: Vec<Cell>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remaining_reason: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pending_citations: bool,
}

fn readable(row: &Evidence) -> bool {
    matches!(row.level.as_str(), "摘要" | "全文节选")
        && row.text.as_deref().is_some_and(|s| !s.trim().is_empty())
}

/// A requested reference list is a bibliography. Only an instruction to
/// traverse references or citing works needs an OpenAlex search.
fn requests_citation_search(question: &str) -> bool {
    if !coverage::allows_openalex_citations(question) {
        return false;
    }
    let lower = question.to_ascii_lowercase();
    lower
        .split(['。', '，', ',', ';', '；', '?', '？', '\n'])
        .any(|clause| {
            let relation = [
                "引文",
                "追引",
                "被引",
                "引用",
                "参考文献",
                "citation",
                "reference",
                "citing",
                "cited by",
            ]
            .iter()
            .any(|term| clause.contains(term));
            relation
                && [
                    "追引",
                    "追踪",
                    "追溯",
                    "沿引文",
                    "沿参考文献",
                    "查被引",
                    "查找引用",
                    "follow ",
                    "trace ",
                    "track ",
                    "citation chasing",
                    "citation chaining",
                    "find citing",
                    "find papers citing",
                ]
                .iter()
                .any(|verb| {
                    clause.match_indices(verb).any(|(start, _)| {
                        let before = clause[..start].trim_end();
                        ![
                            "不", "不再", "不要", "无需", "不用", "不必", "别", "not", "don't",
                            "never", "without",
                        ]
                        .iter()
                        .any(|no| before.ends_with(no))
                    })
                })
        })
}

/// Split an explicit list of dimensions. A comparison between the entities in
/// the routed topic is one question and stays on the ordinary retrieval path.
pub(super) fn dimensions(question: &str, topic: &str, proposed: &[String]) -> Option<Vec<String>> {
    let lower = question.to_ascii_lowercase();
    let topic = topic.to_ascii_lowercase();
    let valid = |labels: &[String]| {
        labels.len() >= 2
            && labels.iter().enumerate().all(|(i, name)| {
                let original = name.trim();
                let name = original.to_ascii_lowercase();
                let positive = lower.match_indices(&name).any(|(start, _)| {
                    let clause = lower[..start]
                        .rsplit(['，', ',', '。', '；', ';', '?', '？', '\n'])
                        .next()
                        .unwrap_or("");
                    ![
                        "不看",
                        "不要",
                        "排除",
                        "不含",
                        "不考虑",
                        "不讨论",
                        "不比较",
                        "无需",
                        "excluding ",
                        "exclude ",
                        "without ",
                        "except ",
                        "do not ",
                        "don't ",
                    ]
                    .iter()
                    .any(|word| clause.contains(word))
                });
                name.chars().any(char::is_alphabetic)
                    && positive
                    && !name.contains(&topic)
                    && !topic.contains(&name)
                    && ![
                        "只要",
                        "不含",
                        "排除",
                        "不需要",
                        "不要",
                        "exclude",
                        "only search",
                        "只查",
                        "只看",
                    ]
                    .iter()
                    .any(|word| name.contains(word))
                    && coverage::named_sources(&name).next().is_none()
                    && sources::public_query(&format!("{topic} {original}"))
                    && !labels[..i]
                        .iter()
                        .any(|other| other.eq_ignore_ascii_case(&name))
            })
    };
    let review = [
        "综述",
        "分题",
        "子问题",
        "分别",
        "各方面",
        "比较",
        "对比",
        "review",
        "compare",
        "comparing",
        "subquestion",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase));
    let multiple = [
        "分题",
        "子问题",
        "分别",
        "各方面",
        "、",
        "；",
        ";",
        "以及",
        "和",
        "与",
        " and ",
        "subquestion",
        "second,",
    ]
    .iter()
    .any(|cue| lower.contains(cue))
        || lower.matches(['?', '？']).count() >= 2;
    listed_dimensions(question, &lower, &topic)
        .filter(|labels| valid(labels))
        .or_else(|| {
            (review && multiple && valid(proposed))
                .then(|| proposed.iter().map(|s| s.trim().to_owned()).collect())
        })
}

fn listed_dimensions(question: &str, lower: &str, topic: &str) -> Option<Vec<String>> {
    let (mark, width) = [
        "比较",
        "对比",
        "分别检索",
        "分别调研",
        "分别讨论",
        "分别评估",
        "compare ",
        "comparing ",
        "covering ",
        "subquestions:",
        "子问题：",
    ]
    .iter()
    .filter_map(|marker| lower.rfind(marker).map(|i| (i, marker.len())))
    .max_by_key(|(i, _)| *i)?;
    let list = &question[mark + width..];
    let list = list
        .split(['。', '；', ';', '！', '!', '?', '？', '\n'])
        .next()?
        .trim();
    let list = list
        .trim_end_matches('.')
        .trim_start_matches(['：', ':'])
        .trim();
    let list = list.split_once(" for ").map_or(list, |(items, subject)| {
        if subject.to_ascii_lowercase().contains(topic) {
            items
        } else {
            list
        }
    });
    let separated = ["以及", " and ", "、", "，", "和", "与"]
        .into_iter()
        .fold(list.to_owned(), |s, sep| s.replace(sep, ","));
    let labels = separated
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .take_while(|s| {
            ![
                "请",
                "给出",
                "列出",
                "只查",
                "只要",
                "只看",
                "仅查",
                "至少",
                "最多",
                "不要",
                "并说明",
                "并总结",
                "provide ",
                "report ",
                "list ",
            ]
            .iter()
            .any(|prefix| s.starts_with(prefix))
        })
        .map(str::to_owned)
        .collect();
    Some(labels)
}

impl Plan {
    fn record_call(&mut self, slot: usize, db: &str, failed: bool) {
        if let Some(trace) = &mut self.trace {
            if trace.calls.len() < 64 {
                trace.calls.push(FacetCall {
                    turn: trace.turns,
                    tool: db.to_owned(),
                    facet: slot % self.labels.len() + 1,
                    page: self.cells[slot].cursor.next_page.saturating_add(1),
                    failed,
                });
            } else {
                trace.complete = false;
            }
        }
    }

    pub(super) fn new(
        question: &str,
        primary: &Call<'_>,
        proposed: &[String],
        secondary: bool,
    ) -> Option<Self> {
        let (id, topic) = comparison::primary_topic(primary)?;
        if !comparison::is_paper_index(id) {
            return None;
        }
        let labels = dimensions(question, topic, proposed)?;
        let cells = (0..labels.len() * if secondary { 2 } else { 1 })
            .map(|_| Cell::default())
            .collect();
        Some(Self {
            trace: Some(FacetTrace {
                lineage: uuid::Uuid::new_v4().to_string(),
                turns: 0,
                complete: true,
                calls: Vec::new(),
            }),
            labels,
            cells,
            remaining_reason: None,
            pending_citations: requests_citation_search(question),
        })
    }

    pub(super) fn valid(&self, question: &str, topic: &str, secondary: bool, count: usize) -> bool {
        dimensions(question, topic, &self.labels).as_ref() == Some(&self.labels)
            && (!self.pending_citations || requests_citation_search(question))
            && self.cells.len() == self.labels.len() * if secondary { 2 } else { 1 }
            && self
                .cells
                .iter()
                .all(|c| c.ids.iter().all(|id| (1..=count).contains(id)))
    }

    fn uses_secondary(&self, slot: usize) -> bool {
        self.cells.len() > self.labels.len()
            && (slot / self.labels.len() + slot % self.labels.len()) % 2 == 1
    }

    pub(super) fn started(&self) -> bool {
        self.cells
            .iter()
            .any(|cell| cell.cursor.next_page > 0 || cell.error.is_some())
    }

    fn has_retry_anchor(&self) -> bool {
        self.cells
            .iter()
            .any(|c| c.cursor.next_page > 0 || c.dispatched)
    }

    pub(super) fn needs_first_page_retry(&self) -> bool {
        self.has_retry_anchor() && self.cells.iter().any(Cell::failed_first_page)
    }

    pub(super) fn has_pending_requests(&self) -> bool {
        self.pending() > 0 || self.pending_citations
    }

    pub(super) fn pending_citations(&self) -> bool {
        self.pending_citations
    }

    pub(super) fn pending_secondary(&self) -> bool {
        self.cells.len() > self.labels.len()
            && self
                .cells
                .iter()
                .enumerate()
                .filter(|(i, _)| self.uses_secondary(*i))
                .all(|(_, cell)| cell.cursor.next_page == 0 && cell.error.is_none())
    }

    pub(super) fn topic_seed(&self, id: usize) -> bool {
        self.cells.iter().any(|cell| cell.ids.contains(&id))
    }

    pub(super) fn abstract_call(&self) -> Result<Option<Call<'static>>, String> {
        let cursors = self
            .cells
            .iter()
            .filter_map(|cell| cell.cursor.pubmed_cursor.as_ref());
        Ok(pubmed::SearchPages::abstract_reader(cursors)?
            .map(|pages| Call::PubmedSearch(pages, pubmed::PAGE_SIZE)))
    }

    pub(super) fn available(&self, secondary: Option<bool>) -> bool {
        let retry = self.has_retry_anchor();
        self.cells.iter().enumerate().any(|(slot, cell)| {
            secondary.is_none_or(|value| self.uses_secondary(slot) == value)
                && cell.cursor.available()
                && (cell.error.is_none() || retry)
        })
    }

    fn pending(&self) -> usize {
        self.cells
            .iter()
            .filter(|c| c.cursor.next_page == 0 && c.error.is_none())
            .count()
    }

    fn view(&self, facet: usize) -> (Vec<usize>, &'static str, Option<&str>) {
        let mut ids = Vec::new();
        let mut pending = false;
        let mut more = false;
        let mut error = None;
        for cell in self.cells[facet..].iter().step_by(self.labels.len()) {
            ids.extend(&cell.ids);
            error = error.or(cell.error.as_deref());
            pending |= cell.cursor.next_page == 0 && cell.error.is_none();
            more |= cell.cursor.available() && cell.error.is_none();
        }
        ids.sort_unstable();
        ids.dedup();
        let status = if !ids.is_empty() {
            "matched"
        } else if pending {
            "pending"
        } else if error.is_some() {
            "failed"
        } else if more {
            "no_matches_yet"
        } else {
            "no_results"
        };
        (ids, status, error)
    }

    /// Reserve a readable observation for every facet that has one. Keep
    /// prior picks, then use the shared relevance order to break ties.
    pub(super) fn prioritize(
        &self,
        picks: &mut Vec<usize>,
        evidence: &[Evidence],
        ranked: &[usize],
        limit: Option<u32>,
    ) {
        let eligible = |&id: &usize| readable(&evidence[id - 1]);
        let mut uncovered: Vec<_> = (0..self.labels.len())
            .map(|i| {
                let (mut ids, _, _) = self.view(i);
                if ids.iter().any(eligible) {
                    ids.retain(eligible);
                }
                ids
            })
            .filter(|ids| !ids.is_empty() && !ids.iter().any(|id| picks.contains(id)))
            .collect();
        while !uncovered.is_empty() && limit.is_none_or(|n| picks.len() < n as usize) {
            let Some((id, _)) = ranked
                .iter()
                .copied()
                .rev()
                .map(|id| (id, uncovered.iter().filter(|ids| ids.contains(&id)).count()))
                .filter(|(_, n)| *n > 0)
                .max_by_key(|(_, n)| *n)
            else {
                break;
            };
            picks.push(id);
            uncovered.retain(|ids| !ids.contains(&id));
        }
    }

    pub(super) fn context(&self, window: &[Value]) -> Value {
        self.labels.iter().enumerate().map(|(facet,label)| {
            let (ids,status,error) = self.view(facet);
            let visible: Vec<_> = ids.iter().filter(|&&id| window.iter().any(|r| r["id"].as_u64()==Some(id as u64))).collect();
            let linked: Vec<_> = window.iter().filter(|row| row["source_relations"].as_array().is_some_and(|edges| {
                edges.iter().any(|edge| edge["seed"].as_u64().is_some_and(|seed| ids.contains(&(seed as usize))))
            })).filter_map(|row| row["id"].as_u64()).collect();
            json!({"question": label, "status":status, "visible_source_ids":visible,"visible_citation_source_ids":linked, "retrieval_error":error,
                "remaining_reason":self.reason(facet)})
        }).collect()
    }

    fn reason(&self, facet: usize) -> Option<&str> {
        self.cells[facet..]
            .iter()
            .step_by(self.labels.len())
            .any(|cell| cell.cursor.available() && cell.error.is_none())
            .then_some(self.remaining_reason.as_deref())
            .flatten()
    }

    pub(super) fn record(&self, fetched: &mut Retrieved, project: Option<&str>) {
        use kagent_core::agent::research_loop::{CitationEvidence, FacetCheck};
        let summary = self.summary(fetched);
        fetched.append_note(&summary);
        if let Some(tool) = &mut fetched.research_tool {
            let receipt = tool
                .source_evidence
                .get_or_insert_with(|| CitationEvidence {
                    project: project.map(str::to_owned),
                    sources: vec![],
                    claims: vec![],
                    facet_summary: None,
                    facets: vec![],
                    facet_trace: None,
                });
            receipt.facet_trace = self.trace.clone();
            receipt.facet_summary = Some(summary);
            // A hit in one index does not clear an error in a second index.
            receipt.facets = self
                .labels
                .iter()
                .enumerate()
                .map(|(i, label)| {
                    let cells = self.cells[i..].iter().step_by(self.labels.len());
                    FacetCheck {
                        question: label.clone(),
                        source_ids: self.view(i).0,
                        failed_indexes: cells.clone().filter(|c| c.error.is_some()).count(),
                        pending_indexes: cells
                            .clone()
                            .filter(|c| c.error.is_none() && c.cursor.next_page == 0)
                            .count(),
                        more_pages: cells
                            .clone()
                            .any(|c| c.error.is_none() && c.cursor.available()),
                    }
                })
                .collect();
        }
    }

    pub(super) fn summary(&self, fetched: &Retrieved) -> String {
        let mut text = String::from("分题检索结果（编号对应各项检索命中的文献）");
        for (facet, label) in self.labels.iter().enumerate() {
            let (ids, status, error) = self.view(facet);
            text.push_str(&format!("\n{label} · "));
            match status {
                "matched" => {
                    let numbered = ids
                        .iter()
                        .map(|id| format!("[{id}]"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    text.push_str(&numbered);
                    if ids
                        .iter()
                        .all(|id| fetched.evidence.get(id - 1).is_none_or(|r| !readable(r)))
                    {
                        text.push_str("（仅有题录，具体结论待核对）");
                    }
                    let mut linked: Vec<_> = fetched
                        .relations()
                        .iter()
                        .filter(|edge| ids.contains(&edge.seed))
                        .map(|edge| edge.related)
                        .collect();
                    linked.sort_unstable();
                    linked.dedup();
                    if !linked.is_empty() {
                        text.push_str("，引文线索");
                        for id in linked {
                            text.push_str(&format!(" [{id}]"));
                        }
                    }
                }
                "pending" => text.push_str("尚未检索完此项"),
                "no_results" => text.push_str("未检出匹配文献"),
                "no_matches_yet" => text.push_str("已查页尚未收录匹配文献"),
                _ => text.push_str("检索未完成"),
            }
            if let Some(error) = error {
                text.push_str(&format!("（{error}）"));
            }
            if let Some(reason) = self.reason(facet) {
                text.push_str(&format!("（{reason}）"));
            }
        }
        for (slot, cell) in self.cells.iter().enumerate() {
            if let Some(gain) = &cell.last_page {
                let index = comparison::index_label(&gain.index);
                let label = &self.labels[slot % self.labels.len()];
                text.push_str(&format!("\n{label} · {index} · "));
                if !cell.cursor.pending.is_empty() {
                    text.push_str(&format!("第 {} 页有待处理记录，", cell.cursor.next_page));
                } else if cell.cursor.available() {
                    text.push_str(&format!(
                        "下一页 {}，",
                        cell.cursor.next_page.saturating_add(1)
                    ));
                }
                text.push_str(&format!(
                    "第 {} 页新增 {} 篇、{} 条分题关联",
                    cell.cursor.next_page, gain.papers, gain.links
                ));
            }
        }
        text
    }
}

pub(super) async fn collect(
    agent: &DesktopAgent<'_>,
    primary: &mut Call<'_>,
    question: &str,
    model: &ModelSelection,
    run: &mut AgentRun,
    requested: coverage::Coverage,
    depth: Depth,
    progress: &mut SearchProgress,
    search: &mut LiteratureSearch,
    fetched: &mut Retrieved,
    saved: &PageCheckpoint<'_>,
) -> Result<(), String> {
    let (main, topic) = comparison::primary_topic(primary)
        .map(|(id, query)| (id.to_owned(), query.to_owned()))
        .ok_or("分题检索需要文献索引。")?;
    let secondary = progress.comparison.as_ref().map(|c| c.index().to_owned());
    let maximum = requested.max_sources.unwrap_or(usize::MAX);
    let allow_pairs = requested.max_sources.is_none()
        && secondary.is_some()
        && coverage::requested_source_pair(question).is_some()
        && dispatch::requested(question);
    let mut pages = 0u32;
    // Each still eligible cursor must have had a chance since the last gain.
    // Never inherit this early-stop condition on explicit continuation.
    let mut unchanged = std::collections::HashSet::new();
    // A failed request keeps its last committed cursor and error in the receipt.
    // Only a later turn may try that position again.
    let mut failed_this_turn = std::collections::HashSet::new();
    let initial_citation_pages = search.citation_pages();
    let plan = progress.subquestions.as_mut().unwrap();
    if let Some(trace) = &mut plan.trace {
        trace.turns = trace.turns.saturating_add(1);
    }
    plan.remaining_reason = None;
    // Freeze the scope before the first request. A successful retry clears its
    // error; the rest of the turn must not fall through to unrelated pages,
    // even when the retry added no new DOI or another index has a page ready.
    let retry_only = plan.has_retry_anchor() && plan.cells.iter().any(|cell| cell.error.is_some());
    loop {
        let plan = progress.subquestions.as_mut().unwrap();
        let prefs = ExtensionPreferences::load(agent.store).await?;
        let full = fetched.evidence.len() >= maximum;
        let can_retry = plan.has_retry_anchor();
        let failed_first_page = plan.needs_first_page_retry();
        let check_secondary = full
            && plan.pending_secondary()
            && secondary.as_deref().is_some_and(|id| prefs.enabled(id));
        if full && !retry_only {
            plan.pending_citations = false;
        }
        if full && !retry_only && !check_secondary && !failed_first_page {
            plan.remaining_reason = Some("已达到本次收录篇数上限".into());
            run.stop_reason = StopReason::Completed;
            break;
        }
        let pages_used = pages + (search.citation_pages() - initial_citation_pages);
        let source = |slot| {
            if plan.uses_secondary(slot) {
                secondary.as_deref().unwrap()
            } else {
                main.as_str()
            }
        };
        let choice = plan
            .cells
            .iter()
            .enumerate()
            .filter(|(i, cell)| {
                let in_scope = if retry_only {
                    cell.error.is_some()
                } else {
                    !full
                        || (check_secondary && plan.uses_secondary(*i))
                        || cell.failed_first_page()
                };
                in_scope
                    && cell.cursor.available()
                    && (cell.error.is_none() || can_retry)
                    && !failed_this_turn.contains(i)
                    && prefs.enabled(source(*i))
            })
            .min_by_key(|(i, cell)| {
                // Read each first page, then use records already fetched before requesting another page.
                let needs_another_page =
                    cell.cursor.next_page > 0 && cell.cursor.pending.is_empty();
                (needs_another_page, cell.cursor.next_page, *i)
            });
        // Citation chasing, quota-based stopping and duplicate-page limits
        // belong to ordinary pagination, never a saved set of failed cells.
        let breadth_complete =
            !retry_only && choice.is_none_or(|(_, cell)| cell.cursor.next_page > 0);
        let page_limit_reached = run
            .max_search_pages
            .is_some_and(|limit| pages_used >= limit);
        let use_saved_rows =
            page_limit_reached && choice.is_some_and(|(_, cell)| !cell.cursor.pending.is_empty());
        if breadth_complete
            && plan.pending_citations
            && !fetched.evidence.is_empty()
            && !use_saved_rows
        {
            if !prefs.enabled("openalex") {
                plan.pending_citations = false;
                let reason = "OpenAlex 已关闭，未能执行所请求的引文检索。";
                if let Some(activity) = &mut fetched.research_tool {
                    activity
                        .search("openalex", "OpenAlex", SearchKind::Citations)
                        .stop(SearchStatus::Skipped, reason);
                }
                fetched.publish_searches(None);
                fetched.append_note(reason);
                continue;
            }
            if page_limit_reached {
                plan.remaining_reason = Some("本轮页数已用完，尚未追引".into());
                fetched.append_note("已达到本轮检索页数上限，可从回执继续追踪引文。");
                run.stop_reason = StopReason::SearchPageLimit;
                break;
            }
            let (reason, note) = fetched
                .review_facet_citations(
                    agent,
                    primary,
                    model,
                    run,
                    question,
                    requested,
                    pages,
                    initial_citation_pages,
                    search,
                    progress,
                    saved,
                )
                .await;
            progress.subquestions.as_mut().unwrap().pending_citations = false;
            saved
                .save(fetched, progress, search, run, Stage::Retrieval)
                .await?;
            if matches!(
                reason,
                StopReason::ToolError | StopReason::ModelError | StopReason::IterationLimit
            ) {
                if let Some(note) = note {
                    fetched.append_note(&note);
                }
                run.stop_reason = reason;
                break;
            }
            continue;
        }
        if breadth_complete
            && !plan.pending_citations
            && pages_used >= requested.min_pages
            && fetched.evidence.len() >= requested.min_sources
            && !check_secondary
        {
            if plan.pending() > 0 {
                plan.remaining_reason = Some("剩余分题所需的数据库已关闭".into());
            }
            if failed_first_page {
                run.stop_reason = StopReason::ToolError;
                if let Some(tool) = &mut fetched.research_tool {
                    tool.status = ResearchToolStatus::Failed;
                }
            } else {
                run.stop_reason = StopReason::Completed;
            }
            break;
        }
        let Some((slot, cell)) = choice else {
            let disabled_work = plan.cells.iter().enumerate().any(|(i, cell)| {
                (!retry_only || cell.error.is_some())
                    && cell.cursor.available()
                    && !prefs.enabled(source(i))
            });
            if fetched.evidence.is_empty() {
                plan.pending_citations = false;
            }
            let failed = plan.cells.iter().any(|cell| cell.error.is_some());
            if disabled_work {
                plan.remaining_reason = Some("剩余分题所需的数据库已关闭".into());
            }
            run.stop_reason = if failed {
                StopReason::ToolError
            } else if disabled_work {
                StopReason::InsufficientEvidence
            } else if retry_only {
                StopReason::Completed
            } else {
                StopReason::EvidenceExhausted
            };
            if failed || fetched.evidence.is_empty() {
                if let Some(tool) = &mut fetched.research_tool {
                    tool.status = if failed {
                        ResearchToolStatus::Failed
                    } else {
                        ResearchToolStatus::NoResults
                    };
                }
            }
            if fetched.evidence.is_empty() {
                fetched.append_note("各分题目前均未取得可引用的文献。");
            }
            break;
        };
        let db = source(slot);
        let label = &plan.labels[slot % plan.labels.len()];
        let buffered = !cell.cursor.pending.is_empty();
        if !buffered && page_limit_reached {
            run.stop_reason = StopReason::SearchPageLimit;
            plan.remaining_reason = Some("已达到本次检索页数上限".into());
            fetched.append_note(&format!(
                "已达到本次检索页数上限，下次从 {label} 的 {} 第 {} 页继续",
                comparison::index_label(db),
                cell.cursor.next_page.saturating_add(1)
            ));
            break;
        }
        if !buffered
            && breadth_complete
            && !unchanged.is_empty()
            && pages_used >= requested.min_pages
            && plan.cells.iter().enumerate().all(|(i, c)| {
                (unchanged.contains(&i) && c.cursor.next_page == cell.cursor.next_page)
                    || !c.cursor.available()
                    || failed_this_turn.contains(&i)
                    || !prefs.enabled(source(i))
            })
        {
            let message = "本轮未发现新证据或新分题关联，仍可从回执继续。";
            plan.remaining_reason = Some(message.into());
            fetched.append_note(message);
            run.stop_reason = if failed_this_turn.is_empty() {
                StopReason::InsufficientEvidence
            } else {
                StopReason::ToolError
            };
            break;
        }
        if allow_pairs
            && !buffered
            && !retry_only
            && !page_limit_reached
            && run
                .max_search_pages
                .is_none_or(|max| max.saturating_sub(pages_used) >= 2)
            && slot + 1 < plan.cells.len()
        {
            let other = source(slot + 1);
            if dispatch::can_pair(plan, slot, db, other, &prefs) {
                Box::pin(dispatch::pair(
                    agent,
                    model,
                    run,
                    plan,
                    slot,
                    &topic,
                    primary.publication_years(),
                    [db, other],
                    fetched,
                    search,
                    &mut failed_this_turn,
                ))
                .await?;
                pages += 2;
                saved
                    .save(fetched, progress, search, run, Stage::Retrieval)
                    .await?;
                continue;
            }
        }
        let query = format!("{topic} {label}");
        let db_label = comparison::index_label(db);
        let command = format!("{db_label} · 分题检索 · {label}");
        let op = agent.console.start(Source::Research, &command)?;
        // Keep capacity for unsearched questions when a total source limit was requested.
        let first_pages = plan.pending().max(1);
        let remaining = maximum.saturating_sub(fetched.evidence.len());
        let page_size = match primary {
            Call::PubmedSearch(_, size) if db == main => *size,
            _ => pubmed::PAGE_SIZE,
        };
        let count = remaining.div_ceil(first_pages).clamp(1, page_size);
        let admission_limit =
            maximum.min(fetched.evidence.len().saturating_add(if first_pages > 1 {
                count
            } else {
                remaining
            }));
        let cell = &mut plan.cells[slot];
        let mut call = if db == "pubmed" {
            let mut pages = match &cell.cursor.pubmed_cursor {
                Some(cursor)
                    if cursor.query() == query && cursor.has_more() == cell.cursor.has_more =>
                {
                    pubmed::SearchPages::resume(cursor)?
                }
                None if cell.cursor.next_page == 0 => {
                    pubmed::SearchPages::new(pubmed::Query::new(&query)?)
                        .with_publication_years(primary.publication_years())
                }
                _ => return Err("保存的分题 PubMed 游标与检索位置不匹配。".into()),
            };
            if pages.publication_years() != primary.publication_years() {
                return Err("保存的分题检索与发表时间条件不符。".into());
            }
            if depth != Depth::Bibliography {
                pages.capture_abstracts();
            }
            Call::PubmedSearch(pages, count)
        } else {
            Call::Source(
                sources::find(db).ok_or("无法恢复分题文献索引。")?,
                &query,
                primary.publication_years(),
            )
        };
        depth.prepare(&mut call);
        if !buffered {
            if let Call::PubmedSearch(pages, _) = &mut call {
                if cell.cursor.next_page == 0
                    && run.max_iterations.saturating_sub(run.iterations) > 1
                {
                    revise_pubmed(agent, pages, model, run, false).await;
                }
            }
            cell.cursor
                .prepare_source_terms(&call, agent, model, run)
                .await;
            op.append(&call.input());
            call.recheck_source(agent).await?;
            fetched.begin_topic(&call, &cell.cursor);
            run.tool_calls += 1;
            pages += 1;
            agent.report_progress(run, Phase::Searching, Some(&command));
            let ticket = dispatch::Ticket::new(slot, cell, db);
            let reply = ticket
                .read(&cell.cursor, &mut call, count, |note| op.append(note))
                .await;
            let enabled = ExtensionPreferences::load(agent.store).await?.enabled(db);
            let result = ticket.verify(reply, enabled);
            plan.record_call(slot, db, result.is_err());
            let cell = &mut plan.cells[slot];
            match result {
                Ok(page) => cell.receive(fetched, &call, page),
                Err(error) => {
                    if let Some(row) = fetched.topic_search(Some((db, db_label))) {
                        row.stop(SearchStatus::Failed, &error);
                    }
                    op.finish(Err(&error));
                    cell.error = Some(error);
                    failed_this_turn.insert(slot);
                    saved
                        .save(fetched, progress, search, run, Stage::Retrieval)
                        .await?;
                    continue;
                }
            }
        }
        let (added, links) =
            plan.cells[slot].admit(fetched, search, &call, admission_limit, buffered, depth);
        op.finish(Ok(&format!(
            "本批新增 {added} 条，累计收录 {} 条。",
            fetched.evidence.len()
        )));
        if added > 0 || links > 0 {
            unchanged.clear();
        } else if !buffered {
            unchanged.insert(slot);
        }
        saved
            .save(fetched, progress, search, run, Stage::Retrieval)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_separate_requested_dimensions_get_queries() {
        assert_eq!(
            dimensions(
                "请综述 AI 筛查，比较准确率、外部验证和计算成本。",
                "AI 筛查",
                &[]
            )
            .unwrap(),
            ["准确率", "外部验证", "计算成本"]
        );
        assert!(dimensions("比较治疗方案 A 和 B", "治疗方案 A 和 B", &[]).is_none());
        assert!(dimensions(
            "综述 AI 筛查的准确率，不要计算成本",
            "AI 筛查",
            &["准确率".into(), "计算成本".into()]
        )
        .is_none());
        assert!(dimensions("检索肝癌诊断", "肝癌诊断", &["肝癌".into(), "诊断".into()]).is_none());
        assert!(dimensions(
            "综述早期筛查在成年人中的准确率。",
            "早期筛查",
            &["成年人".into(), "准确率".into()]
        )
        .is_none());
        assert!(dimensions(
            "综述 AI 筛查的准确率。",
            "AI 筛查",
            &["准确率".into(), "模型虚构的维度".into()]
        )
        .is_none());
    }

    #[test]
    fn a_three_slot_window_keeps_a_pinned_id_and_readable_evidence_for_every_facet() {
        let plan = Plan {
            trace: None,
            labels: ["精度", "验证", "成本"].map(str::to_owned).to_vec(),
            cells: [vec![1, 2, 3], vec![2, 4], vec![5, 6]]
                .map(|ids| Cell {
                    ids,
                    ..Cell::default()
                })
                .into(),
            remaining_reason: None,
            pending_citations: false,
        };
        let evidence: Vec<Evidence> = (1..=6)
            .map(|id| {
                serde_json::from_value(json!({
                    "title":format!("Paper {id}"), "locator":format!("ID {id}"),"urls":[],
                    "text":if id == 6 {"catalog note"} else {"full abstract"},
                    "level":if id == 6 {"目录元数据"} else {"摘要"}
                }))
                .unwrap()
            })
            .collect();
        let mut picks = vec![4];
        plan.prioritize(&mut picks, &evidence, &[6, 4, 2, 3, 1, 5], Some(3));
        assert_eq!(picks, [4, 2, 5]);
        let window = observations(
            &evidence,
            Some(3),
            "综述",
            None,
            ObservationWindow::Synthesis(&picks),
            &[],
        );
        let context = plan.context(&window);
        for facet in context.as_array().unwrap() {
            assert!(!facet["visible_source_ids"].as_array().unwrap().is_empty());
        }
        assert!(window.iter().all(|r| r["level"] == "摘要"));
    }
}

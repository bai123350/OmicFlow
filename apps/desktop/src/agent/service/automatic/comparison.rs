use super::{
    citations::LiteratureSearch,
    retrieval::{revise_pubmed, IndexCursor},
    *,
};
use serde::{Deserialize, Serialize};

/// Public paper indexes that can search the same topic. Project libraries
/// and dataset repositories have different scopes.
pub(super) fn is_paper_index(id: &str) -> bool {
    matches!(
        id,
        "pubmed" | "crossref" | "openalex" | "arxiv" | "doaj" | "nasa-ntrs"
    )
}

pub(super) fn index_label(id: &str) -> &'static str {
    if id == "pubmed" {
        "PubMed"
    } else {
        sources::find(id).map_or("未知论文索引", |source| source.title)
    }
}

pub(super) fn primary_topic<'a>(call: &'a Call<'_>) -> Option<(&'a str, &'a str)> {
    match call {
        Call::PubmedSearch(pages, _) => Some(("pubmed", pages.query().original())),
        Call::Source(source, query, _) if is_paper_index(source.id) => Some((source.id, query)),
        _ => None,
    }
}

pub(super) fn requested_indexes(
    question: &str,
    proposal: Option<&ResearchTool>,
    prefs: &ExtensionPreferences,
    requested_on: NaiveDate,
) -> Result<Option<[&'static str; 2]>, String> {
    let Some(mut pair) = coverage::requested_source_pair(question)
        .filter(|pair| pair.iter().all(|id| is_paper_index(id)))
    else {
        return Ok(None);
    };
    let proposed = match proposal {
        Some(ResearchTool::PubmedSearch { .. }) => "pubmed",
        Some(ResearchTool::SourceSearch { source, .. }) => source,
        Some(ResearchTool::WispStudySearch { .. }) => "wisp-study",
        Some(ResearchTool::PubmedAbstract { .. }) | None => {
            return Err("双库检索需要可用于两个索引的公开主题检索词。".into())
        }
    };
    let years = PublicationYears::from_question_on(question, requested_on)?;
    let available = |id| {
        prefs.enabled(id)
            && (!years.is_restricted()
                || id == "pubmed"
                || sources::find(id).is_some_and(sources::supports_publication_years))
    };
    if available(pair[1]) && (proposed == pair[1] || !available(pair[0])) {
        pair.swap(0, 1);
    }
    Ok(Some(pair))
}

pub(super) fn default_survey_index(
    call: &Call<'_>,
    question: &str,
    requested: coverage::Coverage,
    preferences: &ExtensionPreferences,
) -> Option<String> {
    let (primary, _) = primary_topic(call)?;
    let mut named = coverage::named_sources(question);
    let compare = if requested.min_pages > 1 {
        named.all(|id| id == primary)
    } else {
        // For a fixed bibliography, keep a named database as its search scope.
        requested.min_sources > pubmed::PAGE_SIZE && named.next().is_none()
    };
    if !compare {
        return None;
    }
    ["crossref", "openalex"]
        .into_iter()
        .find(|&id| id != primary && preferences.enabled(id))
        .map(str::to_owned)
}

#[derive(Serialize, Deserialize)]
pub(super) struct IndexComparison {
    index: String,
    #[serde(skip)]
    disabled: bool,
    #[serde(skip)]
    retry_first_page: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    used_pubmed_terms: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cursor: Option<IndexCursor>,
    #[serde(flatten)]
    result: IndexResult,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum IndexResult {
    Pending,
    Searched {
        returned: usize,
        new_sources: usize,
        source_ids: Vec<usize>,
        #[serde(default)]
        total_matches: Option<u64>,
        #[serde(default)]
        has_more: Option<bool>,
    },
    Failed {
        message: String,
    },
}

impl IndexComparison {
    pub(super) fn new(
        index: String,
        primary: Option<&Call<'_>>,
        prefs: &ExtensionPreferences,
    ) -> Result<Self, String> {
        let (first, _) = primary
            .and_then(primary_topic)
            .ok_or("跨库检索需要先选择公开论文索引。")?;
        if !is_paper_index(&index) || !prefs.enabled(&index) || first == index {
            return Err("补充检索需要另一个已启用的公开论文索引。".into());
        }
        Ok(Self {
            index,
            disabled: false,
            retry_first_page: false,
            used_pubmed_terms: false,
            result: IndexResult::Pending,
            cursor: None,
        })
    }

    pub(super) fn pending(&self) -> bool {
        !self.disabled && (matches!(self.result, IndexResult::Pending) || self.retry_first_page)
    }

    fn update_enabled(&mut self, prefs: &ExtensionPreferences) {
        self.disabled = !prefs.enabled(&self.index);
    }

    pub(super) fn failed_first_page(&self) -> bool {
        matches!(self.result, IndexResult::Failed { .. })
            && self.cursor.as_ref().is_none_or(|cursor| {
                cursor.next_page == 0 && cursor.pending.is_empty() && cursor.pubmed_cursor.is_none()
            })
    }

    pub(super) fn prepare_resume(&mut self, prefs: &ExtensionPreferences, retry_first_page: bool) {
        self.update_enabled(prefs);
        self.retry_first_page = retry_first_page;
    }

    pub(super) fn paused(&self) -> bool {
        self.disabled && (self.resumable() || self.failed_first_page())
    }

    // A disabled source is skipped for this turn, but keeps its durable cursor.
    pub(super) fn resumable(&self) -> bool {
        matches!(self.result, IndexResult::Pending) || self.has_next_page()
    }

    fn topic<'a>(&mut self, primary: &'a Call<'_>) -> Option<(&'a str, &'a str)> {
        let (index, original) = primary_topic(primary)?;
        if let Call::PubmedSearch(pages, _) = primary {
            let query = pages.query();
            if self.pending() {
                self.used_pubmed_terms = query.terms() != original;
            }
            // Before local aliases were shared, only a model-rewritten query
            // used its English terms in the secondary index. Its page cursor
            // must continue the original choice even if a new alias now exists.
            if self.used_pubmed_terms || query.was_reformulated() {
                return Some((index, query.terms()));
            }
        }
        Some((index, original))
    }

    // A legacy comparison may report more matches without having saved a
    // usable cursor. Only continue from a page actually committed by an adapter.
    pub(super) fn can_continue(&self) -> bool {
        !self.disabled && self.has_next_page()
    }

    pub(super) fn should_read_next(&self, primary_available: bool, primary: &IndexCursor) -> bool {
        self.pending()
            || (self.can_continue()
                && (!primary_available || (primary.pending.is_empty() && self.buffered())))
    }

    fn has_next_page(&self) -> bool {
        matches!(self.result, IndexResult::Searched { .. })
            && self.cursor.as_ref().is_some_and(|c| {
                c.next_page > 0
                    && c.available()
                    && (!self.is_pubmed()
                        || c.pubmed_cursor
                            .as_ref()
                            .is_some_and(|p| p.offset() > 0 && (!c.has_more || p.has_more())))
            })
    }

    pub(super) fn buffered(&self) -> bool {
        self.cursor.as_ref().is_some_and(|c| !c.pending.is_empty())
    }

    pub(super) fn total(&self) -> Option<u64> {
        self.cursor.as_ref().and_then(|c| c.last_total)
    }

    pub(super) fn is_pubmed(&self) -> bool {
        self.index == "pubmed"
    }

    pub(super) fn pubmed_abstract_call(&self) -> Result<Option<Call<'static>>, String> {
        if !self.is_pubmed() || !matches!(self.result, IndexResult::Searched { .. }) {
            return Ok(None);
        }
        let Some(cursor) = self
            .cursor
            .as_ref()
            .and_then(|cursor| cursor.pubmed_cursor.as_ref())
        else {
            return Ok(None);
        };
        let mut pages = pubmed::SearchPages::resume(cursor)?;
        pages.capture_abstracts();
        Ok(Some(Call::PubmedSearch(pages, pubmed::PAGE_SIZE)))
    }

    pub(super) fn index(&self) -> &str {
        &self.index
    }

    pub(super) fn label(&self) -> &'static str {
        index_label(&self.index)
    }

    /// A paged primary search can supply many newer papers. Reserve the remaining
    /// synthesis slots for both actual indexes after honoring the explicit picks.
    pub(super) fn synthesis_priority(
        &self,
        primary: Option<&str>,
        evidence: &[Evidence],
        kept: &[usize],
        limit: Option<u32>,
        ranked: &[usize],
    ) -> Vec<usize> {
        let mut selected = kept.to_vec();
        let IndexResult::Searched { source_ids, .. } = &self.result else {
            return selected;
        };
        let Some(primary) = primary else {
            return selected;
        };
        let remaining = limit
            .map_or(usize::MAX, |n| n as usize)
            .saturating_sub(selected.len());
        if remaining == 0 || source_ids.is_empty() {
            return selected;
        }
        let secondary: std::collections::HashSet<_> = source_ids.iter().copied().collect();
        // Only actual provider evidence counts. Historical unknown provenance
        // and unrelated OpenAlex citation neighbors cannot represent this query.
        let coverage = |id: usize, row: &Evidence| {
            (
                row.providers.iter().any(|name| name == primary),
                secondary.contains(&id) && row.providers.contains(&self.index),
            )
        };
        let mut need_primary = true;
        let mut need_secondary = true;
        for &id in kept {
            if let Some(row) = id.checked_sub(1).and_then(|i| evidence.get(i)) {
                let (first, second) = coverage(id, row);
                need_primary &= !first;
                need_secondary &= !second;
            }
        }
        // A shared paper can represent both indexes in one slot. With room for
        // both, prefer distinct contributions at equivalent evidence levels.
        for _ in 0..remaining.min(2) {
            if !need_primary && !need_secondary {
                break;
            }
            let candidate = ranked
                .iter()
                .copied()
                .enumerate()
                .filter_map(|(rank, id)| {
                    let row = &evidence[id - 1];
                    let (first, second) = coverage(id, row);
                    let hits =
                        usize::from(need_primary && first) + usize::from(need_secondary && second);
                    if hits == 0 || selected.contains(&id) {
                        return None;
                    }
                    let abstract_read =
                        row.text.is_some() && matches!(row.level.as_str(), "摘要" | "全文节选");
                    Some((
                        (
                            remaining == 1 && hits == 2,
                            abstract_read,
                            first != second,
                            std::cmp::Reverse(rank),
                        ),
                        id,
                        first,
                        second,
                    ))
                })
                .max_by_key(|entry| entry.0);
            let Some((_, id, first, second)) = candidate else {
                break;
            };
            selected.push(id);
            need_primary &= !first;
            need_secondary &= !second;
        }
        selected
    }

    /// Counts describe the whole search. Only the citation IDs included in
    /// this exact model request can be inspected or cited.
    pub(super) fn model_context(&self, window: &[Value]) -> Value {
        match &self.result {
            IndexResult::Pending if self.disabled => {
                json!({"index":self.index,"status":"disabled"})
            }
            IndexResult::Pending => json!({"index":self.index,"status":"pending"}),
            IndexResult::Failed { message } => {
                json!({"index":self.index,"status":"failed","message":message})
            }
            IndexResult::Searched {
                returned,
                new_sources,
                source_ids,
                total_matches,
                has_more,
            } => {
                let visible: Vec<_> = window
                    .iter()
                    .filter_map(|row| row["id"].as_u64())
                    .filter(|id| usize::try_from(*id).is_ok_and(|id| source_ids.contains(&id)))
                    .collect();
                json!({"index":self.index,"status":"searched","returned":returned,"new_sources":new_sources,
                       "total_matches":total_matches,"has_more":has_more,"can_continue":self.can_continue(),
                       "visible_source_ids":visible})
            }
        }
    }

    pub(super) async fn collect(
        &mut self,
        primary: &Call<'_>,
        primary_terms: Option<&str>,
        agent: &DesktopAgent<'_>,
        model: &ModelSelection,
        run: &mut AgentRun,
        search: &mut LiteratureSearch,
        collected: &mut Retrieved,
        maximum: usize,
        page_size: usize,
        capture_abstracts: bool,
    ) -> Result<Option<usize>, String> {
        self.update_enabled(&ExtensionPreferences::load(agent.store).await?);
        if self.disabled {
            return Ok(None);
        }
        let (first, query) = self.topic(primary).ok_or("原文献索引不能用于跨库检索。")?;
        let query = primary_terms.unwrap_or(query);
        let years = primary.publication_years();
        if !is_paper_index(&self.index) || first == self.index {
            return Err("保存的补充检索来源与主库不匹配。".into());
        }
        let first_page = self.pending();
        // Keep the durable failure until a page arrives, including if this attempt is stopped.
        self.retry_first_page = false;
        if !first_page && !self.can_continue() {
            return Err("没有已确认的补充检索分页位置。".into());
        }
        let buffered = self.buffered();
        let next = self.cursor.as_ref().map_or(0, |c| c.next_page);
        let label = if buffered {
            format!("{} · 补充检索 · 补入第 {next} 批剩余题录", self.label())
        } else if first_page {
            format!("{} · 补充检索", self.label())
        } else {
            format!(
                "{} · 补充检索 · 第 {} 批",
                self.label(),
                u64::from(next) + 1
            )
        };
        let op = agent.console.start(Source::Research, &label)?;
        let before = collected.evidence.len();
        let count = maximum
            .saturating_sub(before)
            .clamp(1, pubmed::PAGE_SIZE)
            .min(page_size.max(1));
        let mut call = if self.is_pubmed() {
            let mut pages = if first_page {
                pubmed::SearchPages::new(pubmed::Query::new(query)?).with_publication_years(years)
            } else {
                let saved = self
                    .cursor
                    .as_ref()
                    .and_then(|c| c.pubmed_cursor.as_ref())
                    .filter(|c| c.query() == query && (c.has_more() || buffered))
                    .ok_or("保存的 PubMed 补充检索位置与原主题不符。")?;
                let pages = pubmed::SearchPages::resume(saved)?;
                if pages.publication_years() != years {
                    return Err("保存的 PubMed 补充检索位置与发表年份条件不符。".into());
                }
                pages
            };
            // Preserve synthesis if the primary already produced evidence.
            if first_page && (before == 0 || run.max_iterations.saturating_sub(run.iterations) > 1)
            {
                revise_pubmed(agent, &mut pages, model, run, false).await;
            }
            if capture_abstracts {
                pages.capture_abstracts();
            }
            Call::PubmedSearch(pages, count)
        } else {
            Call::Source(
                sources::find(&self.index).ok_or("补充检索来源已不可用。")?,
                query,
                years,
            )
        };
        let cursor = self.cursor.get_or_insert_with(IndexCursor::default);
        cursor.prepare_source_terms(&call, agent, model, run).await;
        op.append(&call.input());
        let prefs = ExtensionPreferences::load(agent.store).await?;
        if !prefs.enabled(&self.index) {
            self.disabled = true;
            op.finish(Err("补充来源已关闭。"));
            return Ok(None);
        }
        let result = async {
            if buffered {
                return Ok(None);
            }
            collected.begin_topic(Some((&self.index, index_label(&self.index))));
            run.tool_calls += 1;
            agent.report_progress(run, Phase::Searching, Some(&label));
            cursor
                .fetch(&mut call, count, |message| op.append(message))
                .await
                .map(Some)
        }
        .await;
        let page = match result {
            Ok(page) => page,
            Err(message) => {
                op.finish(Err(&message));
                if first_page {
                    self.result = IndexResult::Failed {
                        message: message.clone(),
                    };
                }
                return Err(format!("{label}未完成。{message}"));
            }
        };
        let returned = page.as_ref().map_or(0, |page| page.records.len());
        if page.is_some() {
            if let Some(search) =
                collected.topic_search(Some((&self.index, index_label(&self.index))))
            {
                search.page(returned);
            }
        }
        let cursor = self.cursor.get_or_insert_with(IndexCursor::default);
        if let Some(page) = page {
            cursor.accept(page, &call);
        }
        let ids = cursor.take_records(&mut collected.evidence, search, maximum);
        if capture_abstracts {
            if let Call::PubmedSearch(pages, _) = &call {
                for &id in &ids {
                    super::synthesis_evidence::promote_cached_abstract(
                        pages,
                        &mut collected.evidence[id - 1],
                    );
                }
            }
        }
        let added = collected.evidence.len() - before;
        if let Some(search) = collected.topic_search(Some((&self.index, index_label(&self.index))))
        {
            search.added += added;
        }
        let mut summary = if buffered {
            format!(
                "从已取得的题录补入 {added} 条，累计取得 {} 条。",
                collected.evidence.len()
            )
        } else {
            format!(
                "本库返回 {returned} 条，本批新增 {added} 条，累计取得 {} 条。",
                collected.evidence.len()
            )
        };
        if let Some(total) = cursor.last_total {
            summary.push_str(&format!("本库共匹配 {total} 条。"));
        }
        if cursor.has_more {
            summary.push_str("本库仍有后续结果。");
        }
        if !cursor.pending.is_empty() {
            summary.push_str(&format!(
                "本批还有 {} 条已取题录可在续检时收录。",
                cursor.pending.len()
            ));
        }
        if ids.is_empty() {
            op.no_results(&summary);
        } else {
            op.append(&summary);
            for id in &ids {
                op.append(&collected.evidence[id - 1].console_output(*id));
            }
            op.finish(Ok(""));
        }
        if first_page {
            self.result = IndexResult::Searched {
                returned: 0,
                new_sources: 0,
                source_ids: Vec::new(),
                total_matches: None,
                has_more: None,
            };
        }
        if let IndexResult::Searched {
            returned: all,
            new_sources,
            source_ids,
            total_matches,
            has_more,
        } = &mut self.result
        {
            *all += returned;
            *new_sources += added;
            for id in ids {
                if !source_ids.contains(&id) {
                    source_ids.push(id);
                }
            }
            *total_matches = cursor.last_total;
            *has_more = Some(cursor.has_more);
        }
        Ok(Some(added))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secondary_pages_keep_the_pubmed_terms_chosen_when_the_comparison_started() {
        let pending = || {
            serde_json::from_value::<IndexComparison>(
                json!({"index":"crossref","status":"pending"}),
            )
            .unwrap()
        };
        let primary = |query| {
            Call::PubmedSearch(
                pubmed::SearchPages::new(pubmed::Query::new(query).unwrap()),
                5,
            )
        };
        let melanoma = primary("黑色素瘤");
        let mut comparison = pending();
        assert_eq!(comparison.topic(&melanoma), Some(("pubmed", "melanoma")));
        comparison.cursor = Some(IndexCursor {
            next_page: 1,
            ..Default::default()
        });
        comparison.result = IndexResult::Searched {
            returned: 1,
            new_sources: 1,
            source_ids: vec![1],
            total_matches: Some(2),
            has_more: Some(true),
        };
        let mut saved = json!(comparison);
        let reopen = |saved: &Value| {
            let comparison = IndexComparison::deserialize(saved).unwrap();
            assert!(comparison.can_continue());
            comparison
        };
        assert_eq!(
            reopen(&saved).topic(&melanoma),
            Some(("pubmed", "melanoma"))
        );

        saved.as_object_mut().unwrap().remove("used_pubmed_terms");
        let mut legacy = reopen(&saved);
        assert_eq!(legacy.topic(&melanoma), Some(("pubmed", "黑色素瘤")));
        let mut rewritten = pubmed::SearchPages::new(pubmed::Query::new("黑色素瘤").unwrap());
        rewritten
            .apply_reformulation("malignant melanoma".into())
            .unwrap();
        let rewritten = Call::PubmedSearch(rewritten, 5);
        assert_eq!(
            legacy.topic(&rewritten),
            Some(("pubmed", "malignant melanoma"))
        );

        let fielded = primary("melanoma[tiab]");
        assert_eq!(
            pending().topic(&fielded),
            Some(("pubmed", "melanoma[tiab]"))
        );
    }

    #[test]
    fn continuing_an_exhausted_primary_requires_a_saved_secondary_position() {
        use super::super::retrieval::SearchProgress;
        let row = paper(&["crossref"], false);
        let mut old = json!({"next_page":1,"has_more":false,"pending":[],"last_total":0,
            "comparison":{"index":"crossref","status":"searched","returned":5,"new_sources":4,
                          "source_ids":[1,2,3,4],"total_matches":11,"has_more":true}});
        let parse = |value: &Value| SearchProgress::deserialize(value).unwrap();
        assert!(!parse(&old).can_continue());
        old["comparison"]["cursor"] =
            json!({"next_page":2,"has_more":false,"pending":[row],"last_total":8});
        let progress = parse(&old);
        assert!(progress.can_continue());
        assert!(progress.primary.pending.is_empty());
        let second = progress.comparison.as_ref().unwrap();
        assert!(second.buffered() && !second.pending());
        assert_eq!(second.cursor.as_ref().unwrap().next_page, 2);
        let restored = parse(&json!(progress));
        assert_eq!(
            restored.comparison.unwrap().cursor.unwrap().pending.len(),
            1
        );
        old["comparison"]["index"] = json!("pubmed");
        assert!(!parse(&old).can_continue());
        old["comparison"]["cursor"]["pending"] = json!([]);
        old["comparison"]["cursor"]["has_more"] = true.into();
        old["comparison"]["cursor"]["pubmed_cursor"] = json!({
            "original_query":"sleep","sent_query":"sleep","offset":5,"seen_pmids":["101"],
            "finished":false,"include_abstracts":false});
        assert!(parse(&old).can_continue());
    }

    fn paper(providers: &[&str], abstract_read: bool) -> Evidence {
        Evidence {
            bibliography: Default::default(),
            wisp_study: None,
            providers: providers.iter().map(|name| (*name).into()).collect(),
            identity_urls: Vec::new(),
            pmid: None,
            locator: String::new(),
            urls: Vec::new(),
            title: "Paper".into(),
            text: abstract_read.then(|| "From the actual abstract.".into()),
            level: if abstract_read { "摘要" } else { "题录" }.into(),
        }
    }

    #[test]
    fn synthesis_honors_picks_and_uses_the_remaining_slots_for_actual_comparison_evidence() {
        let primary = Call::PubmedSearch(
            pubmed::SearchPages::new(pubmed::Query::new("sleep").unwrap()),
            5,
        );
        let comparison: IndexComparison =
            serde_json::from_value(json!({"index":"crossref","status":"searched",
            "returned":3,"new_sources":2,"source_ids":[1,2,3]}))
            .unwrap();
        let evidence = [
            paper(&["pubmed", "crossref"], false),
            paper(&["crossref"], true),
            paper(&["crossref"], false),
            paper(&["pubmed"], true),
            paper(&[], true),
            paper(&["openalex"], true),
        ];
        let picks = |kept: &[usize], limit| {
            comparison.synthesis_priority(
                primary_topic(&primary).map(|(id, _)| id),
                &evidence,
                kept,
                Some(limit),
                &relevance::ordered(&evidence, "sleep", None),
            )
        };
        assert_eq!(picks(&[], 1), [1]);
        assert_eq!(picks(&[], 2), [4, 2]);
        assert_eq!(picks(&[5, 6], 2), [5, 6]);
        assert_eq!(picks(&[6], 2), [6, 1]);
        assert_eq!(picks(&[3], 2), [3, 4]);
        // Old checkpoints can supply the set of hits but cannot assert totals
        // or provider attribution they never stored.
        let context = comparison.model_context(&[json!({"id":2}), json!({"id":6})]);
        assert!(context["total_matches"].is_null() && context["has_more"].is_null());
        assert_eq!(context["visible_source_ids"], json!([2]));
        assert!(context.get("source_ids").is_none());
        let unknown: IndexComparison =
            serde_json::from_value(json!({"index":"missing","status":"pending"})).unwrap();
        assert_eq!(unknown.label(), "未知论文索引");
        assert!(unknown
            .model_context(&[])
            .get("visible_source_ids")
            .is_none());
    }
}

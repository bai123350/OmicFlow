use super::{Evidence, Retrieved};
use crate::{
    agent::service::DesktopAgent,
    research::{
        extensions::ExtensionPreferences,
        pubmed,
        sources::{self, CitationBatch, CitationCheckReason, CitationDirection},
    },
    servers::local_console::{trace, Source},
};
use kagent_core::agent::research_loop::{
    AgentRun, Phase, PubmedBibliography, PubmedSource, RelationDirection, SearchKind, SearchStatus,
    SourceRelation,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

#[derive(Default, serde::Deserialize, Serialize)]
pub(super) struct LiteratureSearch {
    identities: HashMap<String, usize>,
    references: HashSet<usize>,
    cited_by: HashSet<usize>,
    pub(super) abstracts_attempted: HashSet<usize>,
    pub(super) last_expansion: Option<Value>,
}

#[derive(Serialize)]
pub(super) struct CitationCandidate {
    pub id: usize,
    pub directions: Vec<CitationDirection>,
}

pub(super) fn candidate_request_bytes(row: &Evidence, id: usize) -> usize {
    if seed_url(row).is_none() {
        return 0;
    }
    // This list is sent alongside the observations in the same JSON string.
    let candidate = CitationCandidate {
        id,
        directions: vec![
            CitationDirection::References,
            CitationDirection::CitedBy,
            CitationDirection::Both,
        ],
    };
    json!(json!(candidate).to_string()).to_string().len() + 1
}

impl LiteratureSearch {
    pub(super) fn pubmed_bibliography(
        &self,
        project: Option<&str>,
        evidence: &[Evidence],
    ) -> Option<PubmedBibliography> {
        let mut sources = Vec::new();
        for (index, row) in evidence.iter().enumerate() {
            if let Some(pmid) = &row.pmid {
                sources.push(PubmedSource {
                    id: index + 1,
                    pmid: pmid.clone(),
                });
            }
        }
        // OpenAlex returns a verified PMID as an identity alias even when the
        // display link is a DOI. Plain titles, prose and trace output are never consulted.
        for (key, &id) in &self.identities {
            if id > 0 && id <= evidence.len() {
                if let Some(pmid) = crate::research::pubmed::id_from_url(key) {
                    sources.push(PubmedSource {
                        id,
                        pmid: pmid.into(),
                    });
                }
            }
        }
        PubmedBibliography::new(project, sources)
    }

    pub(super) fn valid_for(&self, count: usize) -> bool {
        self.identities
            .values()
            .chain(&self.references)
            .chain(&self.cited_by)
            .chain(&self.abstracts_attempted)
            .all(|id| (1..=count).contains(id))
    }

    pub(super) fn citation_pages(&self) -> u32 {
        (self.references.len() + self.cited_by.len()) as u32
    }

    // New observations can identify a work by more than one persistent ID.
    // Register aliases even for an existing item, without renumbering it.
    pub(super) fn add(
        &mut self,
        evidence: &mut Vec<Evidence>,
        row: Evidence,
        aliases: impl IntoIterator<Item = String>,
        limit: usize,
    ) -> Option<usize> {
        self.add_bounded(evidence, row, aliases, limit)
            .ok()
            .flatten()
    }

    /// Return the unconsumed row only for a capacity limit. A contradictory
    /// identity cannot become valid by replaying it at a larger limit.
    pub(super) fn add_bounded(
        &mut self,
        evidence: &mut Vec<Evidence>,
        row: Evidence,
        aliases: impl IntoIterator<Item = String>,
        limit: usize,
    ) -> Result<Option<usize>, Evidence> {
        self.admit(evidence, row, aliases, limit, None)
    }

    /// A metadata read can reveal a DOI that was absent from the initial search.
    /// Check all aliases against the requested source before changing any evidence.
    pub(super) fn include_abstract(
        &mut self,
        evidence: &mut Vec<Evidence>,
        id: usize,
        article: pubmed::Evidence,
    ) -> Result<(), String> {
        let mut row = Evidence::from(article);
        let text = row.text.take();
        let limit = evidence.len();
        if !matches!(self.admit(evidence, row, [], limit, Some(id)), Ok(Some(_))) {
            return Err(format!(
                "来源 [{id}] 的 PubMed 补读标识与已有书目冲突，未合并本次回执。"
            ));
        }
        let saved = &mut evidence[id - 1];
        if saved.level != "全文节选" {
            if let Some(text) = text {
                saved.level = "摘要".into();
                saved.text = Some(text);
            } else if saved.level != "摘要" {
                saved.level = "题录（未收录摘要）".into();
                saved.text = None;
            }
        }
        self.abstracts_attempted.insert(id);
        Ok(())
    }

    fn admit(
        &mut self,
        evidence: &mut Vec<Evidence>,
        row: Evidence,
        aliases: impl IntoIterator<Item = String>,
        limit: usize,
        expected: Option<usize>,
    ) -> Result<Option<usize>, Evidence> {
        let keys: Vec<_> = std::iter::once(row.locator.clone())
            .chain(
                row.urls
                    .iter()
                    .filter(|url| sources::citation_seed_supported(url))
                    .map(|s| s.to_ascii_lowercase()),
            )
            .chain(aliases)
            .chain(row.identity_urls.iter().map(|url| url.to_ascii_lowercase()))
            .chain(
                row.pmid
                    .as_ref()
                    .map(|id| format!("https://pubmed.ncbi.nlm.nih.gov/{id}/")),
            )
            .map(|key| match crate::research::pubmed::id_from_url(&key) {
                Some(id) => format!("https://pubmed.ncbi.nlm.nih.gov/{id}/"),
                None => key,
            })
            .collect();
        let mut owners = keys
            .iter()
            .filter_map(|key| self.identities.get(key).copied());
        let existing = owners.next();
        if expected.is_some_and(|id| existing != Some(id) || !(1..=evidence.len()).contains(&id))
            || owners.any(|owner| Some(owner) != existing)
        {
            return Ok(None);
        }
        // A matching DOI does not establish identity when the two records
        // explicitly disagree on PMID (and conversely). Include older aliases
        // from previous observations, even when the first display row lacks them.
        let mut identifiers = [None; 3];
        let prior = existing.into_iter().flat_map(|owner| {
            self.identities
                .iter()
                .filter_map(move |(key, &id)| (id == owner).then_some(key))
        });
        for key in keys.iter().chain(prior) {
            let kind = if key.starts_with("https://doi.org/") {
                0
            } else if key.starts_with("https://pubmed.ncbi.nlm.nih.gov/") {
                1
            } else if key.starts_with("https://openalex.org/") {
                2
            } else {
                continue;
            };
            let identity = if kind == 1 {
                key.trim_end_matches('/')
            } else {
                key.as_str()
            };
            if identifiers[kind]
                .replace(identity)
                .is_some_and(|old| old != identity)
            {
                return Ok(None);
            }
        }
        let id = if let Some(existing) = existing {
            let stored = &mut evidence[existing - 1];
            stored.bibliography.fill_missing(&row.bibliography);
            // A PubMed facet can deliver the first abstract for an earlier
            // catalog entry. A display locator alone cannot transfer a passage.
            let stored_has_passage = matches!(stored.level.as_str(), "摘要" | "全文节选")
                && stored
                    .text
                    .as_deref()
                    .is_some_and(|text| !text.trim().is_empty());
            if !stored_has_passage
                && row.level == "摘要"
                && row.pmid.is_some()
                && row.providers.iter().any(|id| id == "pubmed")
                && row
                    .text
                    .as_deref()
                    .is_some_and(|text| !text.trim().is_empty())
                && keys.iter().any(|key| {
                    sources::citation_seed_supported(key)
                        && self.identities.get(key) == Some(&existing)
                })
            {
                stored.level = row.level;
                stored.text = row.text;
            }
            // A work first found via OpenAlex can later enter the PubMed
            // cursor's metadata cache and become eligible for abstract reading.
            if let Some(pmid) = row.pmid {
                stored.pmid = Some(pmid);
            }
            for provider in &row.providers {
                stored.record_provider(provider);
            }
            for url in row.urls {
                if !stored.urls.iter().any(|known| {
                    known == &url
                        || (url.starts_with("https://doi.org/") && known.eq_ignore_ascii_case(&url))
                }) {
                    stored.urls.push(url);
                }
            }
            existing
        } else {
            if evidence.len() >= limit {
                return Err(row);
            }
            evidence.push(row);
            evidence.len()
        };
        for key in keys {
            self.identities.insert(key, id);
        }
        Ok(Some(id))
    }

    fn add_linked(
        &mut self,
        evidence: &mut Vec<Evidence>,
        record: sources::Record,
        pmid: Option<String>,
        maximum: usize,
    ) -> Option<usize> {
        // The canonical link on an OpenAlex result can be its DOI, while an
        // ordinary search returns the same work with its OpenAlex URL.
        let work = format!("https://openalex.org/{}", record.id).to_ascii_lowercase();
        let aliases = std::iter::once(work)
            .chain(pmid.map(|id| format!("https://pubmed.ncbi.nlm.nih.gov/{id}/")));
        let row = Evidence {
            bibliography: Default::default(),
            wisp_study: None,
            identity_urls: record.identity_urls,
            providers: vec!["openalex".into()],
            pmid: None,
            locator: format!("OpenAlex · {}", record.id),
            level: "目录元数据".into(),
            title: record.title,
            text: record.detail,
            urls: vec![record.url],
        };
        self.add(evidence, row, aliases, maximum)
    }

    pub(super) fn candidates(
        &self,
        window: &[Value],
        evidence: &[Evidence],
        remaining_pages: u32,
    ) -> Vec<CitationCandidate> {
        if remaining_pages == 0 {
            return Vec::new();
        }
        window
            .iter()
            .filter_map(|observation| {
                let id = observation["id"].as_u64()? as usize;
                seed_url(&evidence[id - 1])?;
                let mut directions = Vec::new();
                if !self.references.contains(&id) {
                    directions.push(CitationDirection::References);
                }
                if !self.cited_by.contains(&id) {
                    directions.push(CitationDirection::CitedBy);
                }
                if directions.len() == 2 && remaining_pages >= 2 {
                    directions.push(CitationDirection::Both);
                }
                (!directions.is_empty()).then_some(CitationCandidate { id, directions })
            })
            .collect()
    }

    pub(super) async fn follow(
        &mut self,
        agent: &DesktopAgent<'_>,
        retrieved: &mut Retrieved,
        run: &mut AgentRun,
        seed: usize,
        direction: CitationDirection,
        maximum: usize,
        years: super::PublicationYears,
    ) -> Result<(), String> {
        let url = seed_url(&retrieved.evidence[seed - 1]).ok_or("所选来源缺少可追引的标识。")?;
        let activity = retrieved
            .research_tool
            .as_mut()
            .ok_or("缺少本次文献检索记录。")?;
        let legacy = self.citation_pages() > 0
            && !activity
                .database_searches
                .iter()
                .any(|s| s.kind == SearchKind::Citations);
        let receipt = activity.search("openalex", "OpenAlex", SearchKind::Citations);
        receipt.partial_history |= legacy;
        receipt.begin();
        if !ExtensionPreferences::load(agent.store)
            .await?
            .enabled("openalex")
        {
            let error = "OpenAlex MCP 已关闭，已停止追引。";
            receipt.stop(SearchStatus::Skipped, error);
            trace::database_searches(&activity.database_searches, None);
            return Err(error.into());
        }
        let label = "OpenAlex MCP · 追踪引文";
        let direction_label = match direction {
            CitationDirection::References => "参考文献",
            CitationDirection::CitedBy => "引用此文献的研究",
            CitationDirection::Both => "参考文献与引用此文献的研究",
        };
        let op = agent.console.start(Source::Research, label)?;
        op.append(&format!("来源 [{seed}] · {direction_label}\n{url}"));
        let filters = years
            .description()
            .map(|description| format!("{} · {description}", years.label()));
        if let Some(description) = &filters {
            op.append(description);
        }
        let identifier = if crate::models::contains_provider_key(url) {
            "〔已隐藏凭据〕".into()
        } else {
            url.to_owned()
        };
        let query = |name: &str| format!("来源 [{seed}] · {name} · {identifier}");
        run.tool_calls += 1;
        agent.report_progress(run, Phase::Searching, Some(label));
        trace::database_searches(
            &activity.database_searches,
            Some(("openalex", SearchKind::Citations)),
        );
        let result = sources::expand_mounted_citations_in_years(url, direction, years).await;
        // A cancelled request has not delivered this direction to the bibliography.
        if direction != CitationDirection::CitedBy {
            self.references.insert(seed);
        }
        if direction != CitationDirection::References {
            self.cited_by.insert(seed);
        }
        let previous = retrieved.evidence.len();
        let mut errors = Vec::new();
        let mut confirmed = Vec::new();
        let mut pending = Vec::new();
        let mut pending_count = 0;
        let mut retracted_count = 0;
        match result {
            Ok(neighbors) => {
                // OpenAlex returned a work whose identifier the adapter checked
                // against the seed before issuing either directional query.
                retrieved.evidence[seed - 1].record_provider("openalex");
                for (batch, relation, name) in [
                    (
                        neighbors.references,
                        RelationDirection::References,
                        "参考文献",
                    ),
                    (
                        neighbors.cited_by,
                        RelationDirection::CitedBy,
                        "引用此文献的研究",
                    ),
                ] {
                    let Some(CitationBatch {
                        records,
                        error,
                        pending_checks,
                        excluded_retracted,
                    }) = batch
                    else {
                        continue;
                    };
                    if excluded_retracted > 0 {
                        retracted_count += excluded_retracted;
                        op.append(&format!(
                            "{name} · 排除 {excluded_retracted} 条 OpenAlex 标记为已撤稿的记录。"
                        ));
                    }
                    if !pending_checks.is_empty() {
                        pending_count += pending_checks.len();
                        pending.push(json!({"direction":relation, "count":pending_checks.len()}));
                    }
                    for check in pending_checks {
                        let issue = match check.reason {
                            CitationCheckReason::YearOrder => format!(
                                "年份顺序待核（起始论文 {} 年，关联论文 {} 年）",
                                check
                                    .seed_year
                                    .map(|y| y.to_string())
                                    .unwrap_or_else(|| "未知".into()),
                                check
                                    .related_year
                                    .map(|y| y.to_string())
                                    .unwrap_or_else(|| "未知".into())
                            ),
                            CitationCheckReason::ConflictingIdentifiers => {
                                "同一作品的出版标识存在冲突，版本待核".into()
                            }
                        };
                        op.append(&format!("{name} · {issue}\n{}\n{}", check.title, check.url));
                    }
                    let receipt = activity.search("openalex", "OpenAlex", SearchKind::Citations);
                    receipt.begin_batch(1, &query(name), filters.clone());
                    if let Some(error) = error {
                        receipt.stop(SearchStatus::Failed, &error);
                        errors.push(format!("{name}：{error}"));
                    } else {
                        receipt.page(records.len());
                    }
                    for entry in records {
                        let Some(related) = self.add_linked(
                            &mut retrieved.evidence,
                            entry.record,
                            entry.pmid,
                            maximum,
                        ) else {
                            continue;
                        };
                        if related == seed {
                            continue;
                        }
                        let edge = SourceRelation {
                            seed,
                            related,
                            direction: relation,
                        };
                        if !activity.source_relations.contains(&edge) {
                            confirmed.push(edge);
                            activity.source_relations.push(edge);
                        }
                    }
                }
            }
            Err(error) => {
                activity
                    .search("openalex", "OpenAlex", SearchKind::Citations)
                    .begin_batch(1, &query(direction_label), filters);
                errors.push(format!("{direction_label}：{error}"));
            }
        }
        let added = retrieved.evidence.len() - previous;
        let receipt = activity.search("openalex", "OpenAlex", SearchKind::Citations);
        receipt.added += added;
        if !errors.is_empty() {
            receipt.stop(SearchStatus::Failed, &errors.join("；"));
        }
        trace::database_searches(&activity.database_searches, None);
        let summary = format!(
            "本批新增 {added} 条，累计取得 {} 条，OpenAlex 收录的引文关系 {} 条。",
            retrieved.evidence.len(),
            confirmed.len()
        );
        op.append(&summary);
        for (i, row) in retrieved.evidence[previous..].iter().enumerate() {
            op.append(&row.console_output(previous + i + 1));
        }
        let mut notes = Vec::new();
        if !pending.is_empty() {
            notes.push(format!("沿来源 [{seed}] 追引时，有 {pending_count} 条记录的出版年份或版本标识待核，已从本次追引结果中排除。可在执行记录中查看题名与链接。"));
        }
        if retracted_count > 0 {
            notes.push(format!(
                "沿来源 [{seed}] 追引时，排除了 {retracted_count} 条 OpenAlex 标记为已撤稿的记录。"
            ));
        }
        self.last_expansion = Some(
            json!({"source_id":seed, "direction":direction, "source_relations":confirmed, "new_sources":added, "pending_checks":pending, "errors":errors}),
        );
        if errors.is_empty() {
            if confirmed.is_empty() && pending.is_empty() {
                op.no_results("没有取得新的引文关系。");
            } else {
                op.finish(Ok(&notes.join("\n")));
            }
        } else {
            let message = format!("来源 [{seed}] 的引文查询未完整返回：{}", errors.join("；"));
            op.finish(Err(&message));
            notes.push(message);
        }
        if !notes.is_empty() {
            let note = retrieved.note.get_or_insert_with(String::new);
            if !note.is_empty() {
                note.push('\n');
            }
            note.push_str(&notes.join("\n"));
        }
        Ok(())
    }
}

fn seed_url(row: &Evidence) -> Option<&str> {
    row.urls
        .iter()
        .find(|url| sources::citation_seed_supported(url))
        .map(String::as_str)
}

pub(super) fn tracing_requested(question: &str) -> bool {
    let question = question.to_lowercase();
    [
        "追引",
        "引文",
        "参考文献",
        "引用了",
        "被引",
        "施引",
        "citation",
        "cited by",
        "citing",
        "references of",
        "reference list",
    ]
    .iter()
    .any(|term| question.contains(term))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_identifier_keeps_the_verified_facet_abstract_across_admission_order() {
        let record = |provider: &str, level: &str, text: &str| Evidence {
            bibliography: Default::default(),
            wisp_study: None,
            identity_urls: Vec::new(),
            providers: vec![provider.into()],
            pmid: (provider == "pubmed").then(|| "12345".into()),
            locator: format!("{provider} work"),
            level: level.into(),
            title: "Verified work".into(),
            text: Some(text.into()),
            urls: vec!["https://doi.org/10.1234/shared".into()],
        };
        let metadata = record("crossref", "目录元数据", "Journal catalog details.");
        let abstract_row = record(
            "pubmed",
            "摘要",
            "Measured outcomes in the validation cohort.",
        );
        let deeper = record(
            "publisher",
            "全文节选",
            "Observed table and full-text passage.",
        );
        for (first, second, expected) in [
            (&metadata, &abstract_row, &abstract_row),
            (&abstract_row, &metadata, &abstract_row),
            (&deeper, &abstract_row, &deeper),
        ] {
            let mut search = LiteratureSearch::default();
            let mut evidence = Vec::new();
            assert_eq!(search.add(&mut evidence, first.clone(), [], 1), Some(1));
            assert_eq!(search.add(&mut evidence, second.clone(), [], 1), Some(1));
            assert_eq!(evidence[0].text, expected.text);
            assert_eq!(evidence[0].level, expected.level);
        }
        let mut unverified = metadata.clone();
        unverified.urls.clear();
        unverified.locator.clone_from(&abstract_row.locator);
        let mut search = LiteratureSearch::default();
        let mut evidence = Vec::new();
        search.add(&mut evidence, unverified, [], 1);
        search.add(&mut evidence, abstract_row, [], 1);
        assert_eq!(evidence[0].text, metadata.text);
    }

    #[test]
    fn graph_doi_and_keyword_openalex_url_identify_one_work_in_either_order() {
        for graph_first in [true, false] {
            let mut search = LiteratureSearch::default();
            let mut evidence = Vec::new();
            let keyword = Evidence {
                bibliography: Default::default(),
                wisp_study: None,
                identity_urls: Vec::new(),
                providers: vec!["openalex".into()],
                pmid: None,
                locator: "作品 W104".into(),
                level: "目录元数据".into(),
                title: "Keyword metadata".into(),
                text: None,
                urls: vec!["https://openalex.org/W104".into()],
            };
            let linked = sources::Record {
                identity_urls: Vec::new(),
                id: "W104".into(),
                title: "Citation metadata".into(),
                url: "https://doi.org/10.1234/foo".into(),
                detail: None,
            };
            let ids = if graph_first {
                let first = search.add_linked(&mut evidence, linked, Some("123456".into()), 5);
                (first, search.add(&mut evidence, keyword, [], 5))
            } else {
                let first = search.add(&mut evidence, keyword, [], 5);
                (
                    first,
                    search.add_linked(&mut evidence, linked, Some("123456".into()), 5),
                )
            };
            assert_eq!(ids, (Some(1), Some(1)));
            assert_eq!(evidence.len(), 1);
            assert_eq!(evidence[0].providers, ["openalex"]);
            assert!(evidence[0]
                .urls
                .iter()
                .any(|url| url == "https://openalex.org/W104"));
            assert!(evidence[0]
                .urls
                .iter()
                .any(|url| url == "https://doi.org/10.1234/foo"));
            let bibliography = search
                .pubmed_bibliography(Some("project-a"), &evidence)
                .unwrap();
            assert_eq!(bibliography.pmid(1), Some("123456"));
            assert_eq!(bibliography.project.as_deref(), Some("project-a"));
            assert_eq!(
                evidence[0].title,
                if graph_first {
                    "Citation metadata"
                } else {
                    "Keyword metadata"
                }
            );
        }
    }

    #[test]
    fn ambiguous_identifiers_do_not_move_aliases_or_publish_a_second_provider() {
        let record = |id: &str, doi: &str, provider: &str| Evidence {
            bibliography: Default::default(),
            wisp_study: None,
            identity_urls: Vec::new(),
            pmid: Some(id.into()),
            locator: format!("{provider} · {id}"),
            level: "题录".into(),
            title: "An identical title".into(),
            text: None,
            urls: vec![format!("https://doi.org/10.1234/{doi}")],
            providers: vec![provider.into()],
        };
        let mut search = LiteratureSearch::default();
        let mut items = Vec::new();
        assert_eq!(
            search.add(&mut items, record("101", "a", "pubmed"), [], 8),
            Some(1)
        );
        assert_eq!(
            search.add(&mut items, record("102", "b", "pubmed"), [], 8),
            Some(2)
        );
        for (id, doi) in [("101", "b"), ("101", "c"), ("103", "a")] {
            let mut conflicting = record(id, doi, "openalex");
            conflicting.bibliography.journal = Some("Conflicting journal".into());
            assert_eq!(search.add(&mut items, conflicting, [], 8), None);
        }
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|r| r.providers == ["pubmed"]));
        assert!(items.iter().all(|r| r.bibliography.is_empty()));
        assert_eq!(items[0].urls, ["https://doi.org/10.1234/a"]);
        assert_eq!(items[1].urls, ["https://doi.org/10.1234/b"]);
        let mut verified = record("101", "a", "pubmed");
        verified.bibliography.journal = Some("Verified journal".into());
        assert_eq!(search.add(&mut items, verified, [], 8), Some(1));
        assert_eq!(
            search.add(&mut items, record("101", "a", "openalex"), [], 8),
            Some(1)
        );
        assert_eq!(items[0].providers, ["pubmed", "openalex"]);
        assert_eq!(items[1].providers, ["pubmed"]);
        let mut reopened: Vec<Evidence> = serde_json::from_value(json!(&items)).unwrap();
        let mut restored: LiteratureSearch = serde_json::from_value(json!(&search)).unwrap();
        assert_eq!(
            restored.add(&mut reopened, record("101", "A", "crossref"), [], 8),
            Some(1)
        );
        assert_eq!(reopened[0].urls, ["https://doi.org/10.1234/a"]);
        let window = super::super::observations(
            &reopened,
            None,
            "肝癌",
            None,
            super::super::ObservationWindow::Synthesis(&[1]),
            &[],
        );
        assert_eq!(
            window[0]["providers"],
            json!(["pubmed", "openalex", "crossref"])
        );
        assert_eq!(window[0]["bibliography"]["journal"], "Verified journal");
        assert!(window[1].get("bibliography").is_none());
    }

    #[test]
    fn legacy_checkpoints_do_not_get_a_provider_from_a_locator_or_an_identifier() {
        let row: Evidence = serde_json::from_value(
            json!({"pmid":"123","locator":"PubMed · 123","title":"Paper","level":"题录","text":null,
            "urls":["https://pubmed.ncbi.nlm.nih.gov/123/","https://doi.org/10.1234/foo"]}),
        )
        .unwrap();
        assert!(row.providers.is_empty());
        let observations = super::super::observations(
            &[row],
            None,
            "肝癌",
            None,
            super::super::ObservationWindow::Synthesis(&[]),
            &[],
        );
        assert!(observations[0].get("providers").is_none());
        assert!(observations[0].get("bibliography").is_none());
    }
}

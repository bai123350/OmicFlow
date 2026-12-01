use super::{Evidence, Retrieved};
use crate::{
    agent::service::DesktopAgent,
    research::{
        extensions::ExtensionPreferences,
        sources::{self, CitationBatch, CitationCheckReason, CitationDirection},
    },
    servers::local_console::Source,
};
use kagent_core::agent::research_loop::{
    AgentRun, Phase, PubmedBibliography, PubmedSource, RelationDirection, SourceRelation,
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
        let keys: Vec<_> = std::iter::once(row.locator.clone())
            .chain(
                row.urls
                    .iter()
                    .filter(|url| sources::citation_seed_supported(url))
                    .map(|s| s.to_ascii_lowercase()),
            )
            .chain(aliases)
            .collect();
        let id = if let Some(existing) = keys
            .iter()
            .find_map(|key| self.identities.get(key))
            .copied()
        {
            // A work first found via OpenAlex can later enter the PubMed
            // cursor's metadata cache and become eligible for abstract reading.
            if let Some(pmid) = row.pmid {
                evidence[existing - 1].pmid = Some(pmid);
            }
            existing
        } else {
            if evidence.len() >= limit {
                return None;
            }
            evidence.push(row);
            evidence.len()
        };
        for key in keys {
            self.identities.insert(key, id);
        }
        Some(id)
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
    ) -> Result<(), String> {
        if !ExtensionPreferences::load(agent.store)
            .await?
            .enabled("openalex")
        {
            return Err("OpenAlex MCP 已关闭，已停止追引。".into());
        }
        let url = seed_url(&retrieved.evidence[seed - 1]).ok_or("所选来源缺少可追引的标识。")?;
        let activity = retrieved
            .research_tool
            .as_mut()
            .ok_or("缺少本次文献检索记录。")?;
        let label = "OpenAlex MCP · 追踪引文";
        let direction_label = match direction {
            CitationDirection::References => "参考文献",
            CitationDirection::CitedBy => "引用此文献的研究",
            CitationDirection::Both => "参考文献与引用此文献的研究",
        };
        let op = agent.console.start(Source::Research, label)?;
        op.append(&format!("来源 [{seed}] · {direction_label}\n{url}"));
        run.tool_calls += 1;
        agent.report_progress(run, Phase::Searching, Some(label));
        let result = sources::expand_mounted_citations(url, direction).await;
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
        match result {
            Ok(neighbors) => {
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
                    }) = batch
                    else {
                        continue;
                    };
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
                                "同一作品关联多个出版 DOI 和 PMID，版本待核".into()
                            }
                        };
                        op.append(&format!("{name} · {issue}\n{}\n{}", check.title, check.url));
                    }
                    if let Some(error) = error {
                        errors.push(format!("{name}：{error}"));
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
            Err(error) => errors.push(format!("{direction_label}：{error}")),
        }
        let added = retrieved.evidence.len() - previous;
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
    fn graph_doi_and_keyword_openalex_url_identify_one_work_in_either_order() {
        for graph_first in [true, false] {
            let mut search = LiteratureSearch::default();
            let mut evidence = Vec::new();
            let keyword = Evidence {
                pmid: None,
                locator: "作品 W104".into(),
                level: "目录元数据".into(),
                title: "Keyword metadata".into(),
                text: None,
                urls: vec!["https://openalex.org/W104".into()],
            };
            let linked = sources::Record {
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
}

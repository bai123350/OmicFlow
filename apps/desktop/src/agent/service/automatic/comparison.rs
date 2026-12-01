use super::{citations::LiteratureSearch, *};
use serde::{Deserialize, Serialize};

/// Public paper indexes that can search the same topic. Project libraries
/// and dataset repositories have different scopes.
pub(super) fn is_paper_index(id: &str) -> bool {
    matches!(
        id,
        "pubmed" | "crossref" | "openalex" | "arxiv" | "doaj" | "nasa-ntrs"
    )
}

fn primary_topic<'a>(call: &'a Call<'_>) -> Option<(&'a str, &'a str)> {
    match call {
        Call::PubmedSearch(pages, _) => Some(("pubmed", pages.query().original())),
        Call::Source(source, query) if is_paper_index(source.id) => Some((source.id, query)),
        _ => None,
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct IndexComparison {
    index: String,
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
            result: IndexResult::Pending,
        })
    }

    pub(super) fn pending(&self) -> bool {
        matches!(self.result, IndexResult::Pending)
    }

    pub(super) fn label(&self) -> &str {
        if self.index == "pubmed" {
            "PubMed"
        } else {
            sources::find(&self.index).map_or("未知论文索引", |source| source.title)
        }
    }

    /// A paged primary search can supply many newer papers. Reserve the remaining
    /// synthesis slots for both actual indexes after honoring the explicit picks.
    pub(super) fn synthesis_priority(
        &self,
        primary: Option<&Call<'_>>,
        evidence: &[Evidence],
        kept: &[usize],
        limit: Option<u32>,
    ) -> Vec<usize> {
        let mut selected = kept.to_vec();
        let IndexResult::Searched { source_ids, .. } = &self.result else {
            return selected;
        };
        let Some((primary, _)) = primary.and_then(primary_topic) else {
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
            let candidate = evidence
                .iter()
                .enumerate()
                .filter_map(|(i, row)| {
                    let id = i + 1;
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
                            id,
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
                       "total_matches":total_matches,"has_more":has_more,"visible_source_ids":visible})
            }
        }
    }

    pub(super) async fn collect(
        &mut self,
        primary: &Call<'_>,
        agent: &DesktopAgent<'_>,
        run: &mut AgentRun,
        search: &mut LiteratureSearch,
        collected: &mut Retrieved,
        maximum: usize,
    ) -> Result<usize, String> {
        let (first, query) = primary_topic(primary).ok_or("原文献索引不能用于跨库检索。")?;
        if !is_paper_index(&self.index) || first == self.index {
            return Err("保存的补充检索来源与主库不匹配。".into());
        }
        let label = format!("{} · 补充检索", self.label());
        let op = agent.console.start(Source::Research, &label)?;
        op.append(&format!("检索词 · {query}"));
        let before = collected.evidence.len();
        let count = maximum.saturating_sub(before).clamp(1, pubmed::PAGE_SIZE);
        let mut call = if self.index == "pubmed" {
            Call::PubmedSearch(pubmed::SearchPages::new(pubmed::Query::new(query)?), count)
        } else {
            Call::Source(
                sources::find(&self.index).ok_or("补充检索来源已不可用。")?,
                query,
            )
        };
        let result = async {
            call.recheck_source(agent).await?;
            run.tool_calls += 1;
            agent.report_progress(run, Phase::Searching, Some(&label));
            call.fetch(0, count, |message| op.append(message)).await
        }
        .await;
        let page = match result {
            Ok(page) => page,
            Err(message) => {
                op.finish(Err(&message));
                self.result = IndexResult::Failed {
                    message: message.clone(),
                };
                return Err(format!("{label}未完成。{message}"));
            }
        };
        let returned = page.records.len();
        let mut source_ids = Vec::new();
        for row in page.records {
            if let Some(id) = search.add(&mut collected.evidence, row, [], maximum) {
                if !source_ids.contains(&id) {
                    source_ids.push(id);
                }
            }
        }
        let added = collected.evidence.len() - before;
        let mut summary = format!(
            "本库返回 {returned} 条，本批新增 {added} 条，累计取得 {} 条。",
            collected.evidence.len()
        );
        if let Some(total) = page.total {
            summary.push_str(&format!("本库共匹配 {total} 条。"));
        }
        if page.has_more {
            summary.push_str("本库仍有后续结果。");
        }
        if returned == 0 {
            op.no_results(&summary);
        } else {
            op.append(&summary);
            for id in &source_ids {
                op.append(&collected.evidence[id - 1].console_output(*id));
            }
            op.finish(Ok(""));
        }
        self.result = IndexResult::Searched {
            returned,
            new_sources: added,
            source_ids,
            total_matches: page.total,
            has_more: Some(page.has_more),
        };
        Ok(added)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paper(providers: &[&str], abstract_read: bool) -> Evidence {
        Evidence {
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
            comparison.synthesis_priority(Some(&primary), &evidence, kept, Some(limit))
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

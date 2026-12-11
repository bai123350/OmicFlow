use super::{
    checkpoint::{PageCheckpoint, Stage},
    citations::LiteratureSearch,
    retrieval::SearchProgress,
    Call, ContinuationIntent, DesktopAgent, Evidence, Retrieved, StopReason,
};
use crate::research::coverage::{self, Coverage};
use kagent_core::agent::research_loop::AgentRun;
use serde_json::Value;

const MAX_ABSTRACTS: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Depth {
    Bibliography,
    Planned,
    Cached,
    Findings(Option<usize>),
}

impl Depth {
    pub(super) fn for_request(
        question: &str,
        original: Option<(&str, bool)>,
        requested: Coverage,
    ) -> Self {
        for text in std::iter::once(question).chain(original.map(|(question, _)| question)) {
            let text = text.to_ascii_lowercase();
            let bibliography = [
                "只列题录",
                "仅列题录",
                "只要题录",
                "只列书目",
                "仅列书目",
                "bibliography only",
                "titles only",
            ]
            .iter()
            .any(|phrase| {
                text.match_indices(phrase).any(|(start, _)| {
                    let before = text[..start].trim_end();
                    !["不", "不要", "别", "not", "don't"]
                        .iter()
                        .any(|negation| before.ends_with(negation))
                })
            });
            if bibliography {
                return Self::Bibliography;
            }
            if let Some(minimum) = coverage::abstract_minimum(&text) {
                return Self::Findings(Some(minimum));
            }
            if [
                "总结主要发现",
                "总结研究发现",
                "总结主要结论",
                "总结研究结论",
                "综合现有证据",
                "综合研究证据",
                "比较研究结论",
                "summarize the findings",
                "compare the findings",
                "synthesize the evidence",
            ]
            .iter()
            .any(|phrase| text.contains(phrase))
            {
                return Self::Findings(None);
            }
        }
        if requested == Coverage::survey()
            || original.is_some_and(|(question, survey)| {
                coverage::from_question(question, survey) == Coverage::survey()
            })
        {
            Self::Cached
        } else {
            Self::Planned
        }
    }

    pub(super) fn prepare(self, call: &mut Call<'_>) {
        if let Call::PubmedAbstract(pmid) = call {
            if self == Self::Bibliography {
                *call = Call::PubmedBibliography(pmid);
            }
            return;
        }
        if let Call::PubmedSearch(pages, _) = call {
            match self {
                Self::Bibliography => pages.bibliography_only(),
                Self::Cached | Self::Findings(_) => pages.capture_abstracts(),
                Self::Planned => {}
            }
        }
    }

    /// Select cached abstracts among papers admitted after the given count.
    /// Return one readable source to reserve a place for in a narrow window.
    pub(super) fn select_new_cached_abstracts(
        self,
        call: Option<&Call<'_>>,
        fetched: &mut Retrieved,
        search: &mut LiteratureSearch,
        previous: usize,
        context_limit: Option<u32>,
    ) -> Option<usize> {
        if !matches!(self, Self::Cached | Self::Findings(None))
            || previous >= fetched.evidence.len()
        {
            return None;
        }
        let pages = match call {
            Some(Call::PubmedSearch(pages, _)) => Some(pages),
            _ => None,
        };
        let kept = &fetched.kept_sources;
        let new_ids = kept
            .iter()
            .copied()
            .filter(|id| *id > previous)
            .chain((previous + 1..=fetched.evidence.len()).filter(|id| !kept.contains(id)));
        let limit = context_limit.map_or(MAX_ABSTRACTS, |n| MAX_ABSTRACTS.min(n as usize));
        let mut selected = 0;
        let mut first = None;
        for id in new_ids {
            if selected >= limit {
                break;
            }
            let row = &mut fetched.evidence[id - 1];
            if !read_abstract(row) {
                if !pages.is_some_and(|pages| promote_cached_abstract(pages, row)) {
                    continue;
                }
                search.abstracts_attempted.insert(id);
            }
            first.get_or_insert(id);
            selected += 1;
        }
        first
    }

    pub(super) async fn enrich(
        self,
        agent: &DesktopAgent<'_>,
        call: &mut Call<'_>,
        run: &mut AgentRun,
        fetched: &mut Retrieved,
        search: &mut LiteratureSearch,
        window: &[Value],
        progress: &SearchProgress,
        saved: &PageCheckpoint<'_>,
        interrupted_step: &mut Option<ContinuationIntent>,
    ) -> Result<bool, String> {
        if !matches!(self, Self::Cached | Self::Findings(_)) {
            return Ok(false);
        }
        let minimum = self.minimum_abstracts();
        let window_capacity = run.max_context_sources.map_or(usize::MAX, |n| n as usize);
        let mut missing = minimum.map_or(usize::from(!has_content(window)), |needed| {
            needed.saturating_sub(abstract_count(window))
        });
        if missing == 0 {
            return Ok(false);
        }
        let Call::PubmedSearch(pages, _) = call else {
            return Ok(false);
        };
        let visible_ids: Vec<_> = window
            .iter()
            .filter_map(|row| row["id"].as_u64().map(|id| id as usize))
            .collect();
        let candidates = visible_ids
            .iter()
            .copied()
            .chain(
                (1..=fetched.evidence.len())
                    .rev()
                    .filter(|id| minimum.is_some() && !visible_ids.contains(id)),
            )
            .filter_map(|row| {
                let pmid = fetched.evidence[row - 1].pmid.as_deref()?;
                pages.has_seen(pmid).then_some(row)
            })
            .collect::<Vec<_>>();

        let mut reused = 0;
        let wanted = minimum.map_or(MAX_ABSTRACTS, |_| missing.min(window_capacity));
        for &id in &candidates {
            let row = &mut fetched.evidence[id - 1];
            if read_abstract(row) {
                continue;
            }
            if promote_cached_abstract(pages, row) {
                search.abstracts_attempted.insert(id);
                reused += 1;
                if reused == wanted {
                    break;
                }
            }
        }
        if minimum.is_some() {
            missing = missing.saturating_sub(reused);
        } else if reused > 0 {
            missing = 0;
        }
        if reused > 0 {
            saved
                .save(fetched, progress, search, run, Stage::Synthesis)
                .await?;
        }
        if missing == 0
            || !matches!(self, Self::Findings(_))
            || minimum.is_some_and(|needed| needed > window_capacity)
            || run.iterations >= run.max_iterations
            || run.stop_reason == StopReason::ToolError
        {
            return Ok(reused > 0);
        }
        let selected: Vec<_> = candidates
            .into_iter()
            .filter(|id| !search.abstracts_attempted.contains(id))
            .filter(|id| {
                let row = &fetched.evidence[id - 1];
                !read_abstract(row)
                    && row
                        .pmid
                        .as_deref()
                        .is_some_and(|pmid| pages.needs_abstract_lookup(pmid))
            })
            .take(minimum.map_or(MAX_ABSTRACTS, |_| usize::MAX))
            .collect();
        let mut changed = reused > 0;
        let reviewing = !selected.is_empty()
            && saved.delivery_is_next(fetched.evidence.len(), progress, Stage::Synthesis)
            && self.can_retry_abstract_review(Some(call), fetched, search, run.max_context_sources);
        if reviewing {
            *interrupted_step = Some(ContinuationIntent::ReviewAbstracts);
            saved
                .save(fetched, progress, search, run, Stage::AbstractReview)
                .await?;
        }
        for batch in selected.chunks(crate::research::pubmed::PAGE_SIZE) {
            let result = fetched
                .read_abstracts(agent, call, run, search, batch)
                .await;
            let read = batch
                .iter()
                .filter(|&&id| read_abstract(&fetched.evidence[id - 1]))
                .count();
            missing = missing.saturating_sub(read);
            let mut stage = Stage::Synthesis;
            if reviewing {
                if missing == 0 {
                    *interrupted_step = Some(ContinuationIntent::Synthesize);
                } else if self.can_retry_abstract_review(
                    Some(call),
                    fetched,
                    search,
                    run.max_context_sources,
                ) {
                    *interrupted_step = Some(ContinuationIntent::ReviewAbstracts);
                    stage = Stage::AbstractReview;
                } else {
                    *interrupted_step = None;
                }
            }
            // A batch can retain verified abstracts even if another lookup failed.
            saved.save(fetched, progress, search, run, stage).await?;
            if let Err(error) = result {
                if run.stop_reason == StopReason::Completed {
                    run.stop_reason = StopReason::ToolError;
                }
                fetched.append_note(&format!("补充摘要读取未完成。{error}"));
                break;
            }
            changed = true;
            if missing == 0 {
                break;
            }
        }
        Ok(changed)
    }

    pub(super) fn minimum_abstracts(self) -> Option<usize> {
        match self {
            Self::Findings(minimum) => minimum,
            _ => None,
        }
    }

    pub(super) fn can_retry_abstract_review(
        self,
        call: Option<&Call<'_>>,
        fetched: &Retrieved,
        search: &LiteratureSearch,
        context_limit: Option<u32>,
    ) -> bool {
        let Some(minimum) = self.minimum_abstracts() else {
            return false;
        };
        let already_read = fetched
            .evidence
            .iter()
            .filter(|row| read_abstract(row))
            .count();
        if already_read >= minimum {
            return context_limit.is_some_and(|limit| (limit as usize) < minimum);
        }
        let pages = match call {
            Some(Call::PubmedSearch(pages, _)) => Some(pages),
            _ => None,
        };
        fetched
            .evidence
            .iter()
            .enumerate()
            .filter(|(index, row)| {
                read_abstract(row)
                    || (!search.abstracts_attempted.contains(&(index + 1))
                        && pages.zip(row.pmid.as_deref()).is_some_and(|(pages, pmid)| {
                            pages.has_seen(pmid)
                                && (pages.cached_abstract(pmid).is_some()
                                    || pages.needs_abstract_lookup(pmid))
                        }))
            })
            .take(minimum)
            .count()
            == minimum
    }

    pub(super) fn synthesis_priorities(
        self,
        evidence: &[Evidence],
        preferred: &[usize],
        ranked: &[usize],
    ) -> Vec<usize> {
        let mut seen = std::collections::HashSet::new();
        let all = preferred
            .iter()
            .chain(ranked)
            .copied()
            .filter(|&id| seen.insert(id))
            .collect::<Vec<_>>();
        let Some(minimum) = self.minimum_abstracts() else {
            return all;
        };
        let mut selected: Vec<_> = all
            .iter()
            .copied()
            .filter(|&id| read_abstract(&evidence[id - 1]))
            .take(minimum)
            .collect();
        let required: std::collections::HashSet<_> = selected.iter().copied().collect();
        selected.extend(all.into_iter().filter(|id| !required.contains(id)));
        selected
    }

    pub(super) fn findings_limit(self, window: &[Value], has_bibliography: bool) -> Option<String> {
        match self {
            Self::Findings(Some(needed)) => {
                let actual = abstract_count(window);
                (actual < needed).then(|| {
                    format!("本次可供综述核对的摘要有 {actual} 篇，未达到至少 {needed} 篇的要求。")
                })
            }
            Self::Findings(None) if !has_content(window) => Some(if has_bibliography {
                "已取得可核对的书目。当前只有题录或目录信息，缺少结果证据，研究结果尚无法核对。"
                    .into()
            } else {
                "本次未取得可用于核对研究结果的资料。".into()
            }),
            _ => None,
        }
    }
}

fn read_abstract(evidence: &Evidence) -> bool {
    evidence.level == "摘要" && evidence.text.as_ref().is_some_and(|text| !text.is_empty())
}

fn abstract_count(window: &[Value]) -> usize {
    window
        .iter()
        .filter(|row| {
            row["level"] == "摘要" && row["text"].as_str().is_some_and(|text| !text.is_empty())
        })
        .count()
}

pub(super) fn has_content(window: &[Value]) -> bool {
    window.iter().any(|row| {
        matches!(row["level"].as_str(), Some("摘要" | "全文节选"))
            && row["text"].as_str().is_some_and(|text| !text.is_empty())
    })
}

pub(super) fn promote_cached_abstract(
    pages: &crate::research::pubmed::SearchPages<'_>,
    row: &mut Evidence,
) -> bool {
    let Some(text) = row
        .pmid
        .as_deref()
        .and_then(|pmid| pages.cached_abstract(pmid))
    else {
        return false;
    };
    row.text = Some(text.to_owned());
    row.level = "摘要".into();
    row.record_provider("pubmed");
    true
}

use super::{citations::LiteratureSearch, Call, DesktopAgent, Retrieved, StopReason};
use crate::research::coverage::{self, Coverage};
use kagent_core::agent::research_loop::AgentRun;
use serde_json::Value;

const MAX_ABSTRACTS: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Depth {
    Bibliography,
    Planned,
    Cached,
    Findings,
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
                return Self::Findings;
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
        if let Call::PubmedSearch(pages, _) = call {
            match self {
                Self::Bibliography => pages.bibliography_only(),
                Self::Cached | Self::Findings => pages.capture_abstracts(),
                Self::Planned => {}
            }
        }
    }

    pub(super) async fn enrich(
        self,
        agent: &DesktopAgent<'_>,
        call: &mut Call<'_>,
        run: &mut AgentRun,
        fetched: &mut Retrieved,
        search: &mut LiteratureSearch,
        window: &[Value],
    ) -> bool {
        if !matches!(self, Self::Cached | Self::Findings) || has_content(window) {
            return false;
        }
        let Call::PubmedSearch(pages, _) = call else {
            return false;
        };
        let candidates = window
            .iter()
            .filter_map(|row| {
                let id = row["id"].as_u64()? as usize;
                let pmid = fetched.evidence[id - 1].pmid.as_deref()?;
                pages.has_seen(pmid).then_some(id)
            })
            .collect::<Vec<_>>();

        let mut reused = 0;
        for &id in &candidates {
            let row = &mut fetched.evidence[id - 1];
            if let Some(text) = row
                .pmid
                .as_deref()
                .and_then(|pmid| pages.cached_abstract(pmid))
            {
                row.text = Some(text.to_owned());
                row.level = "摘要".into();
                row.record_provider("pubmed");
                reused += 1;
                if reused == MAX_ABSTRACTS {
                    break;
                }
            }
        }
        if reused > 0 {
            return true;
        }
        if self != Self::Findings
            || run.iterations >= run.max_iterations
            || run.stop_reason == StopReason::ToolError
        {
            return false;
        }
        let selected: Vec<_> = candidates
            .into_iter()
            .filter(|id| !search.abstracts_attempted.contains(id))
            .take(MAX_ABSTRACTS)
            .collect();
        if selected.is_empty() {
            return false;
        }
        match fetched.read_abstracts(agent, call, run, &selected).await {
            Ok(()) => {
                search.abstracts_attempted.extend(selected);
                true
            }
            Err(error) => {
                if run.stop_reason == StopReason::Completed {
                    run.stop_reason = StopReason::ToolError;
                }
                add_note(fetched, &format!("补充摘要读取未完成。{error}"));
                false
            }
        }
    }

    pub(super) fn describe_limit(self, fetched: &mut Retrieved, window: &[Value]) {
        if self == Self::Findings && !fetched.evidence.is_empty() && !has_content(window) {
            add_note(
                fetched,
                "本次可用来源仅提供题录或目录信息，研究结果尚无法核对。",
            );
        }
    }
}

fn has_content(window: &[Value]) -> bool {
    window.iter().any(|row| {
        matches!(row["level"].as_str(), Some("摘要" | "全文节选"))
            && row["text"].as_str().is_some_and(|text| !text.is_empty())
    })
}

fn add_note(fetched: &mut Retrieved, note: &str) {
    if let Some(previous) = &mut fetched.note {
        previous.push('\n');
        previous.push_str(note);
    } else {
        fetched.note = Some(note.to_owned());
    }
}

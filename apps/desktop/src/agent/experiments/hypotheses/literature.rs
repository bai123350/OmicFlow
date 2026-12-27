//! Reuse only the evidence in this project chat. A relation is local to its
//! original claim. Never transfer a judgment based on keyword similarity.
use super::*;
use crate::{
    projects::literature_summary,
    storage::{claim_checks::ClaimKey, studies::screening},
};
use kagent_core::{
    agent::{
        research_loop::{ClaimRelation, ClaimReview},
        valid_request_id,
    },
    chat::Action,
};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Role {
    Counterexample,
    Original,
    PossibleCounterexample,
    Incomparable,
    Background,
}
impl Role {
    pub(crate) fn opposes(self) -> bool {
        matches!(self, Self::Counterexample | Self::PossibleCounterexample)
    }
    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Counterexample => "同条件反例线索",
            Self::Original => "原结论依据",
            Self::PossibleCounterexample => "反例线索，条件待核",
            Self::Incomparable => "条件不可比，不用于论证",
            Self::Background => "近期背景，未判定方向",
        }
    }
}

struct Candidate {
    evidence: Evidence,
    urls: Vec<String>,
    fulltext: bool,
}

// Ignore terminal punctuation and citation numbers, never signs, units,
// dates within the claim or negation. No paraphrase matching.
fn statement(mut text: &str) -> &str {
    loop {
        text = text.trim().trim_end_matches(['.', '。']).trim_end();
        let Some((left, n)) = text.strip_suffix(']').and_then(|s| s.rsplit_once('[')) else {
            return text;
        };
        if n.parse::<usize>().is_err() {
            return text;
        }
        text = left;
    }
}

fn role(claim: &ClaimReview, opposes: bool, condition: &str) -> Role {
    let expected = claim.conditions.trim();
    if !condition.is_empty() && !expected.is_empty() && condition != expected {
        return Role::Incomparable;
    }
    if !opposes {
        return Role::Original;
    }
    if expected.is_empty() || condition.is_empty() {
        Role::PossibleCounterexample
    } else {
        Role::Counterexample
    }
}

fn entry(
    reference: String,
    title: &str,
    passage: &str,
    role: Role,
    urls: Vec<String>,
    fulltext: bool,
) -> Candidate {
    Candidate {
        evidence: Evidence {
            kind: "literature".into(),
            reference,
            label: title.chars().take(240).collect(),
            quote: passage.into(),
            role: Some(role),
        },
        urls,
        fulltext,
    }
}

fn identity(url: &str) -> String {
    if url.starts_with("https://doi.org/") {
        url.to_ascii_lowercase()
    } else {
        url.to_owned()
    }
}

fn select(mut candidates: Vec<Candidate>, families: HashMap<String, usize>) -> Vec<Evidence> {
    // Stable ordering keeps recency as the last tie-breaker. Reserve an
    // original anchor even when many contradictory passages are available.
    candidates.sort_by_key(|c| (c.evidence.role, !c.fulltext));
    // Reserve the best rival even when comparable conditions have yet to
    // be confirmed. Also expose one non-comparable item for human review.
    let mut cursor = 0;
    for family in [Role::Counterexample, Role::Original, Role::Incomparable] {
        if let Some(i) = candidates[cursor..]
            .iter()
            .position(|c| match c.evidence.role {
                Some(role) if family == Role::Counterexample => role.opposes(),
                Some(role) => role == family,
                _ => false,
            })
        {
            candidates[cursor..=cursor + i].rotate_right(1);
            cursor += 1;
        }
    }
    let mut seen = BTreeSet::new();
    let mut chosen = Vec::new();
    for item in candidates {
        let mut keys = BTreeSet::new();
        for url in item.urls.iter().filter(|u| !u.is_empty()) {
            let key = identity(url);
            if let Some(group) = families.get(&key) {
                keys.insert(format!("study:{group}"));
            }
            keys.insert(key);
        }
        // Without stable identifiers, suppress byte-identical excerpts only.
        keys.insert(format!(
            "text:{}\n{}",
            item.evidence.label, item.evidence.quote
        ));
        if !seen.is_disjoint(&keys) {
            continue;
        }
        seen.extend(keys);
        chosen.push(item.evidence);
        if chosen.len() == 4 {
            break;
        }
    }
    chosen
}

async fn supplements(
    store: &ChatStore,
    key: ClaimKey,
    claim: &ClaimReview,
    out: &mut Vec<Candidate>,
) -> Result<(), String> {
    for record in store.claim_check_history(key).await? {
        if record.status != "completed" {
            continue;
        }
        let Some(result) = record.result else {
            continue;
        };
        for (i, s) in result.sources.into_iter().enumerate() {
            if s.identity_conflict || s.level == "bibliography" {
                continue;
            }
            let (Some(raw), Some(quote)) = (s.excerpt.as_deref(), s.quote.as_deref()) else {
                continue;
            };
            let condition = s.condition.as_deref().unwrap_or("").trim();
            if quote.is_empty()
                || quote.chars().count() > 1000
                || !models::contains_paper_quote(raw, quote)
                || (!condition.is_empty() && !models::contains_paper_quote(raw, condition))
            {
                continue;
            }
            let rank = match s.relation.as_deref() {
                Some("incomparable") => Role::Incomparable,
                Some("contradicts") => role(claim, true, condition),
                Some("supports") => role(claim, false, condition),
                _ => continue,
            };
            let mut urls = vec![s.url];
            urls.extend(s.doi_url);
            urls.extend(s.other_version_urls);
            if let Some(pmid) = s.pmid {
                urls.push(format!("https://pubmed.ncbi.nlm.nih.gov/{pmid}/"));
            }
            let excerpt = literature_excerpt(raw);
            out.push(entry(
                format!("check:{}/{}", record.request_id, i + 1),
                &s.title,
                if excerpt.contains(quote) {
                    excerpt
                } else {
                    quote
                },
                rank,
                urls,
                false,
            ));
        }
    }
    Ok(())
}

pub(super) async fn pick(
    store: &ChatStore,
    project: &str,
    session: i64,
    plan: &str,
    phenomenon: &str,
) -> Result<Vec<Evidence>, String> {
    let transcript = store.shared_transcript(session).await?;
    let mut requests = HashMap::new();
    for turn in transcript.history() {
        if let Some(id) = turn.request_id.as_deref() {
            *requests.entry(id).or_insert(0usize) += 1;
        }
    }
    let mut candidates = Vec::new();
    let focus = statement(phenomenon);
    for turn in transcript.history().iter().rev() {
        let Some(request) = turn.request_id.as_deref() else {
            continue;
        };
        if requests[request] != 1 || turn.mode == "replay" {
            continue;
        }
        let Some(tool) = turn.research_tool.as_ref() else {
            continue;
        };
        let Some(receipt) = tool
            .source_evidence
            .as_ref()
            .filter(|r| r.project.as_deref() == Some(project))
        else {
            continue;
        };
        if tool
            .continuation_project
            .as_deref()
            .is_some_and(|p| p != project)
            || tool
                .pubmed_bibliography
                .as_ref()
                .is_some_and(|b| b.project.as_deref() != Some(project))
        {
            continue;
        }
        let matches: Vec<_> = receipt
            .claims
            .iter()
            .enumerate()
            .filter(|(_, claim)| {
                !focus.is_empty()
                    && statement(&claim.text) == focus
                    && turn.answer.contains(&claim.text)
                    && claim.text.contains(&claim.conditions)
            })
            .collect();
        if turn.action == Action::Research
            && valid_request_id(request)
            && (transcript.review_binding(request).is_none()
                || literature_summary::belongs_to_project(&transcript, turn, Some(project)))
        {
            for &(index, claim) in &matches {
                if claim.text.len() > 1600 {
                    continue;
                }
                supplements(
                    store,
                    ClaimKey {
                        project: project.into(),
                        session_id: session,
                        source_request_id: Some(request.into()),
                        question: None,
                        answer: None,
                        claim_index: index,
                        claim_text: claim.text.clone(),
                    },
                    claim,
                    &mut candidates,
                )
                .await?;
            }
        }
        let links = literature_summary::sources_for_turn(&transcript, turn, Some(project))
            .unwrap_or_default();
        for src in &receipt.sources {
            if src.level == EvidenceLevel::Bibliography
                || src.id == 0
                || receipt.sources.iter().filter(|s| s.id == src.id).count() != 1
            {
                continue;
            }
            let Some(raw) = src.text.as_deref() else {
                continue;
            };
            let mut passage = literature_excerpt(raw);
            if passage.trim().is_empty() {
                continue;
            }
            let mut rank = Role::Background;
            for (_, claim) in &matches {
                for anchor in claim.evidence.iter().filter(|e| e.source_id == src.id) {
                    if anchor.quote.trim().is_empty()
                        || anchor.quote.chars().count() > 1000
                        || !models::contains_paper_quote(raw, &anchor.quote)
                        || (!anchor.condition.is_empty()
                            && !models::contains_paper_quote(raw, &anchor.condition))
                    {
                        continue;
                    }
                    let label = role(
                        claim,
                        anchor.relation == ClaimRelation::Contradicts,
                        anchor.condition.trim(),
                    );
                    if label < rank {
                        rank = label;
                        passage = literature_excerpt(raw);
                        if !passage.contains(&anchor.quote) {
                            passage = &anchor.quote;
                        }
                    }
                }
            }
            let mut urls = links
                .iter()
                .filter(|s| s.id == src.id)
                .flat_map(|row| row.urls.iter().cloned())
                .collect::<Vec<_>>();
            if let Some(wisp) = &src.wisp_study {
                urls.push(format!("wisp:{}:{}", wisp.library_id, wisp.paper_id));
            }
            candidates.push(entry(
                format!("{request}/{}", src.id),
                &src.title,
                passage,
                rank,
                urls,
                src.level == EvidenceLevel::FulltextExcerpt,
            ));
        }
    }
    let families = if candidates
        .iter()
        .filter(|c| !c.urls.is_empty())
        .take(2)
        .count()
        == 2
    {
        let (project, plan) = (project.to_owned(), plan.to_owned());
        store
            .run(move |c| screening::hypothesis_families(&c, &project, session, &plan))
            .await?
    } else {
        HashMap::new()
    };
    Ok(select(candidates, families))
}

#[test]
fn use_one_excerpt_per_manually_linked_study_and_keep_possible_rivals() {
    let mut candidates = (0..6)
        .map(|i| {
            entry(
                i.to_string(),
                "Title",
                &format!("passage{i}"),
                Role::Original,
                vec![format!("url{i}")],
                false,
            )
        })
        .collect::<Vec<_>>();
    candidates.push(entry(
        "old".into(),
        "Rival",
        "old observation",
        Role::PossibleCounterexample,
        vec![],
        false,
    ));
    let groups = HashMap::from([("url0".into(), 0), ("url1".into(), 0), ("url2".into(), 0)]);
    let picked = select(candidates, groups);
    assert_eq!(
        picked
            .iter()
            .map(|r| r.reference.as_str())
            .collect::<Vec<_>>(),
        ["old", "0", "3", "4"]
    );
}

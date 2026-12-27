//! Project the same passage-level checks into chat, the desk and frozen reports.
//! A matching quotation is not proof of the model's interpretation.
use super::{sources, SummarySource};
use crate::research::citation_evidence::{
    claim_sentences,
    clauses::{self, citations},
    level,
};
use kagent_core::{
    agent::research_loop::{
        CitationEvidence, ClaimRelation, EvidenceLevel, ResearchToolActivity, SourceEvidence,
    },
    chat::ChatTurn,
};
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Serialize)]
pub(crate) struct ClaimAssessment {
    pub claims: Vec<ClaimStatus>,
    pub uncovered: bool,
    pub unreviewed_ids: Vec<usize>,
}

#[derive(Default, Serialize, serde::Deserialize)]
pub(crate) struct ClaimStatus {
    pub missing_source_ids: Vec<usize>,
    pub contrary_source_ids: Vec<usize>,
    pub truncated_source_ids: Vec<usize>,
    pub supporting_source_ids: Vec<usize>,
    // Index into the unmodified claim.evidence array. Never re-number claims.
    pub matched_entries: Vec<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub atoms: Vec<AtomStatus>,
}

#[derive(Default, Serialize, serde::Deserialize)]
pub(crate) struct AtomStatus {
    pub text: String,
    pub matched_entries: Vec<usize>,
}

impl ClaimStatus {
    pub(super) fn located(&self) -> usize {
        self.atoms
            .iter()
            .filter(|a| !a.matched_entries.is_empty())
            .count()
    }

    pub(crate) fn traceable(&self) -> bool {
        !self.supporting_source_ids.is_empty()
            && self.located() == self.atoms.len()
            && self.missing_source_ids.is_empty()
            && self.contrary_source_ids.is_empty()
            && self.truncated_source_ids.is_empty()
    }
}

impl ClaimAssessment {
    pub(crate) fn limited(&self) -> bool {
        self.uncovered || self.claims.iter().any(|c| !c.traceable())
    }
}

pub(super) fn scoped<'a>(
    tool: &'a ResearchToolActivity,
    project: Option<&str>,
) -> Option<&'a CitationEvidence> {
    tool.source_evidence.as_ref().filter(|receipt| {
        receipt.project.as_deref() == project
            && tool
                .pubmed_bibliography
                .as_ref()
                .is_none_or(|bib| bib.project.as_deref() == project)
            && tool
                .continuation_project
                .as_deref()
                .is_none_or(|p| Some(p) == project)
    })
}

pub(super) fn matched<'a>(
    saved: &'a CitationEvidence,
    row: &SummarySource,
) -> Option<&'a SourceEvidence> {
    let mut candidates = saved.sources.iter().filter(|s| s.id == row.id);
    let first = candidates.next()?;
    (candidates.next().is_none()
        && !first.title.is_empty()
        && crate::research::byte_prefix(&row.title, 500) == first.title
        && level(&row.level) == first.level)
        .then_some(first)
}

pub(super) fn prose<'a>(
    intro: &'a str,
    saved: Option<&'a CitationEvidence>,
) -> (&'a str, Option<&'a str>) {
    let body = intro
        .strip_prefix("科研回答")
        .and_then(|s| s.split_once("\n\n"))
        .map_or(intro, |(_, s)| s);
    // Only the exact host-recorded suffix is independent of the synthesis window.
    saved
        .and_then(|e| e.facet_summary.as_deref())
        .and_then(|summary| {
            let body = body.strip_suffix(summary)?.strip_suffix('\n')?;
            Some((body.trim_end_matches('\n'), Some(summary)))
        })
        .unwrap_or((body, None))
}

// A copied sentence with just its direction reversed is not support. Only
// compare identical surrounding text. Never infer agreement from this check.
fn reversed_direction(claim: &str, quote: &str) -> bool {
    fn plain(text: &str) -> String {
        let mut body = text.trim();
        loop {
            body = body
                .trim_end_matches(['。', '.', '!', '！', ';', '；'])
                .trim_end();
            let Some((prefix, tail)) = body.strip_suffix(']').and_then(|s| s.rsplit_once('['))
            else {
                break;
            };
            if !tail
                .split([',', '，'])
                .all(|id| id.trim().parse::<usize>().is_ok())
            {
                break;
            }
            body = prefix.trim_end();
        }
        body.to_ascii_lowercase()
    }
    let a = plain(claim);
    let b = plain(quote);
    if a == b {
        return false;
    }
    let prefix = a
        .chars()
        .zip(b.chars())
        .take_while(|(x, y)| x == y)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    let (lhs, rhs) = (&a[prefix..], &b[prefix..]);
    let opposite = |x: &str, y: &str| match (lhs.strip_prefix(x), rhs.strip_prefix(y)) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    };
    // Prefixes shared by both alternatives (e.g. 更) have already been removed.
    [
        ("高", "低"),
        ("凉", "暖"),
        ("冷", "热"),
        ("多", "少"),
        ("大", "小"),
        ("快", "慢"),
        ("长", "短"),
        ("强", "弱"),
        ("上升", "下降"),
        ("升高", "降低"),
        ("提高", "降低"),
        ("增加", "减少"),
        ("升温", "降温"),
        ("正相关", "负相关"),
        ("higher", "lower"),
        ("warmer", "cooler"),
        ("greater", "smaller"),
        ("increased", "decreased"),
        ("increase", "decrease"),
        ("rose", "fell"),
        ("positive", "negative"),
        ("above", "below"),
        ("more", "less"),
    ]
    .iter()
    .any(|(x, y)| opposite(x, y) || opposite(y, x))
}

#[test]
fn reversed_comparisons_require_the_same_subject_and_qualifiers() {
    assert!(reversed_direction("流量上升 2% [1]。", "流量下降 2%"));
    assert!(reversed_direction(
        "The average decreased [2, 5].",
        "The average increased."
    ));
    assert!(reversed_direction("A 组得分更高 [3]", "A 组得分更低。"));
    assert!(!reversed_direction("A 组得分更高 [3]", "B 组得分更低。"));
    assert!(!reversed_direction("A 组得分更高 [3]", "A 组得分更高。"));
    assert!(!reversed_direction("流量上升 2% [1]。", "流量下降 3%"));
}

/// Call only on a turn belonging to the requested project. An absent assessment
/// must never be interpreted as a successful evidence check.
pub(crate) fn assess(turn: &ChatTurn, project: Option<&str>) -> Option<ClaimAssessment> {
    let (intro, rows) = sources::parse(turn)?;
    let tool = turn.research_tool.as_ref()?;
    let saved = scoped(tool, project);
    let (body, _) = prose(intro, saved);
    assess_prose(tool, body, &rows, saved)
}

pub(super) fn assess_prose(
    tool: &ResearchToolActivity,
    body: &str,
    rows: &[SummarySource],
    saved: Option<&CitationEvidence>,
) -> Option<ClaimAssessment> {
    let visible = tool.synthesis_sources.as_deref().unwrap_or_default();
    let claims = saved.map_or(&[][..], |receipt| receipt.claims.as_slice());
    if visible.is_empty() && claims.is_empty() {
        return None;
    }
    let sentences = claim_sentences(body);
    let mut statuses = Vec::new();
    for claim in claims {
        let mut status = ClaimStatus::default();
        let mut missing = citations(&claim.text);
        let exact = sentences.contains(&claim.text.as_str());
        let parts = if exact {
            clauses::split(&claim.text)
        } else {
            Vec::new()
        };
        status.atoms = parts
            .iter()
            .map(|part| AtomStatus {
                text: part.text.to_owned(),
                matched_entries: Vec::new(),
            })
            .collect();
        for (index, entry) in claim.evidence.iter().enumerate() {
            let id = entry.source_id;
            let mut items = visible.iter().filter(|s| s.id == id);
            let Some(item) = items.next() else { continue };
            let Some(row) = rows.iter().find(|s| s.id == id) else {
                continue;
            };
            let Some(source) = saved.and_then(|s| matched(s, row)) else {
                continue;
            };
            let atom = if parts.is_empty() {
                None
            } else {
                let Some(n) = clauses::binding(&parts, entry) else {
                    continue;
                };
                if status.atoms.iter().enumerate().any(|(i, a)| {
                    i != n
                        && a.matched_entries
                            .iter()
                            .any(|&j| clauses::same_passage(&claim.evidence[j], entry))
                }) {
                    continue;
                }
                Some(n)
            };
            if !exact
                || items.next().is_some()
                || !missing.contains(&id)
                || source.level == EvidenceLevel::Bibliography
                || source.level != level(&item.level)
                || entry.quote.trim().is_empty()
                || (matches!(entry.relation, ClaimRelation::Supports)
                    && reversed_direction(
                        atom.map_or(claim.text.as_str(), |n| parts[n].text),
                        &entry.quote,
                    ))
                || !source
                    .text
                    .as_deref()
                    .is_some_and(|text| crate::models::contains_paper_quote(text, &entry.quote))
            {
                continue;
            }
            status.matched_entries.push(index);
            if let Some(n) = atom {
                status.atoms[n].matched_entries.push(index);
            }
            let ids = match entry.relation {
                ClaimRelation::Supports => &mut status.supporting_source_ids,
                ClaimRelation::Contradicts => &mut status.contrary_source_ids,
            };
            if !ids.contains(&id) {
                ids.push(id);
            }
            if (source.truncated || item.text_truncated)
                && !status.truncated_source_ids.contains(&id)
            {
                status.truncated_source_ids.push(id);
            }
        }
        // Be conservative when a legacy receipt explicitly records a gap.
        missing.retain(|id| {
            !status.supporting_source_ids.contains(id) && !status.contrary_source_ids.contains(id)
        });
        missing.extend(&claim.missing_source_ids);
        status.missing_source_ids = missing.into_iter().collect();
        statuses.push(status);
    }
    let mut uncovered = claims.is_empty();
    let mut unreviewed = BTreeSet::new();
    for sentence in sentences {
        if !claims.iter().any(|c| c.text == sentence) && sentence.chars().any(char::is_alphanumeric)
        {
            uncovered = true;
            unreviewed.extend(citations(sentence));
        }
    }
    Some(ClaimAssessment {
        claims: statuses,
        uncovered,
        unreviewed_ids: unreviewed.into_iter().collect(),
    })
}

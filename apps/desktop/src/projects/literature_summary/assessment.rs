//! Project the same passage-level checks into chat, the desk and frozen reports.
//! A matching quotation is not proof of the model's interpretation.
use super::{sources, SummarySource};
use crate::research::citation_evidence::{claim_sentences, level};
use kagent_core::{
    agent::research_loop::{
        cites_known_sources, CitationEvidence, ClaimRelation, EvidenceLevel, ResearchToolActivity,
        SourceEvidence,
    },
    chat::ChatTurn,
};
use serde::Serialize;
use std::{cell::RefCell, collections::BTreeSet};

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
}

impl ClaimStatus {
    pub(crate) fn traceable(&self) -> bool {
        !self.supporting_source_ids.is_empty()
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

fn citations(sentence: &str) -> BTreeSet<usize> {
    let ids = RefCell::new(BTreeSet::new());
    if cites_known_sources(sentence, |id| {
        ids.borrow_mut().insert(id);
        true
    }) {
        ids.into_inner()
    } else {
        BTreeSet::new()
    }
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
            if !exact
                || items.next().is_some()
                || !missing.contains(&id)
                || source.level == EvidenceLevel::Bibliography
                || source.level != level(&item.level)
                || entry.quote.trim().is_empty()
                || !source
                    .text
                    .as_deref()
                    .is_some_and(|text| crate::models::contains_paper_quote(text, &entry.quote))
            {
                continue;
            }
            status.matched_entries.push(index);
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

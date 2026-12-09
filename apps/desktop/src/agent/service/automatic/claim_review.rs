//! Match model interpretations to the answer, its actual context, and its saved source material.
use crate::models::{contains_paper_quote, ResearchAnswer};
use kagent_core::agent::research_loop::{
    cites_known_sources, CitationEvidence, ClaimQuote, ClaimReview, EvidenceLevel,
};
use serde_json::Value;
use std::{cell::RefCell, collections::BTreeSet};

const MAX_CLAIMS: usize = 24;
const MAX_REVIEW_BYTES: usize = 24 * 1024;

fn cited_ids(text: &str, observations: &[Value]) -> BTreeSet<usize> {
    let ids = RefCell::new(BTreeSet::new());
    let valid = cites_known_sources(text, |id| {
        if !observations
            .iter()
            .any(|row| row["id"].as_u64() == Some(id as u64))
        {
            return false;
        }
        ids.borrow_mut().insert(id);
        true
    });
    if valid {
        ids.into_inner()
    } else {
        BTreeSet::new()
    }
}

fn check_quote(
    mut quote: ClaimQuote,
    observations: &[Value],
    receipt: &CitationEvidence,
) -> Option<ClaimQuote> {
    let source = receipt.sources.iter().find(|s| s.id == quote.source_id)?;
    if source.level == EvidenceLevel::Bibliography {
        return None;
    }
    let material = source.text.as_deref()?;
    let row = observations
        .iter()
        .find(|row| row["id"].as_u64() == Some(quote.source_id as u64))?;
    if !matches!(row["level"].as_str(), Some("摘要" | "全文节选")) {
        return None;
    }
    let visible = row["text"].as_str()?;
    let matches = |value: &str| {
        !value.trim().is_empty()
            && contains_paper_quote(visible, value)
            && contains_paper_quote(material, value)
    };
    if quote.quote.len() > 1000 || !matches(&quote.quote) {
        return None;
    }
    if quote.condition.len() > 500 || !matches(&quote.condition) {
        quote.condition.clear();
    }
    Some(quote)
}

/// Older providers can return a valid answer without structured interpretations.
/// Its cited prose can still expose missing evidence without guessing a relation.
fn cited_sentences(answer: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let mut fence = None;
    for line in answer.lines() {
        let trimmed = line.trim_start_matches(' ');
        let marker = trimmed.as_bytes().first().copied();
        let length = trimmed.bytes().take_while(|ch| Some(*ch) == marker).count();
        if matches!(marker, Some(b'`' | b'~')) && length >= 3 {
            if let Some((opening, count)) = fence {
                if marker == opening && length >= count && trimmed[length..].trim().is_empty() {
                    fence = None;
                }
            } else {
                fence = Some((marker, length));
            }
        } else if fence.is_none() && !line.starts_with("    ") && !line.starts_with('\t') {
            let line = prose_line(trimmed);
            let mut start = 0;
            for (index, ch) in line.char_indices() {
                if index < start {
                    continue;
                }
                let mut end = index + ch.len_utf8();
                let suffix = &line[end..];
                // A trailing citation belongs to the preceding sentence. Periods
                // inside numbers and identifiers do not end a sentence.
                if suffix.is_empty()
                    || matches!(ch, '。' | '！' | '？')
                    || (matches!(ch, '.' | '!' | '?')
                        && (suffix.starts_with(char::is_whitespace) || suffix.starts_with('[')))
                {
                    while let Some((digits, rest)) = line[end..]
                        .trim_start()
                        .strip_prefix('[')
                        .and_then(|tail| tail.split_once(']'))
                    {
                        if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
                            break;
                        }
                        end = line.len() - rest.len();
                    }
                    let sentence = line[start..end].trim();
                    if sentence.contains('[') && sentence.len() <= 1600 {
                        result.push(sentence);
                    }
                    start = end;
                }
            }
        }
    }
    result
}

fn prose_line(line: &str) -> &str {
    if let Some((marker, text)) = line.split_once(' ') {
        if matches!(marker, "-" | "+" | "*" | ">")
            || marker
                .strip_suffix(['.', ')'])
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
        {
            return text.trim_start();
        }
    }
    line
}

pub(super) fn verify(
    response: &ResearchAnswer,
    window: &Value,
    receipt: &CitationEvidence,
) -> Vec<ClaimReview> {
    let Some(observations) = window.as_array() else {
        return Vec::new();
    };
    let mut reviews = Vec::new();
    let mut remaining = MAX_REVIEW_BYTES;
    let mut add = |review: ClaimReview| {
        let size = serde_json::to_vec(&review).map_or(usize::MAX, |bytes| bytes.len() + 1);
        if reviews.len() < MAX_CLAIMS && size <= remaining {
            remaining -= size;
            reviews.push(review);
        }
    };
    let mut covered = Vec::new();
    let sentences = cited_sentences(&response.answer);
    for item in response
        .claims
        .as_array()
        .into_iter()
        .flatten()
        .take(MAX_CLAIMS)
    {
        let Some(text) = item["text"]
            .as_str()
            .map(str::trim)
            .filter(|s| sentences.contains(s) && !covered.contains(s))
        else {
            continue;
        };
        let ids = cited_ids(text, observations);
        if ids.is_empty() {
            continue;
        }
        let mut missing = ids.clone();
        let mut evidence = Vec::new();
        for raw in item["evidence"].as_array().into_iter().flatten().take(12) {
            let Ok(proposal) = serde_json::from_value::<ClaimQuote>(raw.clone()) else {
                continue;
            };
            if ids.contains(&proposal.source_id) {
                if let Some(quote) = check_quote(proposal, observations, receipt) {
                    missing.remove(&quote.source_id);
                    if !evidence.contains(&quote) {
                        evidence.push(quote);
                    }
                }
            }
        }
        let conditions = item["conditions"]
            .as_str()
            .map(str::trim)
            .filter(|s| s.len() <= 500 && text.contains(s))
            .unwrap_or_default();
        covered.push(text);
        add(ClaimReview {
            text: text.to_owned(),
            conditions: conditions.to_owned(),
            evidence,
            missing_source_ids: missing.into_iter().collect(),
        });
    }
    for text in sentences {
        if covered.contains(&text) {
            continue;
        }
        let ids = cited_ids(text, observations);
        if !ids.is_empty() {
            add(ClaimReview {
                text: text.to_owned(),
                conditions: String::new(),
                evidence: Vec::new(),
                missing_source_ids: ids.into_iter().collect(),
            });
        }
    }
    reviews
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn trailing_citations_bind_only_to_their_own_sentence() {
        for (first, second) in [
            ("A improved. [1]", "B declined. [2]"),
            ("A 提升。[1]", "B 降低。[2]"),
            ("A improved [1].", "B declined [2]."),
            ("A 提升 [1]。", "B 降低 [2]。"),
            ("A 提升。[1][2]", "B 降低。[3]"),
        ] {
            let answer = format!("{first} {second}");
            assert_eq!(cited_sentences(&answer), [first, second]);
        }
    }

    #[test]
    fn checks_each_passage_and_condition_against_both_windows() {
        let receipt = serde_json::from_value(json!({"project":"A","sources":[
            {"id":1,"level":"abstract","title":"One","text":"Under A: scores rise. Saved only."},
            {"id":2,"level":"fulltext_excerpt","title":"Two","text":"Under B: scores fall."},
            {"id":3,"level":"bibliography","title":"Three"},
            {"id":4,"level":"abstract","title":"Four","text":"kept"}
        ]}))
        .unwrap();
        let window = json!([
            {"id":1,"level":"摘要","text":"Under A: scores rise. Visible only."},
            {"id":2,"level":"全文节选","text":"Under B: scores fall."},
            {"id":3,"level":"题录","text":"not evidence"},
            {"id":4,"level":"摘要","text":"not kept"}]);
        let text = "在 A 条件下评分改善 [1] [2] [3] [4]。";
        let response = ResearchAnswer {
            answer: text.into(),
            claims: json!([
                {"text":text,"conditions":"A 条件下","evidence":[
                    {"source_id":1,"relation":"supports","quote":"scores rise.","condition":"Under A"},
                    {"source_id":1,"relation":"supports","quote":"Saved only."},
                    {"source_id":2,"relation":"contradicts","quote":"scores fall.","condition":"Under A"},
                    {"source_id":3,"relation":"supports","quote":"not evidence"},
                    {"source_id":4,"relation":"supports","quote":"not kept"},
                    {"source_id":5,"relation":"supports","quote":"made up"}
                ]}
            ]),
        };
        let reviews = verify(&response, &window, &receipt);
        assert_eq!(reviews.len(), 1);
        assert_eq!(reviews[0].conditions, "A 条件下");
        assert_eq!(reviews[0].evidence.len(), 2);
        assert_eq!(reviews[0].evidence[0].condition, "Under A");
        assert_eq!(reviews[0].evidence[1].condition, "");
        assert_eq!(reviews[0].missing_source_ids, [3, 4]);
        assert!(
            receipt.claims.is_empty(),
            "legacy receipts have no claim metadata"
        );
    }

    #[test]
    fn bibliography_cannot_support_a_result_and_code_cannot_introduce_a_claim() {
        let receipt = serde_json::from_value(json!({"project":null,"sources":[
            {"id":1,"level":"bibliography","title":"Only a title"}]}))
        .unwrap();
        let window = json!([{"id":1,"level":"题录"}]);
        let real = "完整结论待复核 [1]。";
        let code = "代码示例 [1]。";
        let foreign = "这条没编号。";
        let response = ResearchAnswer {
            answer: format!("{real}\n```\n{code}\n```\n{foreign}\n行内示例 `[1]`。"),
            claims: json!([{"text":code},{"text":foreign},{"text":"结论待复核 [1]。"}]),
        };
        let reviews = verify(&response, &window, &receipt);
        assert_eq!(reviews.len(), 1);
        assert_eq!(reviews[0].text, real);
        assert!(reviews[0].evidence.is_empty());
        assert_eq!(reviews[0].missing_source_ids, [1]);
        let legacy_response = ResearchAnswer {
            answer: real.into(),
            claims: Value::Null,
        };
        assert_eq!(reviews, verify(&legacy_response, &window, &receipt));
    }
}

//! Match model interpretations to the answer, its actual context, and its saved source material.
use crate::models::{contains_paper_quote, ResearchAnswer};
use crate::research::citation_evidence::clauses;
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

fn cited_sentences(answer: &str) -> Vec<&str> {
    crate::research::citation_evidence::claim_sentences(answer)
        .into_iter()
        .filter(|text| text.contains('[') && text.len() <= 1600)
        .collect()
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
        let parts = clauses::split(text);
        let mut evidence = Vec::new();
        for raw in item["evidence"].as_array().into_iter().flatten().take(12) {
            let Ok(proposal) = serde_json::from_value::<ClaimQuote>(raw.clone()) else {
                continue;
            };
            if ids.contains(&proposal.source_id) {
                if let Some(mut quote) = check_quote(proposal, observations, receipt) {
                    quote.atom = if parts.is_empty() {
                        String::new()
                    } else {
                        let Some(index) = clauses::binding(&parts, &quote) else {
                            continue;
                        };
                        let atom = parts[index].text;
                        if evidence.iter().any(|q: &ClaimQuote| {
                            q.atom != atom && clauses::same_passage(q, &quote)
                        }) {
                            continue;
                        }
                        atom.to_owned()
                    };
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
    fn two_cross_language_bindings_must_not_reuse_one_extracted_passage() {
        let text = "甲地用电量下降，乙地成本也下降 [1]。";
        let source = "Power use fell. Costs also fell.";
        let receipt = serde_json::from_value(json!({"project":null,"sources":[
            {"id":1,"level":"abstract","title":"Study","text":source}
        ]}))
        .unwrap();
        let window = json!([{"id":1,"level":"摘要","text":source}]);
        let response = ResearchAnswer {
            answer: text.to_owned(),
            claims: json!([{"text":text,"evidence":[
                {"atom":"甲地用电量下降","source_id":1,"relation":"supports","quote":"Power use fell."},
                {"atom":"乙地成本也下降","source_id":1,"relation":"supports","quote":"Power use fell"},
                {"atom":"乙地成本也下降","source_id":1,"relation":"supports","quote":"Invented."},
                {"atom":"乙地成本也下降","source_id":1,"relation":"supports","quote":"Costs also fell."}
            ]}]),
        };
        let reviews = verify(&response, &window, &receipt);
        assert_eq!(reviews[0].evidence.len(), 2);
        assert_eq!(reviews[0].evidence[0].atom, "甲地用电量下降");
        assert_eq!(reviews[0].evidence[1].quote, "Costs also fell.");
    }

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
    fn measurements_must_be_complete_in_both_windows() {
        let text = "温差为 2 °C [1]。";
        let response = ResearchAnswer {
            answer: text.into(),
            claims: json!([{"text":text,"evidence":[
                {"source_id":1,"relation":"supports","quote":"2 °C","condition":"0 days"}
            ]}]),
        };
        for (saved, visible, accepted) in [
            ("12 °C", "2 °C", false),
            ("2 °C", "12 °C", false),
            ("2 °C", "2 °C", true),
        ] {
            let receipt = serde_json::from_value(json!({"project":"A","sources":[
                {"id":1,"level":"abstract","title":"One","text":format!("10 days, {saved}")}
            ]}))
            .unwrap();
            let window = json!([{"id":1,"level":"摘要","text":format!("10 days, {visible}")}]);
            let reviews = verify(&response, &window, &receipt);
            assert_eq!(reviews.len(), 1);
            if accepted {
                assert_eq!(reviews[0].evidence[0].condition, "");
                assert!(reviews[0].missing_source_ids.is_empty());
            } else {
                assert!(reviews[0].evidence.is_empty());
                assert_eq!(reviews[0].missing_source_ids, [1]);
            }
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

use super::{source_excerpt, Evidence, MAX_SOURCE_TEXT};
use std::collections::{HashMap, HashSet};

// Chinese character pairs allow a question and a passage to share a term
// without requiring a segmentation service. Latin terms match whole words.
fn terms(text: &str) -> HashSet<String> {
    let mut result = HashSet::new();
    let mut word = String::new();
    let mut previous_han = None;
    for ch in text.chars().chain(std::iter::once(' ')) {
        let han = matches!(ch, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{20000}'..='\u{2fa1f}');
        if !han && ch.is_alphanumeric() {
            word.extend(ch.to_lowercase());
        } else if !word.is_empty() {
            if word.len() > 1
                && word.chars().any(char::is_alphabetic)
                && !matches!(
                    word.as_str(),
                    "what"
                        | "how"
                        | "did"
                        | "does"
                        | "find"
                        | "from"
                        | "the"
                        | "and"
                        | "with"
                        | "for"
                        | "in"
                        | "of"
                        | "on"
                        | "to"
                        | "an"
                        | "papers"
                        | "research"
                        | "study"
                        | "studies"
                        | "pubmed"
                        | "crossref"
                )
            {
                result.insert(std::mem::take(&mut word));
            } else {
                word.clear();
            }
        }
        if han {
            if let Some(prev) = previous_han {
                result.insert(format!("{prev}{ch}"));
            }
            previous_han = Some(ch);
        } else {
            previous_han = None;
        }
    }
    result
}

pub(super) fn ordered(evidence: &[Evidence], question: &str, query: Option<&str>) -> Vec<usize> {
    let mut wanted = terms(question);
    if let Some(query) = query {
        wanted.extend(terms(query));
    }
    let mut frequency = HashMap::new();
    let mut matches = Vec::with_capacity(evidence.len());
    for row in evidence {
        let mut document = terms(&row.title);
        let readable = matches!(row.level.as_str(), "摘要" | "全文节选")
            && row.text.as_deref().is_some_and(|s| !s.trim().is_empty());
        if readable {
            if let Some(text) = &row.text {
                document.extend(terms(&source_excerpt(text, &row.level, MAX_SOURCE_TEXT)));
            }
        }
        document.retain(|term| wanted.contains(term));
        for term in &document {
            *frequency.entry(term.clone()).or_insert(0usize) += 1;
        }
        matches.push((readable, document));
    }
    let mut ids: Vec<_> = (1..=evidence.len()).collect();
    ids.sort_by_cached_key(|&id| {
        let (readable, words) = &matches[id - 1];
        let score: usize = words
            .iter()
            .map(|term| evidence.len() / frequency[term])
            .sum();
        std::cmp::Reverse((*readable, score, id))
    });
    ids
}

#[cfg(test)]
mod tests {
    use super::super::{observations, Evidence, ObservationWindow};
    use serde_json::json;

    #[test]
    fn a_five_source_window_selects_passages_for_the_question_across_pages() {
        let passages = [
            (
                "摘要",
                "External validation measured calibration in four independent hospitals.",
            ),
            ("全文节选", "研究记录了各中心的外部验证结果及校准误差。"),
            (
                "摘要",
                "External validation found calibration varied by hospital.",
            ),
            ("摘要", "Reporting standards were discussed."),
            ("摘要", "The investigators released a protocol."),
            ("摘要", "Recruitment involved five hospitals."),
            ("摘要", "Investigators described costs."),
            ("摘要", "Training set performance was measured."),
            ("摘要", "Implementation required six months."),
            (
                "摘要",
                "Calibration during external validation was reported separately.",
            ),
        ];
        let rows: Vec<Evidence> = passages
            .iter()
            .enumerate()
            .map(|(i, (level, text))| {
                serde_json::from_value(json!({"locator":format!("record {}", i + 1), "level":level,
            "title":"Multicentre evaluation", "text":text, "urls":[]}))
                .unwrap()
            })
            .collect();
        let question = "How did calibration change in external validation? 外部验证中的校准如何？";
        let relevant = [1, 2, 3, 10];
        let window = observations(
            &rows,
            Some(5),
            question,
            None,
            ObservationWindow::Synthesis(&[]),
            &[],
        );
        assert_eq!(window.len(), 5);
        let ids: Vec<_> = window
            .iter()
            .map(|r| r["id"].as_u64().unwrap() as usize)
            .collect();
        assert_eq!(
            ids.iter().filter(|id| relevant.contains(id)).count(),
            4,
            "{ids:?}"
        );
        for row in window {
            let (level, text) = passages[row["id"].as_u64().unwrap() as usize - 1];
            assert_eq!(row["text"], text);
            assert_eq!(row["level"], level);
        }
    }
}

//! Keep subclaim boundaries independent of what the model chose to cite.
use kagent_core::agent::research_loop::{cites_known_sources, ClaimQuote};
use std::{cell::RefCell, collections::BTreeSet};

pub(crate) fn citations(sentence: &str) -> BTreeSet<usize> {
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

pub(crate) struct Clause<'a> {
    pub text: &'a str,
    ids: BTreeSet<usize>,
}

fn phrase(mut text: &str) -> &str {
    loop {
        text = text
            .trim()
            .trim_end_matches(['。', '.', '!', '！', '?', '？', ';', '；', ',', '，'])
            .trim_end();
        let Some((rest, tail)) = text.strip_suffix(']').and_then(|s| s.rsplit_once('[')) else {
            return text;
        };
        if !tail
            .split([',', '，'])
            .all(|s| s.trim().parse::<usize>().is_ok())
        {
            return text;
        }
        text = rest;
    }
}

// Conservative, explainable boundary suggestions. Don't split a list of subjects,
// thousands separators, conditions, bracketed intervals or a group of citations.
fn outcome(part: &str) -> bool {
    let part = phrase(part);
    if part.is_empty() {
        return false;
    }
    let lower = part.to_ascii_lowercase();
    [
        "下降",
        "降低",
        "下跌",
        "升高",
        "增长",
        "升至",
        "降至",
        "降幅",
        "增加",
        "减少",
        "上升",
        "提高",
        "减小",
        "扩大",
        "缩小",
        "改善",
        "减轻",
        "恶化",
        "提升",
        "增强",
        "减弱",
        "相关",
        "显著",
        "变化",
        "不变",
        "高于",
        "低于",
        "超过",
        "达到",
        "优于",
        "劣于",
        "发现",
        "显示",
        "导致",
        "影响",
        "支持",
        "观察到",
        "拒绝",
        "为 ",
        "%",
        "％",
        "=",
        "<",
        ">",
        "≤",
        "≥",
        " rose",
        " rise",
        " fell",
        " fall",
        " increas",
        " decreas",
        " improv",
        " declin",
        " reduc",
        " drop",
        " higher",
        " lower",
        " chang",
        " unchanged",
        " significant",
        " was ",
        " were ",
        " is ",
        " are ",
        " found",
    ]
    .iter()
    .any(|value| lower.contains(value))
}

pub(crate) fn split(text: &str) -> Vec<Clause<'_>> {
    if text.len() > 1600 {
        return Vec::new();
    }
    let lower = text.to_ascii_lowercase();
    let mut depth = 0usize;
    let mut start = 0;
    let mut parts = Vec::new();
    for (i, ch) in text.char_indices() {
        if i < start {
            continue;
        }
        match ch {
            '[' | '(' | '（' | '【' | '“' | '「' => depth += 1,
            ']' | ')' | '）' | '】' | '”' | '」' => depth = depth.saturating_sub(1),
            _ => (),
        }
        if depth != 0 {
            continue;
        }
        let Some(delimiter) = [
            "，",
            ",",
            "；",
            ";",
            "并且",
            "并",
            "而且",
            "且",
            "而",
            "但",
            " and ",
            " while ",
            " but ",
            " whereas ",
        ]
        .into_iter()
        .find(|s| lower[i..].starts_with(s)) else {
            continue;
        };
        let next = i + delimiter.len();
        let (left, right) = (&text[start..i], &text[next..]);
        if delimiter == ","
            && left.ends_with(|c: char| c.is_ascii_digit())
            && right.starts_with(|c: char| c.is_ascii_digit())
        {
            continue;
        }
        if !(matches!(ch, '；' | ';') || outcome(left) && outcome(right)) {
            continue;
        }
        if phrase(left).is_empty() || phrase(right).is_empty() {
            continue;
        }
        parts.push(left);
        start = next;
    }
    if parts.is_empty() {
        return vec![];
    }
    parts.push(&text[start..]);
    let mut clauses: Vec<_> = parts
        .into_iter()
        .map(|s| Clause {
            text: phrase(s),
            ids: citations(s),
        })
        .collect();
    // Only a single citation group at sentence end can apply to all clauses.
    let (last, others) = clauses.split_last_mut().unwrap();
    if others.iter().all(|c| c.ids.is_empty()) && !last.text.contains('[') {
        for c in others {
            c.ids.clone_from(&last.ids);
        }
    }
    clauses
}

/// A copied phrase identifies a *location*, not the correctness of the relation.
/// Never let a guessed model label override an unambiguous verbatim location.
pub(crate) fn binding(clauses: &[Clause<'_>], entry: &ClaimQuote) -> Option<usize> {
    let atom = phrase(&entry.atom);
    let passage = phrase(&entry.quote);
    if passage.is_empty() {
        return None;
    }
    let mut literal = clauses
        .iter()
        .enumerate()
        .filter(|(_, c)| passage.contains(c.text));
    let copied = literal.next().map(|(i, _)| i);
    if literal.next().is_some() {
        return None;
    }
    let index = if atom.is_empty() {
        copied?
    } else {
        let mut matches = clauses.iter().enumerate().filter(|(_, c)| c.text == atom);
        let (index, _) = matches.next()?;
        if matches.next().is_some() || copied.is_some_and(|n| n != index) {
            return None;
        }
        index
    };
    clauses[index]
        .ids
        .contains(&entry.source_id)
        .then_some(index)
}

pub(crate) fn same_passage(a: &ClaimQuote, b: &ClaimQuote) -> bool {
    let (a_text, b_text) = (phrase(&a.quote), phrase(&b.quote));
    a.source_id == b.source_id && (a_text.contains(b_text) || b_text.contains(a_text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn separate_results_keep_each_condition_and_inline_citation() {
        for (s, expected) in [
            (
                "在 2022 年，甲地用电量下降 2.5%（95% CI, 1–3），乙地成本也下降 [1]。",
                [
                    "在 2022 年，甲地用电量下降 2.5%（95% CI, 1–3）",
                    "乙地成本也下降",
                ],
            ),
            (
                "甲地用电量没有下降且乙地成本低于去年 [1]。",
                ["甲地用电量没有下降", "乙地成本低于去年"],
            ),
            (
                "A rose to 1,200 [1] and B fell [2].",
                ["A rose to 1,200", "B fell"],
            ),
        ] {
            let parts = split(s);
            assert_eq!(parts.iter().map(|c| c.text).collect::<Vec<_>>(), expected);
            assert_eq!(parts[0].ids, BTreeSet::from([1]));
            assert_eq!(
                parts[1].ids,
                BTreeSet::from([if s.starts_with('A') { 2 } else { 1 }])
            );
        }
        assert!(split("相较于去年，甲地和乙地用电量下降 [1]。").is_empty());
    }

    #[test]
    fn require_a_unique_location_and_the_right_source() {
        let parts = split("A rose [1] and B fell [2].");
        let q = |id, atom, quote| {
            serde_json::from_value(
                json!({"source_id":id,"relation":"supports","atom":atom,"quote":quote}),
            )
            .unwrap()
        };
        assert_eq!(binding(&parts, &q(1, "", "A rose.")), Some(0));
        assert_eq!(
            binding(&parts, &q(2, "B fell", "Costs decreased.")),
            Some(1)
        );
        assert_eq!(binding(&parts, &q(1, "B fell", "Costs decreased.")), None);
        assert_eq!(binding(&parts, &q(2, "B fell", "A rose.")), None);
        assert_eq!(
            binding(
                &parts,
                &q(2, "A rose [1] and B fell [2].", "Costs decreased.")
            ),
            None
        );
        assert_eq!(binding(&parts, &q(2, "B fell", "A rose and B fell.")), None);
        assert!(same_passage(
            &q(1, "A rose", "Power use fell."),
            &q(1, "B fell", "use fell")
        ));
    }
}

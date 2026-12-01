use serde_json::Value;
use std::collections::BTreeSet;

pub(super) const SYNTHESIS: &str = "整理科研答复";

/// Only report host-assigned identifiers present in the outbound observations.
pub(super) fn describe(context: &Value) -> Option<String> {
    let total = context["source_count"].as_u64().filter(|n| *n > 0)?;
    let ids: BTreeSet<_> = context["observations"]
        .as_array()?
        .iter()
        .map(|row| row["id"].as_u64().filter(|id| (1..=total).contains(id)))
        .collect::<Option<_>>()?;
    let mut note = format!("已收录 {total} 条来源，本次整理可见 {} 条", ids.len());
    let mut ranges: Vec<(u64, u64)> = Vec::new();
    for id in ids {
        match ranges.last_mut() {
            Some((_, end)) if end.checked_add(1) == Some(id) => *end = id,
            _ => ranges.push((id, id)),
        }
    }
    if !ranges.is_empty() {
        let labels = ranges
            .into_iter()
            .map(|(start, end)| {
                if start == end {
                    format!("[{start}]")
                } else {
                    format!("[{start}]–[{end}]")
                }
            })
            .collect::<Vec<_>>();
        note.push_str(&format!("（{}）", labels.join("、")));
    }
    Some(note)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn summarizes_only_identifiers_actually_visible_in_the_outbound_context() {
        let describe_ids = |total: u64, ids: &[u64]| {
            let rows: Vec<_> = ids
                .iter()
                .map(|id| json!({"id": id, "text":"unlogged excerpt"}))
                .collect();
            describe(&json!({"source_count":total, "observations":rows}))
        };
        assert_eq!(
            describe_ids(3, &[1, 2, 3]).as_deref(),
            Some("已收录 3 条来源，本次整理可见 3 条（[1]–[3]）")
        );
        assert_eq!(
            describe_ids(8, &[8, 2, 3, 5]).as_deref(),
            Some("已收录 8 条来源，本次整理可见 4 条（[2]–[3]、[5]、[8]）")
        );
        assert_eq!(
            describe_ids(5, &[]).as_deref(),
            Some("已收录 5 条来源，本次整理可见 0 条")
        );
        assert_eq!(describe_ids(0, &[]), None);
        assert_eq!(describe_ids(3, &[4]), None);
    }
}

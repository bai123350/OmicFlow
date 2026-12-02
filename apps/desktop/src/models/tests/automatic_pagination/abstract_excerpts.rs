use super::*;

#[tokio::test]
async fn long_pubmed_abstract_keeps_its_closing_finding_in_the_synthesis_window() {
    let opening = "Objective: Compare changes in the primary endpoint.";
    let conclusion = "Conclusion: The primary endpoint did not improve between groups.";
    let original = format!(
        "{opening} {}{conclusion}",
        "重复测量 longitudinal follow-up. ".repeat(110)
    );
    assert!(original.chars().count() > 2000);
    let supplement = json!({"structuredContent":{"articles":[
        {"identifiers":{"pmid":"105"},"abstract":original}
    ]}});
    let (turn, contexts) = run_scenario(
        "调研肝癌摘要",
        vec![
            SELECT_ABSTRACTS,
            r#"{"action":"read_abstracts","source_ids":[4,5]}"#,
            r#"{"answer":"选读材料见 [4] [5]。"}"#,
        ],
        vec![(0, 5, false)],
        Some(1),
        1,
        Some(supplement),
        50,
    )
    .await;
    let observations = contexts.last().unwrap()["observations"].as_array().unwrap();
    assert_eq!(observations.len(), 2);
    let (short, long) = (&observations[0], &observations[1]);
    assert_eq!(short["id"], 4);
    assert_eq!(short["level"], "摘要");
    assert_eq!(short["text"], "Verified abstract for 104");
    assert!(!short["text_truncated"].as_bool().unwrap_or(false));

    assert_eq!(long["id"], 5);
    assert_eq!(long["level"], "摘要");
    assert_eq!(long["text_truncated"], true);
    let excerpt = long["text"].as_str().unwrap();
    assert!(excerpt.len() <= 1400);
    assert!(excerpt.starts_with(opening));
    assert!(
        excerpt.ends_with(conclusion),
        "missing the sole statement of the outcome"
    );
    let gap = "\n…（摘要中段已省略）…\n";
    let (head, tail) = excerpt.split_once(gap).expect("omission between excerpts");
    assert!(original.starts_with(head));
    assert!(original.ends_with(tail));
    assert!(!tail.contains(gap));
    assert_synthesis_sources(&turn, &contexts);
}

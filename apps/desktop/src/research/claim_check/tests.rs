use super::*;
const SUPPORT: &str = "Scores increased among adult readers on the held-out set.";
const CONTRARY: &str = "Scores were lower among adult readers on the held-out set.";

fn claim() -> ClaimReview {
    ClaimReview {
        text: "Reading scores improved [1].".into(),
        conditions: "adult readers".into(),
        evidence: vec![],
        missing_source_ids: vec![1],
    }
}

fn old_record(level: EvidenceLevel, text: Option<&str>) -> SourceEvidence {
    SourceEvidence {
        id: 1,
        title: "Reading scores".into(),
        level,
        text: text.map(str::to_owned),
        truncated: false,
        page: None,
        wisp_study: None,
    }
}

fn source(title: &str, id: &str, text: Option<&str>) -> CheckedSource {
    checked(
        title.into(),
        format!("https://pubmed.ncbi.nlm.nih.gov/{id}/"),
        None,
        Some(id.into()),
        text,
    )
}

fn quote(id: usize, relation: &str, text: &str) -> JudgedQuote {
    JudgedQuote {
        id,
        relation: relation.into(),
        quote: text.into(),
        condition: None,
    }
}

fn audit(purpose: &str) -> QueryAudit {
    QueryAudit {
        provider: "PubMed".into(),
        purpose: purpose.into(),
        query: "reading scores".into(),
        returned: 1,
        error: None,
    }
}

fn pubmed_row(title: &str, id: &str, doi: &str, text: Option<&str>) -> CheckedSource {
    let mut row = source(title, id, text);
    row.doi_url = Some(format!("https://doi.org/10.1234/{doi}"));
    row
}

#[test]
fn conflicting_pmids_or_dois_cannot_lend_an_abstract_or_decide_the_claim() {
    for (id, doi) in [("202", "SHARED"), ("101", "different")] {
        let mut result = CheckResult::unresolved();
        result.queries.push(audit("neutral"));
        merge_rows(
            &mut result,
            vec![pubmed_row("A", "101", "shared", None)],
            &[],
        );
        result.queries.push(audit("counterevidence"));
        merge_rows(
            &mut result,
            vec![pubmed_row("B", id, doi, Some(CONTRARY))],
            &[],
        );
        apply_judgment(
            &mut result,
            Judgment {
                evidence: vec![
                    quote(1, "contradicts", CONTRARY),
                    quote(2, "contradicts", CONTRARY),
                ],
            },
            &claim(),
            &[],
        );
        summarize(&mut result);
        assert_eq!(result.verdict, "unresolved", "{id} / {doi}");
        assert_eq!(result.sources.len(), 2);
        assert!(result.sources[0].excerpt.is_none());
        assert_eq!(result.sources[0].query_indices, [1]);
        assert_eq!(result.sources[1].query_indices, [2]);
        assert_eq!(result.sources[1].pmid.as_deref(), Some(id));
        assert_eq!(result.sources[1].title, "B");
        assert!(result
            .sources
            .iter()
            .all(|s| s.quote.is_none() && !s.new_evidence));
        assert!(json!(result)["sources"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["identity_conflict"] == true));
        assert!(result.counterevidence_gain.unwrap().contradicts.is_empty());
    }
}

#[test]
fn a_bridging_record_excludes_both_owners_but_not_independent_evidence() {
    let mut result = CheckResult::unresolved();
    result.queries.push(audit("neutral"));
    merge_rows(
        &mut result,
        vec![
            pubmed_row("A", "101", "first", Some(CONTRARY)),
            pubmed_row("B", "202", "second", Some(CONTRARY)),
            pubmed_row("Independent", "303", "third", Some(SUPPORT)),
        ],
        &[],
    );
    result.queries.push(audit("counterevidence"));
    merge_rows(
        &mut result,
        vec![
            pubmed_row("Bridge", "101", "second", Some(CONTRARY)),
            source("Repeat without DOI", "202", Some(CONTRARY)),
        ],
        &[],
    );
    apply_judgment(
        &mut result,
        Judgment {
            evidence: vec![
                quote(1, "contradicts", CONTRARY),
                quote(2, "contradicts", CONTRARY),
                quote(3, "supports", SUPPORT),
                quote(4, "contradicts", CONTRARY),
                quote(5, "contradicts", CONTRARY),
            ],
        },
        &claim(),
        &[],
    );
    summarize(&mut result);
    assert_eq!(result.verdict, "supported");
    assert_eq!(result.sources[2].quote.as_deref(), Some(SUPPORT));
    assert!(result
        .sources
        .iter()
        .filter(|s| s.title != "Independent")
        .all(|s| s.quote.is_none()));
}

#[test]
fn compatible_pubmed_hits_enrich_missing_metadata_and_preserve_previous_identity() {
    let previous = ["https://doi.org/10.1234/shared".into()];
    let mut result = CheckResult::unresolved();
    result.queries.push(audit("neutral"));
    merge_rows(&mut result, vec![source("A", "101", None)], &previous);
    result.queries.push(audit("counterevidence"));
    merge_rows(
        &mut result,
        vec![
            pubmed_row("A", "101", "shared", None),
            pubmed_row("A", "101", "SHARED", Some(SUPPORT)),
        ],
        &previous,
    );
    apply_judgment(
        &mut result,
        Judgment {
            evidence: vec![quote(1, "supports", SUPPORT)],
        },
        &claim(),
        &[],
    );
    summarize(&mut result);
    assert_eq!(result.verdict, "supported");
    assert_eq!(result.sources.len(), 1);
    let row = &result.sources[0];
    assert_eq!(
        row.doi_url.as_deref(),
        Some("https://doi.org/10.1234/shared")
    );
    assert!(row.previously_seen);
    assert_eq!(row.query_indices, [1, 2]);
    assert_eq!(row.quote.as_deref(), Some(SUPPORT));
}

#[test]
fn counterevidence_gain_counts_verified_results_unique_to_the_second_search() {
    const CHILDREN: &str = "Only children were eligible for this validation.";
    let mut result = CheckResult::unresolved();
    result.queries.push(audit("neutral"));
    merge_rows(
        &mut result,
        vec![source("Overlap", "1", Some(CONTRARY))],
        &[],
    );
    result.queries.push(audit("counterevidence"));
    merge_rows(
        &mut result,
        vec![
            source("Overlap", "1", Some(CONTRARY)),
            source("Replication", "2", Some(CONTRARY)),
            source("Different population", "3", Some(CHILDREN)),
            source("Title only", "4", None),
            source("Unexplained difference", "5", Some(CHILDREN)),
        ],
        &[],
    );
    let mut different = quote(3, "incomparable", CHILDREN);
    different.condition = Some("Only children".into());
    apply_judgment(
        &mut result,
        Judgment {
            evidence: vec![
                quote(1, "contradicts", CONTRARY),
                quote(2, "contradicts", CONTRARY),
                different,
                quote(4, "incomparable", CHILDREN),
                quote(5, "incomparable", CHILDREN),
            ],
        },
        &claim(),
        &[],
    );
    summarize(&mut result);
    assert_eq!(result.sources[2].relation.as_deref(), Some("incomparable"));
    assert!(result.sources[3..].iter().all(|s| s.relation.is_none()));
    assert_eq!(
        json!(result)["counterevidence_gain"],
        json!({"contradicts":[2],"incomparable":[3]})
    );
    result
        .sources
        .retain(|s| s.relation.as_deref() == Some("incomparable"));
    summarize(&mut result);
    assert_eq!(result.verdict, "unresolved");
    assert!(!result.summary.contains("已在原材料中保存"));
    result.queries[0].error = Some("neutral search failed".into());
    summarize(&mut result);
    assert!(json!(result)["counterevidence_gain"].is_null());
}

#[test]
fn new_passages_of_old_papers_count_but_already_saved_text_does_not() {
    for (level, text, is_new) in [
        (EvidenceLevel::Bibliography, None, true),
        (
            EvidenceLevel::Abstract,
            Some("Study registration only."),
            true,
        ),
        (EvidenceLevel::FulltextExcerpt, Some(SUPPORT), false),
    ] {
        let old = [old_record(level, text)];
        let mut result = CheckResult::unresolved();
        for purpose in ["neutral", "counterevidence"] {
            result.queries.push(audit(purpose));
            merge_rows(
                &mut result,
                vec![source("Reading scores", "42", Some(SUPPORT))],
                &["https://pubmed.ncbi.nlm.nih.gov/42".into()],
            );
        }
        apply_judgment(
            &mut result,
            Judgment {
                evidence: vec![quote(1, "supports", SUPPORT)],
            },
            &claim(),
            &old,
        );
        summarize(&mut result);
        assert_eq!(result.sources.len(), 1);
        let row = &result.sources[0];
        assert!(row.previously_seen);
        assert_eq!(row.query_indices, [1, 2]);
        assert_eq!(row.new_evidence, is_new);
        assert_eq!(
            result.verdict,
            if is_new { "supported" } else { "unresolved" }
        );
    }
}

#[test]
fn neither_metadata_nor_hallucinated_or_spliced_quotes_or_conditions_determine_verdict() {
    let gap = format!("opening words{}closing detail", pubmed::ABSTRACT_GAP);
    let mut result = CheckResult::unresolved();
    result.sources = vec![
        source(SUPPORT, "1", None),
        source("Unrelated", "2", Some(CONTRARY)),
        source("Cropped", "3", Some(&gap)),
        source("Real passage", "4", Some(SUPPORT)),
        source("Ambiguous", "5", Some(SUPPORT)),
    ];
    let mut invented_scope = quote(4, "supports", SUPPORT);
    invented_scope.condition = Some("unobserved subgroup".into());
    apply_judgment(
        &mut result,
        Judgment {
            evidence: vec![
                quote(1, "supports", SUPPORT),
                quote(2, "supports", SUPPORT),
                quote(3, "contradicts", &gap),
                invented_scope,
                quote(5, "supports", SUPPORT),
                quote(5, "contradicts", SUPPORT),
                quote(0, "contradicts", CONTRARY),
            ],
        },
        &claim(),
        &[],
    );
    summarize(&mut result);
    assert!(result.sources.iter().all(|s| s.quote.is_none()));
    assert_eq!(result.verdict, "unresolved");
}

#[test]
fn opposing_observations_and_their_conditions_remain_visible() {
    let mut result = CheckResult::unresolved();
    result.sources = vec![
        source("Original", "1", Some(SUPPORT)),
        source("Replication", "2", Some(CONTRARY)),
    ];
    let mut contrary = quote(2, "contradicts", CONTRARY);
    contrary.condition = Some("adult readers".into());
    apply_judgment(
        &mut result,
        Judgment {
            evidence: vec![contrary],
        },
        &claim(),
        &[],
    );
    summarize(&mut result);
    assert_eq!(result.verdict, "contradicted");
    apply_judgment(
        &mut result,
        Judgment {
            evidence: vec![quote(1, "supports", SUPPORT)],
        },
        &claim(),
        &[],
    );
    summarize(&mut result);
    assert_eq!(result.verdict, "mixed");
    assert_eq!(
        result.sources[1].condition.as_deref(),
        Some("adult readers")
    );
}

#[test]
fn scope_and_planned_keywords_exclude_private_data_and_keep_two_search_purposes() {
    for private in [
        "材料在C:\\topics\\notes.txt",
        "保存在/Users/home",
        "token=foobar",
        "见 ../private",
        "E:/secret",
        "authorization: Bearer not-public",
    ] {
        assert!(!safe_scope(private), "{private}");
    }
    assert!(safe_scope("A/B scores improved [1]."));
    assert!(safe_scope("Dosages expressed in mg/kg. Precision@10."));
    let clean = public_scope("Risk-adjusted precision@10 and recall@5\nimproved [1] (https://doi.org/10.1000/abc?token=private).").unwrap();
    assert!(clean.contains("precision@10 and recall@5 improved [1]"));
    assert!(!clean.contains("private") && !clean.contains("doi.org"));
    for private in [
        "user@lab.org",
        "user@123.com",
        "sk-hidden-test",
        "数据位于/home/shared",
        "inputs in C:/papers",
        "cohort/private/patients.csv",
    ] {
        assert!(public_scope(private).is_none(), "{private}");
    }
    let plan = Queries {
        neutral: "https://localhost/private".into(),
        counterevidence: "scores at /home/me".into(),
    };
    let claim = claim();
    let topics = terms(Some(plan), &claim.text, &claim.conditions);
    assert_eq!(topics.len(), 2);
    assert!(topics[0].1.contains("adult readers"));
    assert_ne!(topics[0].1, topics[1].1);
    assert!(topics.iter().all(|(_, q)| !q.contains('/')));
}

#[test]
fn same_title_on_independent_identifiers_does_not_hide_replication() {
    let mut result = CheckResult::unresolved();
    let old = [old_record(EvidenceLevel::Abstract, Some(SUPPORT))];
    result.queries.push(audit("neutral"));
    merge_rows(
        &mut result,
        vec![source("Reading scores", "778", Some(SUPPORT))],
        &["https://pubmed.ncbi.nlm.nih.gov/42/".into()],
    );
    apply_judgment(
        &mut result,
        Judgment {
            evidence: vec![quote(1, "supports", SUPPORT)],
        },
        &claim(),
        &old,
    );
    assert!(!result.sources[0].previously_seen);
    assert!(result.sources[0].new_evidence);
}

#[test]
fn configured_years_intersect_publication_conditions_only() {
    let settings = LiteratureSettings {
        from_year: Some(2020),
        to_year: Some(2024),
        ..Default::default()
    };
    let years = publication_scope(&settings, "published in 2022", "").unwrap();
    assert_eq!((years.from, years.to), (Some(2022), Some(2022)));
    assert!(eligible_date(years, Some(2022), None));
    assert!(!eligible_date(years, Some(2023), None) && !eligible_date(years, None, None));
    assert!(publication_scope(&settings, "", "published in 2009").is_err());
    let years = publication_scope(&settings, "", "participants enrolled in 2012").unwrap();
    assert_eq!((years.from, years.to), (Some(2020), Some(2024)));
    let min = chrono::NaiveDate::from_ymd_opt(2021, 2, 1);
    let limited = PublicationYears {
        from_date: min,
        ..years
    };
    assert!(eligible_date(limited, Some(2021), min));
    assert!(!eligible_date(limited, Some(2021), None));
}

#[test]
fn directional_quotes_retain_the_complete_sentence_including_negation_and_limits() {
    let material = "Among adult readers the method did not improve scores. Scores improved in children, but that difference was not statistically significant.";
    for piece in [
        "improve scores.",
        "Scores improved in children",
        "did not improve scores.",
    ] {
        assert!(!complete_quote(material, piece));
    }
    assert!(complete_quote(
        material,
        "Among adult readers the method did not improve scores."
    ));
    assert!(!complete_quote(
        "结果没有提高，差异不显著。",
        "差异不显著。"
    ));
    assert!(complete_quote(
        "其他研究。结果没有提高，差异不显著。",
        "结果没有提高，差异不显著。"
    ));
    let material = format!(
        "Opening without its ending{}missing start. Complete closing sentence.",
        pubmed::ABSTRACT_GAP
    );
    assert!(!complete_quote(&material, "missing start."));
    assert!(!complete_quote(&material, "Opening without its ending"));
    assert!(complete_quote(&material, "Complete closing sentence."));
}

#[test]
fn original_scope_carries_only_verified_nonprivate_source_specific_conditions() {
    use kagent_core::agent::research_loop::{ClaimQuote, ClaimRelation};
    let mut claim = claim();
    let add = |id, relation, condition: &str| ClaimQuote {
        source_id: id,
        relation,
        quote: String::new(),
        atom: String::new(),
        condition: condition.into(),
    };
    claim.evidence = vec![
        add(1, ClaimRelation::Supports, "adult readers"),
        add(2, ClaimRelation::Contradicts, "adolescents"),
        add(1, ClaimRelation::Supports, "unseen subgroup"),
        add(3, ClaimRelation::Supports, "title only"),
    ];
    let one = old_record(EvidenceLevel::Abstract, Some(SUPPORT));
    let two = SourceEvidence {
        id: 2,
        text: Some("Among adolescents, results varied.".into()),
        ..one.clone()
    };
    let metadata = SourceEvidence {
        id: 3,
        ..old_record(EvidenceLevel::Bibliography, Some("title only"))
    };
    let old = [one, two, metadata];
    let scopes = source_conditions(&claim, &old).unwrap();
    assert_eq!(
        scopes,
        vec![
            json!({"source_id":1,"relation":"supports","condition":"adult readers"}),
            json!({"source_id":2,"relation":"contradicts","condition":"adolescents"})
        ]
    );
    claim
        .evidence
        .push(add(1, ClaimRelation::Supports, "C:\\private"));
    let old = [old_record(
        EvidenceLevel::Abstract,
        Some("Original scope C:\\private"),
    )];
    assert!(source_conditions(&claim, &old).is_none());
}

#[test]
fn arxiv_versions_share_identity_and_keep_the_link_of_the_judged_abstract() {
    let make = |version, text| {
        checked(
            "Reading scores".into(),
            format!("https://arxiv.org/abs/2401.12345v{version}"),
            None,
            None,
            Some(text),
        )
    };
    let old = [old_record(EvidenceLevel::Abstract, Some(SUPPORT))];
    let previous = ["https://arxiv.org/abs/2401.12345v1".into()];
    let mut result = CheckResult::unresolved();
    result.queries.push(audit("neutral"));
    merge_rows(&mut result, vec![make(1, SUPPORT)], &previous);
    result.queries.push(audit("counterevidence"));
    merge_rows(&mut result, vec![make(2, SUPPORT)], &previous);
    apply_judgment(
        &mut result,
        Judgment {
            evidence: vec![quote(1, "supports", SUPPORT)],
        },
        &claim(),
        &old,
    );
    assert_eq!(result.sources.len(), 1);
    let source = &result.sources[0];
    assert!(source.previously_seen && !source.new_evidence);
    assert!(source.url.ends_with("v2"));
    assert_eq!(source.other_version_urls, previous);
    assert_eq!(source.query_indices, [1, 2]);
}

#[tokio::test]
async fn disabled_sources_and_private_claims_make_no_search_requests() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    for id in ["arxiv", "pubmed"] {
        ExtensionPreferences::set(&store, id, false).await.unwrap();
    }
    let mut claim = claim();
    for private in [false, true] {
        if private {
            claim.conditions = "read from E:\\private".into();
        }
        let result = run(
            &store,
            &claim,
            &[],
            &[],
            &models::ModelSelection::local(),
            CheckBudget {
                searches: 2,
                papers_per_search: 5,
                model_calls: 2,
            },
        )
        .await
        .unwrap();
        assert!(result.queries.is_empty() && result.sources.is_empty());
        assert_eq!(result.verdict, "unresolved");
        assert!(!result.summary.contains("private"));
    }
}

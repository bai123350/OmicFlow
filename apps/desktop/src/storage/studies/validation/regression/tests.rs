use super::*;

fn calls() -> Vec<FacetCall> {
    let mut calls: Vec<_> = (0..6)
        .map(|i| FacetCall {
            turn: 1,
            tool: if [0, 2, 4].contains(&i) {
                "crossref"
            } else {
                "openalex"
            }
            .into(),
            facet: i % 3 + 1,
            page: 1,
            failed: i == 0,
        })
        .collect();
    calls.push(FacetCall {
        turn: 2,
        failed: false,
        ..calls[0].clone()
    });
    calls
}

fn seed(c: &Connection) -> (i64, Change, i64) {
    let study = create(c, "A", 1, "study").unwrap();
    let scope = Scope::new(c, "A", study).unwrap();
    let trace = FacetTrace {
        lineage: uuid::Uuid::new_v4().to_string(),
        turns: 2,
        complete: true,
        calls: calls(),
    };
    let t=scope.save("literature",1,"query-id",json!({"question":"sensitive prompt","status":"succeeded","evidence":{"facet_trace":trace}})).unwrap();
    let r=scope.save("peer_review",1,"review-id",json!({"target":t.id,"target_sha256":t.digest,"reason":"private note","decision":"reject"})).unwrap();
    (
        study,
        Change {
            source: r.id,
            digest: r.digest,
            confirmed: true,
            revision: 0,
            spec: Some(Spec {
                expected: calls(),
                failed: false,
                split: Split::Holdout,
                role: "counter".into(),
                label: "failed index".into(),
                require: "保留反证".into(),
                avoid: String::new(),
            }),
        },
        t.id,
    )
}

#[test]
fn one_retry_in_round_two_detects_duplicates_early_calls_wrong_pages_and_gaps() {
    let c = crate::storage::test_connection();
    let (study, change, _) = seed(&c);
    save(&c, "A", 1, study, change).unwrap();
    let mut item = current(&c, "A", 1, Some(study)).unwrap().pop().unwrap();
    assert_eq!(item.report()["pass"], true);
    item.source.observed.push(calls()[6].clone());
    assert_eq!(item.report()["errors"][0]["kind"], "duplicate");
    item.source.observed.pop();
    item.source.observed[6].turn = 1;
    assert_eq!(item.report()["errors"][0]["kind"], "early");
    item.source.observed[6].turn = 2;
    item.source.observed[6].page = 2;
    assert_eq!(item.report()["errors"][0]["kind"], "wrong_page");
    item.source.observed.pop();
    assert_eq!(item.report()["errors"][0]["kind"], "missing");
    item.source.complete = false;
    assert!(item.report()["pass"].is_null());
    assert_eq!(item.report()["errors"], json!([]));
}

#[test]
fn scoped_cases_are_redacted_versioned_and_partitioned_by_run() {
    let c = crate::storage::test_connection();
    let (study, mut change, target) = seed(&c);
    let candidates = sources(&c, "A", 1, Some(study)).unwrap();
    assert_eq!(candidates.as_array().unwrap().len(), 2);
    assert!(!candidates.to_string().contains("private note"));
    assert!(!candidates.to_string().contains("sensitive prompt"));
    assert_eq!(sources(&c, "A", 2, Some(study)).unwrap(), json!([]));
    let source = change.source;
    let digest = change.digest.clone();
    let mut spec = change.spec.clone().unwrap();
    change.confirmed = false;
    assert!(save(&c, "A", 1, study, change).is_err());
    let edit = |revision, spec| Change {
        source,
        digest: digest.clone(),
        revision,
        spec,
        confirmed: true,
    };
    assert!(save(&c, "B", 1, study, edit(0, Some(spec.clone()))).is_err());
    spec.label = "email@example.org".into();
    assert!(save(&c, "A", 1, study, edit(0, Some(spec.clone()))).is_err());
    spec.label = "rechecked".into();
    save(&c, "A", 1, study, edit(0, Some(spec.clone()))).unwrap();
    assert!(save(&c, "A", 1, study, edit(0, Some(spec.clone()))).is_err());
    save(&c, "A", 1, study, edit(1, Some(spec.clone()))).unwrap();
    let latest = current(&c, "A", 1, Some(study)).unwrap();
    assert_eq!(latest.len(), 1);
    assert_eq!(latest[0].revision, 2);
    save(&c, "A", 1, study, edit(2, None)).unwrap();
    assert!(current(&c, "A", 1, Some(study)).unwrap().is_empty());
    spec.split = Split::Train;
    let sibling = Change {
        source: target,
        digest: candidates[1]["digest"].as_str().unwrap().into(),
        ..edit(0, Some(spec))
    };
    assert!(save(&c, "A", 1, study, sibling).is_err());
    c.execute(
        "UPDATE desktop_regression_cases SET body='{}' WHERE revision=3",
        [],
    )
    .unwrap();
    assert!(current(&c, "A", 1, Some(study)).is_err());
}

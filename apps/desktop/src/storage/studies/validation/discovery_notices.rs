use super::*;

#[test]
fn a_correction_to_one_joint_paper_does_not_invalidate_siblings_or_datasets() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(include_str!("../../sql/studies.sql"))
        .unwrap();
    let study = create(&c, "P", 1, "P").unwrap();
    let papers = json!([{"identifiers":["https://doi.org/10.1234/first"]},{"identifiers":["https://doi.org/10.1234/second"]}]);
    for origin in ["one", "two"] {
        append_to(
            &c,
            study,
            Observation {
                project: "P",
                session: 1,
                kind: "discovery",
                origin,
                title: "P",
                legacy: false,
            },
            json!({"papers":papers,"datasets":[{"title":"files"}]}),
        )
        .unwrap();
    }
    let notice = |id| {
        apply(
            &c,
            "P",
            1,
            study,
            Action::Notice {
                target: 1,
                source_id: Some(id),
                state: "corrected".into(),
                source: "publisher".into(),
                reason: "changed".into(),
            },
        )
    };
    assert!(notice(0).is_err());
    assert!(notice(3).is_err());
    notice(1).unwrap();
    for version in [1, 2] {
        let choices = [Some(1), Some(2), Some(0), None].map(|id| (study, version, id));
        assert_eq!(
            citable(&c, "P", &choices).unwrap(),
            [false, true, true, false]
        );
    }
}

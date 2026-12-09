use super::*;

#[test]
fn validates_workflow_graph_and_saves_custom_templates_atomically() {
    let mut conn = Connection::open_in_memory().unwrap();
    let mut template = find(&conn, "evidence-review").unwrap();
    let specialist_id = "custom-reviewer";
    let find_specialist = super::super::specialists::find;
    assert!(find_specialist(&conn, specialist_id).is_err());
    conn.execute(
        "INSERT INTO desktop_specialists(id,name,instructions) VALUES (?1, '复核员', '核对记录')",
        [specialist_id],
    )
    .unwrap();
    assert!(!uses_specialist(&conn, specialist_id).unwrap());
    assert!(save(&mut conn, template.clone(), None).is_err());
    assert!(delete(&mut conn, &template.id, None).is_err());
    template.builtin = false;
    template.id = "custom-review".into();
    template.steps.rotate_right(1);
    assert_eq!(template.layers().unwrap(), vec![vec![1, 2], vec![0]]);
    template.steps[0].specialist_id = Some(specialist_id.into());
    save(&mut conn, template.clone(), None).unwrap();
    assert!(workflow_exists(&conn, "custom-review").unwrap());
    assert!(uses_specialist(&conn, specialist_id).unwrap());
    for dep in ["missing-node", "review"] {
        let mut invalid = template.clone();
        invalid.steps[1].depends_on = vec![dep.into()];
        assert!(save(&mut conn, invalid, Some(&template)).is_err());
    }
    let mut duplicate = template.clone();
    duplicate.steps[1].id = duplicate.steps[0].id.clone();
    assert!(save(&mut conn, duplicate, Some(&template)).is_err());
    let mut invalid = template.clone();
    invalid.steps[0].specialist_id = Some("deleted-expert".into());
    assert!(save(&mut conn, invalid, Some(&template)).is_err());
    assert_eq!(
        find(&conn, &template.id).unwrap().steps[0].specialist_id,
        Some(specialist_id.into())
    );
    let mut edited = template.clone();
    edited.title = "更新名称".into();
    assert!(save(&mut conn, edited.clone(), None).is_err());
    save(&mut conn, edited.clone(), Some(&template)).unwrap();
    assert!(delete(&mut conn, &template.id, Some(&template)).is_err());
    assert!(save(&mut conn, template.clone(), Some(&template)).is_err());
    delete(&mut conn, &edited.id, Some(&edited)).unwrap();
    assert!(save(&mut conn, template.clone(), Some(&edited)).is_err());
    assert!(!workflow_exists(&conn, "custom-review").unwrap());
    assert!(!uses_specialist(&conn, specialist_id).unwrap());
}

#[test]
fn bundled_workflow_catalogue_contains_valid_advanced_and_legacy_graphs() {
    let conn = Connection::open_in_memory().unwrap();
    let catalogue = builtins();
    let ids: Vec<_> = catalogue.iter().map(|item| item.id.as_str()).collect();
    let advanced: [(&str, &[usize]); 4] = [
        ("literature-evidence-synthesis", &[2, 2, 1, 1]),
        ("research-design-roundtable", &[1, 2, 2, 1]),
        ("computational-method-comparison", &[1, 2, 2, 1]),
        ("experiment-reproducibility-review", &[2, 2, 1, 1]),
    ];
    assert_eq!(ids.first(), Some(&advanced[0].0));
    assert_eq!(ids.iter().collect::<BTreeSet<_>>().len(), ids.len());
    for (id, expected_stages) in advanced {
        let template = find(&conn, id).unwrap();
        assert!(template.builtin && !template.description.trim().is_empty());
        let layers = template.layers().unwrap();
        assert_eq!(
            layers.iter().map(Vec::len).collect::<Vec<_>>(),
            expected_stages,
            "{id}"
        );
        let mut ready = BTreeSet::new();
        let mut uses_parent = BTreeMap::<&str, usize>::new();
        for stage in layers {
            for &index in &stage {
                for dependency in &template.steps[index].depends_on {
                    assert!(
                        ready.contains(dependency.as_str()),
                        "{id}: {dependency} must run in an earlier stage"
                    );
                    *uses_parent.entry(dependency.as_str()).or_default() += 1;
                }
            }
            ready.extend(
                stage
                    .into_iter()
                    .map(|index| template.steps[index].id.as_str()),
            );
        }
        assert_eq!(ready.len(), template.steps.len());
        assert!(uses_parent.values().any(|&uses| uses > 1));
        assert!(template.steps.iter().any(|step| step.depends_on.len() > 1));
    }
    for (id, steps) in [("evidence-review", 3), ("methods-review", 2)] {
        let legacy = find(&conn, id).unwrap();
        assert!(legacy.builtin);
        assert_eq!(
            legacy.layers().unwrap().into_iter().flatten().count(),
            steps
        );
    }
    for template in catalogue {
        for id in template
            .steps
            .iter()
            .filter_map(|step| step.specialist_id.as_deref())
        {
            let specialist = super::super::specialists::find(&conn, id)
                .unwrap_or_else(|error| panic!("{}: {id}: {error}", template.id));
            assert!(specialist.builtin && !specialist.instructions.is_empty());
        }
    }
}

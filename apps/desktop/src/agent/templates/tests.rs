use super::*;

#[test]
fn validates_graph_and_saves_custom_templates_atomically() {
    let mut conn = Connection::open_in_memory().unwrap();
    let mut template = builtins().remove(0);
    assert!(save(&mut conn, template.clone(), None).is_err());
    assert!(delete(&mut conn, &template.id, None).is_err());
    template.builtin = false;
    template.id = "custom-review".into();
    template.steps.rotate_right(1);
    assert_eq!(template.layers().unwrap(), vec![vec![1, 2], vec![0]]);
    template.steps[0].specialist_id = Some("research-editor".into());
    save(&mut conn, template.clone(), None).unwrap();
    assert!(workflow_exists(&conn, "custom-review").unwrap());
    assert!(uses_specialist(&conn, "research-editor").unwrap());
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
        Some("research-editor".into())
    );
    let mut edited = template.clone();
    edited.title = "更新名称".into();
    assert!(save(&mut conn, edited.clone(), None).is_err());
    save(&mut conn, edited.clone(), Some(&template)).unwrap();
    assert!(delete(&mut conn, &template.id, Some(&template)).is_err());
    assert!(save(&mut conn, template.clone(), Some(&template)).is_err());
    delete(&mut conn, &edited.id, Some(&edited)).unwrap();
    assert!(save(&mut conn, template.clone(), Some(&edited)).is_err());
    assert!(!uses_specialist(&conn, "research-editor").unwrap());
}

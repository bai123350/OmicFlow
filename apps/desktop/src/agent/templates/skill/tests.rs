use super::*;

fn seed(c: &mut Connection) -> Source {
    let mut template = super::super::find(c, "methods-review").unwrap();
    template.steps.reverse();
    let expert = crate::agent::specialists::find(c, "methods-reviewer").unwrap();
    let source = Source::capture(
        &template,
        &BTreeMap::from([(expert.id.clone(), expert)]),
        "00000000-0000-4000-8000-000000000046",
    )
    .unwrap();
    let tx = c.transaction().unwrap();
    source.record(&tx, "A", 1).unwrap();
    tx.commit().unwrap();
    source
}

#[test]
fn exact_preview_is_required_for_a_single_project_and_is_consumed_on_install() {
    let mut c = crate::storage::test_connection();
    let mut source = seed(&mut c);
    assert_eq!(run(&mut c, "B", 1, Request::List).unwrap(), json!([]));
    assert!(run(&mut c, "A", 2, Request::List).is_err());
    let rows = run(&mut c, "A", 1, Request::List).unwrap();
    let id = rows[0]["id"].as_i64().unwrap();
    assert_eq!(rows[0]["receipt"], source.receipt);
    let approve = |revision, digest: &str| Request::Approve {
        id,
        revision,
        digest: digest.into(),
    };
    assert!(run(&mut c, "A", 1, approve(0, "")).is_err());
    assert!(run(&mut c, "B", 1, Request::Open { id }).is_err());
    let draft = run(&mut c, "A", 1, Request::Open { id }).unwrap()["draft"].clone();
    let procedure = draft["procedure"].as_str().unwrap();
    assert!(procedure.find("梳理方法").unwrap() < procedure.find("复核清单").unwrap());
    assert!(procedure.contains("研究方法审读"));
    let first = run(
        &mut c,
        "A",
        1,
        Request::Preview {
            id,
            revision: 0,
            draft: serde_json::from_value(draft).unwrap(),
        },
    )
    .unwrap();
    assert!(first["markdown"]
        .as_str()
        .unwrap()
        .contains(&source.receipt));
    assert!(first["markdown"].as_str().unwrap().contains("失败案例"));
    source.draft.inputs = "只处理带页码的证据。".into();
    let current = run(
        &mut c,
        "A",
        1,
        Request::Preview {
            id,
            revision: 1,
            draft: source.draft,
        },
    )
    .unwrap();
    let digest = current["digest"].as_str().unwrap();
    assert_ne!(first["digest"], digest);
    assert!(run(
        &mut c,
        "A",
        1,
        approve(1, first["digest"].as_str().unwrap())
    )
    .is_err());
    assert!(run(
        &mut c,
        "A",
        1,
        approve(2, first["digest"].as_str().unwrap())
    )
    .is_err());
    assert!(run(&mut c, "B", 1, approve(2, digest)).is_err());
    assert!(run(&mut c, "A", 2, approve(2, digest)).is_err());
    let count = |c: &Connection| {
        c.query_row("SELECT count(*) FROM project_skill_copies", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
    };
    assert_eq!(count(&c), 0);
    run(&mut c, "A", 1, approve(2, digest)).unwrap();
    assert!(run(&mut c, "A", 1, approve(2, digest)).is_err());
    clear(&c, 1).unwrap();
    assert!(run(&mut c, "A", 1, Request::Open { id }).is_err());
    assert_eq!(count(&c), 1);
    let body: String = c
        .query_row(
            "SELECT c.body FROM project_skill_copies c JOIN skill_project_overrides o
      USING(project,package) WHERE c.project='A' AND o.enabled=1 AND c.digest=?1",
            [digest],
            |r| r.get(0),
        )
        .unwrap();
    assert!(body.contains("只处理带页码的证据。"));
    assert_eq!(
        c.query_row("SELECT count(*) FROM skill_packages", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn drafts_reject_self_approval_and_invalid_content() {
    let mut c = crate::storage::test_connection();
    let mut source = seed(&mut c);
    let mut request =
        json!({"op":"preview","id":1,"revision":0,"draft":source.draft,"approved":true});
    assert!(serde_json::from_value::<Request>(request.clone()).is_err());
    request.as_object_mut().unwrap().remove("approved");
    request["draft"]["permissions"] = json!(["shell"]);
    assert!(serde_json::from_value::<Request>(request).is_err());
    source.draft.failures.clear();
    assert!(run(
        &mut c,
        "A",
        1,
        Request::Preview {
            id: 1,
            revision: 0,
            draft: source.draft
        }
    )
    .is_err());
    let mut oversized = seed(&mut c).draft;
    oversized.procedure = "任".repeat(3000);
    assert!(run(
        &mut c,
        "A",
        1,
        Request::Preview {
            id: 1,
            revision: 0,
            draft: oversized
        }
    )
    .is_err());
}

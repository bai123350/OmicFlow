use super::*;

fn case(c: &Connection, study: i64, split: &str, role: &str, rule: &str, avoid: &str) {
    use crate::storage::studies::regression;
    use sha2::{Digest, Sha256};
    let origin = uuid::Uuid::new_v4().to_string();
    let body = json!({"status":"failed","question":"never copy this raw prompt"}).to_string();
    let digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(study, "A", 1, "literature", &origin, &body)).unwrap())
    );
    c.execute("INSERT INTO desktop_study_versions(project,study,session,kind,origin,digest,body) VALUES('A',?1,1,'literature',?2,?3,?4)",
        params![study,origin,digest,body]).unwrap();
    let change = json!({"source":c.last_insert_rowid(),"digest":digest,"revision":0,"confirmed":true,
        "spec":{"label":role,"split":split,"require":rule,"avoid":avoid,"role":role,"expected":[],"failed":false}});
    regression::save(c, "A", 1, study, serde_json::from_value(change).unwrap()).unwrap();
}

#[test]
fn answer_checks_are_independent_of_instructions_bound_to_case_versions_and_required_for_approval()
{
    let mut c = crate::storage::test_connection();
    let mut source = seed(&mut c);
    let (study, _) = crate::storage::studies::screening::fixture(&c);
    case(&c, study, "train", "support", "训练要求", "");
    case(&c, study, "holdout", "condition", "适用年龄", "");
    case(&c, study, "holdout", "support", "原文页码", "");
    case(&c, study, "holdout", "counter", "反向证据", "没有反例");
    case(&c, study, "holdout", "support", "局限", "");
    source
        .draft
        .procedure
        .push_str("反向证据和适用年龄、原文页码。");
    let opened = run(&mut c, "A", 1, Request::Open { id: 1 }).unwrap();
    let preview = run(
        &mut c,
        "A",
        1,
        Request::Preview {
            id: 1,
            revision: 0,
            draft: source.draft,
            dataset: Some(opened["dataset"]["key"].as_str().unwrap().into()),
        },
    )
    .unwrap();
    let cmp = &preview["comparison"];
    assert_eq!(cmp["report"]["regressions"], 0);
    let mut pairs = vec![];
    for check in cmp["report"]["checks"].as_array().unwrap() {
        if check["require"] == "局限" {
            continue;
        }
        let counter = check["role"] == "counter";
        pairs.push(json!({"hash":check["hash"],"revision":check["revision"],
            "baseline":if counter{"该研究呈现反向证据"}else{"尚无具体信息"},
            "candidate":if counter{"没有反例"}else{"列出原文页码和适用年龄"}}));
    }
    let submission = json!({"dataset":opened["dataset"]["key"],"baseline_digest":cmp["baseline_digest"],
        "baseline_run":"run-a","candidate_run":"run-b","confirmed":true,"pairs":pairs});
    let digest = preview["digest"].as_str().unwrap();
    let observe = |s| Request::Answers {
        id: 1,
        revision: 1,
        digest: digest.into(),
        submission: serde_json::from_value(s).unwrap(),
    };
    for (path, value) in [
        ("/baseline_run", json!("RUN-B")),
        ("/confirmed", json!(false)),
        ("/baseline_digest", json!("old")),
        ("/pairs/0/revision", json!(2)),
        ("/pairs/0/hash", json!("other")),
        ("/pairs/0/baseline", json!("private@example.org")),
        ("/pairs/0/candidate", json!("")),
        ("/pairs/1", pairs[0].clone()),
    ] {
        let mut invalid = submission.clone();
        *invalid.pointer_mut(path).unwrap() = value;
        assert!(
            run(&mut c, "A", 1, observe(invalid)).is_err(),
            "accepted {path}"
        );
    }
    let answer = run(&mut c, "A", 1, observe(submission.clone())).unwrap();
    let r = &answer["report"];
    assert_eq!(r["before"], 1);
    assert_eq!(r["after"], 2);
    assert_eq!(r["count"], 3);
    assert_eq!(r["total"], 4);
    assert_eq!(r["regressions"], 1);
    assert_eq!(r["checks"][0]["role"], "counter");
    assert_eq!(r["checks"][0]["after"]["prohibited"], true);
    let stored: String = c
        .query_row("SELECT body FROM workflow_skill_answers", [], |r| r.get(0))
        .unwrap();
    assert!(!stored.contains("该研究呈现"));
    assert!(run(&mut c, "A", 1, observe(submission)).is_err());
    let approve = |answer_hash| Request::Approve {
        id: 1,
        revision: 1,
        digest: digest.into(),
        answer_hash,
    };
    assert!(run(&mut c, "A", 1, approve(None)).is_err());
    assert!(run(&mut c, "A", 1, approve(Some("old".into()))).is_err());
    run(
        &mut c,
        "A",
        1,
        approve(Some(answer["hash"].as_str().unwrap().into())),
    )
    .unwrap();
    let history = run(&mut c, "A", 1, Request::Open { id: 1 }).unwrap();
    assert_eq!(history["history"][0]["answers"]["regressions"], 1);
}

#[test]
fn candidate_only_uses_training_rules_and_reports_counterevidence_regression_even_when_total_improves(
) {
    let mut c = crate::storage::test_connection();
    seed(&mut c);
    let (study, _) = crate::storage::studies::screening::fixture(&c);
    case(
        &c,
        study,
        "train",
        "support",
        "分别保留原文页码与版本号",
        "",
    );
    case(&c, study, "holdout", "support", "原文页码", "");
    case(&c, study, "holdout", "condition", "版本号", "");
    case(
        &c,
        study,
        "holdout",
        "counter",
        "来源互相矛盾",
        "隐去反向结果",
    );
    let opened = run(&mut c, "A", 1, Request::Open { id: 1 }).unwrap();
    assert_eq!(opened["dataset"]["training"], 1);
    assert_eq!(opened["dataset"]["holdout"], 3);
    let dataset = opened["dataset"]["key"].as_str().unwrap().to_string();
    let proposed = run(
        &mut c,
        "A",
        1,
        Request::Suggest {
            id: 1,
            revision: 0,
            draft: serde_json::from_value(opened["draft"].clone()).unwrap(),
            dataset: dataset.clone(),
        },
    )
    .unwrap();
    assert_eq!(proposed["applied"].as_array().unwrap().len(), 1);
    assert!(!proposed.to_string().contains("隐去反向结果"));
    assert!(!proposed.to_string().contains("never copy"));
    let mut candidate: Draft = serde_json::from_value(proposed["draft"].clone()).unwrap();
    candidate.failures = candidate.failures.replace("来源互相矛盾", "资料不全");
    let preview = run(
        &mut c,
        "A",
        1,
        Request::Preview {
            id: 1,
            revision: 0,
            draft: candidate,
            dataset: Some(dataset),
        },
    )
    .unwrap();
    let report = &preview["comparison"]["report"];
    assert_eq!(report["model_execution"], "not_run");
    assert_eq!(report["instruction_checks"], "completed");
    assert_eq!(report["before"], 1);
    assert_eq!(report["after"], 2);
    assert_eq!(report["regressions"], 1);
    let lost = &report["checks"][0];
    assert!(lost["historical_replay"].is_null());
    assert_eq!(lost["role"], "counter");
    assert_eq!(lost["regression"], true);
    assert_eq!(lost["after"]["missing"], true);
    let reopened = run(&mut c, "A", 1, Request::Open { id: 1 }).unwrap();
    assert_eq!(reopened["history"][0]["approved"], false);
    case(&c, study, "holdout", "condition", "", "未读全文");
    let approve = Request::Approve {
        answer_hash: None,
        id: 1,
        revision: 1,
        digest: preview["digest"].as_str().unwrap().into(),
    };
    assert!(run(&mut c, "A", 1, approve)
        .unwrap_err()
        .contains("评估样例"));
    let reopened = run(&mut c, "A", 1, Request::Open { id: 1 }).unwrap();
    let next = run(
        &mut c,
        "A",
        1,
        Request::Preview {
            id: 1,
            revision: 1,
            draft: serde_json::from_value(reopened["draft"].clone()).unwrap(),
            dataset: Some(reopened["dataset"]["key"].as_str().unwrap().into()),
        },
    )
    .unwrap();
    assert_eq!(next["comparison"]["report"]["baseline_revision"], 0);
    assert_eq!(next["comparison"]["report"]["regressions"], 1);
    run(
        &mut c,
        "A",
        1,
        Request::Approve {
            answer_hash: None,
            id: 1,
            revision: 2,
            digest: next["digest"].as_str().unwrap().into(),
        },
    )
    .unwrap();
}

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
        answer_hash: None,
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
            dataset: None,
            draft: serde_json::from_value(draft).unwrap(),
        },
    )
    .unwrap();
    assert!(first["markdown"]
        .as_str()
        .unwrap()
        .contains(&source.receipt));
    assert!(first["markdown"].as_str().unwrap().contains("失败案例"));
    assert_eq!(
        first["comparison"]["report"]["instruction_checks"],
        "not_run"
    );
    source.draft.inputs = "只处理带页码的证据。".into();
    let current = run(
        &mut c,
        "A",
        1,
        Request::Preview {
            id,
            revision: 1,
            dataset: None,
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
            dataset: None,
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
            dataset: None,
            draft: oversized
        }
    )
    .is_err());
}

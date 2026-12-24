use super::super::tests::{draft, example, finish};
use super::*;

#[test]
fn loss_of_route_or_evidence_blocks_automatic_expansion() {
    let (c, g) = pair();
    let mut t = Tree::new(2).unwrap();
    t.save(&c, &g).unwrap();
    let d = due(&c).unwrap().pop().unwrap();
    advance(&c, &d, |_| Err("offline".into())).unwrap();
    assert_eq!(load(&c, &g).unwrap().unwrap().state, "paused");
    assert!(due(&c).unwrap().is_empty());
    t.save(&c, &g).unwrap();
    finish(&c, &g.ids[0], "succeeded", 9.);
    finish(&c, &g.ids[1], "succeeded", 3.);
    c.execute(
        "UPDATE desktop_study_versions SET body='{}' WHERE origin=?1",
        [&g.ids[0]],
    )
    .unwrap();
    advance(&c, &d, |_| Ok(g.base.helper.clone())).unwrap();
    let stopped = load(&c, &g).unwrap().unwrap();
    assert_eq!(stopped.state, "review");
    assert!(stopped.nodes.is_empty());
}

#[test]
fn decimal_boundary_is_a_tie() {
    let (c, mut g) = pair();
    g.plan.threshold = 0.1;
    g.base.receipt.as_mut().unwrap()["metrics"]["score"] = json!(-1.3);
    finish(&c, &g.ids[0], "succeeded", -1.2);
    finish(&c, &g.ids[1], "succeeded", -1.6);
    assert_eq!(Tree::new(1).unwrap().step(&c, &g).unwrap(), "no_gain");
}
fn pair() -> (Connection, Group) {
    let (c, r) = example();
    let p = draft(&c, &r);
    let submit = |approval| {
        execute(
            &c,
            "A",
            1,
            Request::Compare {
                plan: Box::new(p.clone()),
                approval,
            },
            Some(&r.helper),
        )
    };
    let token = submit(None).unwrap()["preview"]["approval"]
        .as_str()
        .unwrap()
        .to_owned();
    submit(Some(token)).unwrap();
    let group = Group::load(&c, "A", 1, p.study, &p.id).unwrap();
    ensure(&c).unwrap();
    (c, group)
}

#[test]
fn only_improved_terminal_results_authorize_one_unseen_neighbor() {
    let (c, g) = pair();
    let mut t = Tree::new(2).unwrap();
    assert_eq!(t.step(&c, &g).unwrap(), "waiting");
    finish(&c, &g.ids[0], "failed", 100.);
    finish(&c, &g.ids[1], "succeeded", 6.);
    assert_eq!(t.step(&c, &g).unwrap(), "waiting");
    assert_eq!(t.nodes[0].parent, g.ids[1]);
    assert_eq!(t.nodes[0].params["window"], "4");
    t.save(&c, &g).unwrap();
    let mut t = load(&c, &g).unwrap().unwrap();
    t.step(&c, &g).unwrap();
    assert_eq!(t.nodes.len(), 1);
    finish(&c, &t.nodes[0].id, "succeeded", 7.);
    t.step(&c, &g).unwrap();
    assert_eq!(t.nodes[1].parent, t.nodes[0].id);
    assert_eq!(t.nodes[1].params["window"], "5");
    finish(&c, &t.nodes[1].id, "succeeded", 6.);
    assert_eq!(t.step(&c, &g).unwrap(), "budget");
    assert_eq!(t.nodes.len(), 2);
}

#[test]
fn ties_and_failures_do_not_authorize_extra_jobs() {
    let (c, g) = pair();
    assert!(Tree::new(0).is_err() && Tree::new(13).is_err());
    let mut t = Tree::new(2).unwrap();
    finish(&c, &g.ids[0], "succeeded", 5.25);
    finish(&c, &g.ids[1], "timed_out", 99.);
    assert_eq!(t.step(&c, &g).unwrap(), "no_gain");
    assert!(t.nodes.is_empty());
}

#[test]
fn pause_is_durable_and_stale_requests_cannot_resume() {
    let (c, g) = pair();
    let rev = view(&c, &g).unwrap()["revision"]
        .as_str()
        .unwrap()
        .to_owned();
    change(&c, &g, &rev, Action::Enable { limit: 2 }).unwrap();
    let next = view(&c, &g).unwrap()["revision"]
        .as_str()
        .unwrap()
        .to_owned();
    change(&c, &g, &next, Action::Pause).unwrap();
    assert!(change(&c, &g, &next, Action::Resume).is_err());
    finish(&c, &g.ids[0], "succeeded", 8.);
    finish(&c, &g.ids[1], "succeeded", 6.);
    let mut t = load(&c, &g).unwrap().unwrap();
    assert_eq!(t.step(&c, &g).unwrap(), "paused");
    assert_eq!(t.nodes.len(), 0);
    c.execute("UPDATE desktop_experiment_trees SET body='{}'", [])
        .unwrap();
    assert!(load(&c, &g).is_err());
}

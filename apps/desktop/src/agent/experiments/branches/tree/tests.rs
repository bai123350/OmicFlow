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
fn decimal_boundaries_cannot_spend_the_expansion_budget() {
    for (base, edge, minimize) in [(-1.3, -1.2, false), (0.8, 0.7, true), (-0.8, -0.7, false)] {
        let (c, mut g) = pair();
        g.plan.threshold = 0.1;
        g.plan.minimize = minimize;
        g.base.receipt.as_mut().unwrap()["metrics"]["score"] = json!(base);
        finish(&c, &g.ids[0], "succeeded", edge);
        finish(&c, &g.ids[1], "succeeded", base);
        assert_eq!(
            g.results(&c).unwrap()[0]["verdict"],
            "within",
            "base {base}"
        );
        let mut tree = Tree::new(1).unwrap();
        assert_eq!(tree.step(&c, &g).unwrap(), "no_gain");
        assert!(tree.nodes.is_empty());
        let queued: i64 = c
            .query_row(
                "SELECT count(*) FROM desktop_experiment_dispatch",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(queued, 0);
    }
}

#[test]
fn strict_improvements_can_still_authorize_a_neighbor() {
    for (base, value, threshold, minimize) in [
        (0.8, 0.69999, 0.1, true),
        (1., 1. + f64::EPSILON, 0., false),
    ] {
        let (c, mut g) = pair();
        g.plan.threshold = threshold;
        g.plan.minimize = minimize;
        g.base.receipt.as_mut().unwrap()["metrics"]["score"] = json!(base);
        finish(&c, &g.ids[0], "succeeded", value);
        finish(&c, &g.ids[1], "succeeded", base);
        assert_eq!(g.results(&c).unwrap()[0]["verdict"], "better");
        let mut tree = Tree::new(1).unwrap();
        assert_eq!(tree.step(&c, &g).unwrap(), "waiting");
        assert_eq!(tree.nodes.len(), 1);
        assert_eq!(tree.nodes[0].parent, g.ids[0]);
    }
}

#[test]
fn previous_edge_verdict_is_readable_but_cannot_authorize_more_work() {
    let (c, mut g) = pair();
    g.plan.threshold = 0.1;
    g.plan.minimize = true;
    g.base.receipt.as_mut().unwrap()["metrics"]["score"] = json!(0.8);
    finish(&c, &g.ids[0], "succeeded", 0.7);
    finish(&c, &g.ids[1], "succeeded", 0.5);
    let mut tree = Tree::new(2).unwrap();
    tree.step(&c, &g).unwrap();
    let mut prior = g.results(&c).unwrap();
    prior[0]["verdict"] = json!("better");
    tree.nodes[0].evidence = digest(&prior);
    finish(&c, &tree.nodes[0].id, "succeeded", 0.4);
    tree.save(&c, &g).unwrap();
    let saved = view(&c, &g).unwrap();
    assert_eq!(saved["tree"]["state"], "review");
    assert_eq!(saved["results"][0]["verdict"], "within");
    assert_eq!(tree.step(&c, &g).unwrap(), "review");
    assert_eq!(tree.nodes.len(), 1);
    // Even a change with the same legacy verdict must still fail the digest.
    finish(&c, &g.ids[1], "succeeded", 0.51);
    assert!(view(&c, &g).is_err());
}

#[test]
fn overflowing_difference_cannot_authorize_a_neighbor() {
    let (c, mut g) = pair();
    g.base.receipt.as_mut().unwrap()["metrics"]["score"] = json!(-1.0e308);
    finish(&c, &g.ids[0], "succeeded", 1.0e308);
    finish(&c, &g.ids[1], "failed", 0.);
    let mut tree = Tree::new(1).unwrap();
    assert_eq!(tree.step(&c, &g).unwrap(), "review");
    assert!(tree.nodes.is_empty());
}

fn pair() -> (Connection, Group) {
    pair_with(false)
}

fn pair_with(locked: bool) -> (Connection, Group) {
    let (c, r) = example();
    let mut p = draft(&c, &r);
    if locked {
        timed(&c, &r.run_id, 80., Some(15.));
        p.limits = serde_json::from_value(json!([{"metric":"latency","max":10.}])).unwrap();
    }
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
    if locked {
        let mut altered = p.clone();
        altered.limits.clear();
        assert!(execute(
            &c,
            "A",
            1,
            Request::Compare {
                plan: Box::new(altered),
                approval: Some(token.clone())
            },
            Some(&r.helper)
        )
        .is_err());
    }
    submit(Some(token)).unwrap();
    let group = Group::load(&c, "A", 1, p.study, &p.id).unwrap();
    ensure(&c).unwrap();
    (c, group)
}

fn timed(c: &Connection, id: &str, score: f64, latency: Option<f64>) {
    finish(c, id, "succeeded", score);
    if let Some(time) = latency {
        c.execute("UPDATE desktop_experiment_runs SET receipt=json_set(receipt,'$.metrics.latency',?1) WHERE run_id=?2",params![time,id]).unwrap();
    }
}

#[test]
fn locked_limits_are_part_of_approval_and_every_tree_decision() {
    let (c, g) = pair_with(true);
    timed(&c, &g.ids[0], 92., Some(30.));
    timed(&c, &g.ids[1], 90., Some(5.));
    let mut t = Tree::new(2).unwrap();
    assert_eq!(t.step(&c, &g).unwrap(), "waiting");
    assert_eq!(t.nodes[0].parent, g.ids[1]);
    t.save(&c, &g).unwrap();
    let mut t = load(&c, &g).unwrap().unwrap();
    timed(&c, &t.nodes[0].id, 95., None);
    let result = view(&c, &g).unwrap();
    assert_eq!(result["results"][0]["score"], 92.);
    assert_eq!(result["results"][0]["violations"][0]["metric"], "latency");
    assert_eq!(result["results"][1]["violations"], json!([]));
    assert_eq!(result["results"][2]["violations"][0]["max"], 10.);
    assert_eq!(t.step(&c, &g).unwrap(), "waiting");
    assert_eq!(t.nodes[1].parent, g.ids[1]);
}

#[test]
fn missing_and_infeasible_metrics_stop_the_tree_but_the_bound_is_inclusive() {
    let (c, g) = pair_with(true);
    timed(&c, &g.ids[0], 92., Some(10.01));
    timed(&c, &g.ids[1], 90., None);
    let mut t = Tree::new(1).unwrap();
    assert_eq!(t.step(&c, &g).unwrap(), "constraints");
    assert!(t.nodes.is_empty());
    timed(&c, &g.ids[1], 90., Some(10.));
    assert_eq!(t.step(&c, &g).unwrap(), "waiting");
    assert_eq!(t.nodes[0].parent, g.ids[1]);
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
    let selected = |id: &str| {
        c.query_row(
            "SELECT count(*) FROM desktop_score_events WHERE kind='selected' AND run_id=?1",
            [id],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(selected(&g.base.run_id), 1);
    assert_eq!(selected(&g.ids[0]), 1);
    assert_eq!(selected(&g.ids[1]), 0);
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

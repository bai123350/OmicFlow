use super::*;

fn same_page(a: &FacetCall, b: &FacetCall) -> bool {
    a.tool == b.tool && a.facet == b.facet && a.page == b.page
}

pub(super) fn report(case: &Case) -> Value {
    let source = &case.source;
    let expected = &case.spec.expected;
    let actual = &source.observed;
    let mut errors = Vec::new();
    if source.complete {
        // Match each approved occurrence at most once. Extra retries and
        // retries in a different round are separate errors.
        let mut used = vec![false; expected.len()];
        let mut last = None;
        for (index, call) in actual.iter().enumerate() {
            let mut find = expected
                .iter()
                .enumerate()
                .filter(|(i, e)| !used[*i] && same_page(call, e));
            let exact = find.clone().find(|(_, e)| e.turn == call.turn);
            let issue = if let Some((i, e)) = exact.or_else(|| find.next()) {
                used[i] = true;
                let order = last.is_some_and(|p| p > i);
                last = Some(i);
                if e.turn > call.turn {
                    "early"
                } else if e.turn < call.turn {
                    "late"
                } else if e.failed != call.failed {
                    "status"
                } else if order {
                    "order"
                } else {
                    continue;
                }
            } else if expected.iter().any(|e| same_page(call, e)) {
                "duplicate"
            } else if expected
                .iter()
                .any(|e| e.turn == call.turn && e.tool == call.tool && e.facet == call.facet)
            {
                "wrong_page"
            } else {
                "extra"
            };
            errors.push(json!({"kind":issue,"index":index+1,"call":call}));
        }
        for (i, e) in expected.iter().enumerate().filter(|(i, _)| !used[*i]) {
            errors.push(json!({"kind":"missing","index":i+1,"call":e}));
        }
        if source.failed != case.spec.failed {
            errors.push(json!({"kind":"result"}));
        }
    }
    json!({"source":source.id,"label":case.spec.label,"revision":case.revision,"hash":case.hash,
        "pass":source.complete.then_some(errors.is_empty()),"errors":errors,
        "expected":expected.len(),"actual":actual.len(),"expected_failed":case.spec.failed,"actual_failed":source.failed})
}

//! Two local signatures are an attribution aid, not authentication.
//! A single submitted ballot never leaves storage in a screening response.
use super::*;

pub(super) type Panel = std::collections::BTreeMap<String, Vec<Vote>>;

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Seat {
    First,
    Second,
    Arbiter,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Ballot {
    id: String,
    pin: String,
    seat: Seat,
    reviewer: String,
    reason: String,
    decision: Decision,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Vote {
    #[serde(flatten)]
    ballot: Ballot,
    submitted: String,
}

fn disagreed(votes: &[Vote]) -> bool {
    votes.len() == 2 && votes[0].ballot.decision != votes[1].ballot.decision
}

pub(super) fn decorate(cycle: &Round, rows: &mut [Row]) {
    let Some(panel) = &cycle.panel else {
        return;
    };
    for r in rows {
        let votes = panel
            .get(&r.paper.id)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let pin = identity::pin(r);
        let stale = r.blocked || votes.iter().any(|v| v.ballot.pin != pin);
        let state = if stale {
            "stale"
        } else if votes.len() < 2 {
            "waiting"
        } else if disagreed(votes) {
            "dispute"
        } else {
            "final"
        };
        if state != "final" {
            r.decision = Decision::Pending;
        }
        let visible = if votes.len() >= 2 { votes } else { &[] };
        r.review = Some(json!({"state":state,"pin":pin,"votes":visible,
            "submitted":votes.iter().map(|v|&v.ballot.seat).collect::<Vec<_>>() }));
    }
}

fn name(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

pub(super) fn submit(
    c: &Connection,
    p: &str,
    cycle: &mut Round,
    revision: i64,
    mut ballot: Ballot,
) -> Result<(), String> {
    let paper = rows(c, p, cycle)?
        .into_iter()
        .find(|r| r.paper.id == ballot.id && !r.blocked)
        .ok_or("来源不可用，请核对课题和轮次。")?;
    ballot.reviewer = ballot.reviewer.trim().into();
    ballot.reason = ballot.reason.trim().into();
    if ballot.reviewer.is_empty()
        || ballot.reviewer.chars().count() > 80
        || ballot.reviewer.chars().any(char::is_control)
        || ballot.reason.is_empty()
        || ballot.reason.chars().count() > 1000
        || ballot.reason.contains('\0')
        || !matches!(ballot.decision, Decision::Include | Decision::Exclude)
        || secret(&json!(ballot), &CredentialSnapshot::read())
    {
        return Err(
            "请选择纳入或排除，填写署名（限 80 字）和依据（限 1000 字），不得含凭据。".into(),
        );
    }
    let panel = cycle.panel.as_mut().ok_or("本轮未开启独立筛选。")?;
    let votes = panel.entry(ballot.id.clone()).or_default();
    if identity::pin(&paper) != ballot.pin || votes.iter().any(|v| v.ballot.pin != ballot.pin) {
        return Err("来源版本或状态已变化，请另建一轮。".into());
    }
    if votes
        .iter()
        .any(|v| v.ballot.seat == ballot.seat || name(&v.ballot.reviewer) == name(&ballot.reviewer))
    {
        return Err("同一文献的每个席位只能提交一次，署名不得重复。".into());
    }
    let arbiter = ballot.seat == Seat::Arbiter;
    if arbiter != disagreed(votes) || votes.len() >= 3 {
        return Err("仅两份初筛决定不一致时才可裁决。".into());
    }
    let decision = ballot.decision;
    let id = ballot.id.clone();
    votes.push(Vote {
        ballot,
        submitted: chrono::Utc::now().to_rfc3339(),
    });
    if votes.len() >= 2 && !disagreed(votes) {
        let reason = if arbiter {
            "第三人裁决，依据见独立筛选记录。"
        } else {
            "两份初筛决定一致，依据见独立筛选记录。"
        };
        cycle.decide(c, p, revision, vec![id], decision, reason)?;
    }
    Ok(())
}

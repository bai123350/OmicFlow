//! A link follow-up remains local. It is never used as a model-generated
//! bibliography and cannot fall back to a previous study or delivery.
use super::*;
use crate::storage::{
    chat::{load_snapshot, save_snapshot},
    studies::joint,
};
use rusqlite::TransactionBehavior;

pub(super) fn cached_origin(chat: &Conversation, id: &str) -> Option<String> {
    let binding: Value = serde_json::from_str(chat.review_binding(id)?).ok()?;
    if binding[0] != "joint-links" {
        return None;
    }
    binding[3].as_str().map(str::to_owned)
}

fn matches(url: &str, kind: LinkKind) -> bool {
    match kind {
        LinkKind::Doi => url.starts_with("https://doi.org/"),
        LinkKind::Geo => datasets::geo::accession(url).is_some(),
        LinkKind::Ncbi => {
            pubmed::id_from_url(url).is_some() || datasets::geo::accession(url).is_some()
        }
        LinkKind::All | LinkKind::Repository => true,
    }
}

fn links(receipt: &joint::Receipt, request: &Links) -> SourceReply {
    let mut answer = receipt.label();
    let mut urls = Vec::new();
    let selected = |id: usize| {
        (!request.selection.original() || request.selection.include.contains(&id))
            && !request.selection.exclude.contains(&id)
    };
    let ambiguity = request.kind == Kind::Any
        && request.lane.is_none()
        && request.selection.explicit()
        && !receipt.datasets.is_empty()
        && !receipt.papers.is_empty();
    if ambiguity {
        answer.push_str("\n文献与数据集分别编号，请明确要查看第几篇文献或第几个数据集。");
    } else if !request.status_only && matches!(receipt.state, "partial" | "completed") {
        let mut shown = false;
        for (name, rows, lane) in [
            ("主文献", &receipt.papers, "primary"),
            ("反例线索（立场待核实）", &receipt.papers, "counter"),
            ("数据集", &receipt.datasets, "dataset"),
        ] {
            if (request.kind == Kind::Datasets && lane != "dataset")
                || (request.kind == Kind::Papers && lane == "dataset")
                || request.lane.is_some_and(|want| want != lane)
            {
                continue;
            }
            let mut heading = false;
            for row in rows {
                if !selected(row.id)
                    || (lane == "counter" && !row.counter)
                    || (lane == "primary" && !row.primary)
                {
                    continue;
                }
                if !heading {
                    answer.push_str(&format!("\n\n{name}"));
                    heading = true;
                }
                shown = true;
                answer.push_str(&format!("\n\n[{}] {}", row.id, row.title));
                if row.blocked {
                    answer.push_str("\n归档已标记变更，暂不提供链接。");
                    continue;
                }
                let mut found = false;
                for url in row.urls.iter().filter(|url| matches(url, request.target)) {
                    found = true;
                    if !urls.contains(url) {
                        answer.push_str(&address(url));
                        urls.push(url.clone());
                    } else {
                        answer.push_str("\n同一链接已列于上方。")
                    }
                }
                if !found {
                    answer.push_str("\n本条没有可核对的对应链接。")
                }
            }
        }
        if !shown {
            answer.push_str("\n这批结果没有符合指定类别或编号的记录。")
        }
    }
    SourceReply {
        answer,
        urls,
        discussion: None,
    }
}

pub(super) async fn replay(
    agent: &DesktopAgent<'_>,
    revision: i64,
    origin: String,
    id: &str,
    question: &str,
    request: Links,
) -> Result<Option<ChatTurn>, String> {
    let project = agent
        .console
        .project
        .ok_or("请在原项目中打开这次检索。")?
        .to_owned();
    let session = agent.session_id;
    let id = id.to_owned();
    let question = question.to_owned();
    // Check the conversation revision, study selection, correction status and
    // request in the same transaction that records the historical reply.
    agent
        .store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            let (current, mut chat) = load_snapshot(&tx)?;
            if revision != current {
                return Err("当前检索已变化，请重新提问。".into());
            }
            let (receipt, binding) = joint::followup(&tx, &project, session, &origin)?;
            if let Some(cached) = chat.cached_review(&id, &binding, &question)? {
                return Ok(Some(cached));
            }
            let saved =
                chat.replay_source_links(&id, binding, &question, links(&receipt, &request), None);
            chat.set_research_focus(ResearchFocus {
                origin,
                selection: None,
                awaiting_clarification: false,
            });
            save_snapshot(&tx, revision, &mut chat)?;
            tx.commit().map_err(|e| e.to_string())?;
            Ok(Some(saved))
        })
        .await
}

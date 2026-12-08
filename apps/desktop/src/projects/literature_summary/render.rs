use super::{sources, Stored};
use crate::projects::report::{literal, Format};
use kagent_core::{
    agent::research_loop::{cites_known_sources, RelationDirection, StopReason},
    chat::ChatTurn,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

fn text(value: &str) -> String {
    literal(value, Format::Markdown)
}

pub(super) fn render(turn: &ChatTurn, session: i64, topic: &str) -> Option<Stored> {
    let (intro, rows) = sources::parse(turn)?;
    if turn
        .agent_run
        .is_some_and(|r| r.stop_reason == StopReason::UserStopped)
    {
        return None;
    }
    let tool = turn.research_tool.as_ref()?;
    let count = rows.len();
    let receipt = turn.request_id.as_deref();
    let title = format!(
        "文献调研总结 · {}",
        topic.split_whitespace().collect::<Vec<_>>().join(" ")
    );
    let mut body = format!("# {}\n\n## 调研问题\n\n{}\n\n", text(&title), text(topic));
    if topic != turn.user {
        writeln!(body, "本轮要求：{}\n", text(&turn.user)).ok()?;
    }
    writeln!(
        body,
        "科研会话 {session} · 检索工具：{} · 收录 {count} 条来源\n",
        text(&tool.label)
    )
    .ok()?;
    if let Some(id) = receipt {
        writeln!(body, "回执编号：{}\n", text(id)).ok()?;
    }
    if let Some(run) = turn.agent_run {
        let reason = match run.stop_reason {
            StopReason::Completed => "完成本轮调研",
            StopReason::IterationLimit => "达到模型轮数上限",
            StopReason::SearchPageLimit => "达到检索页数上限",
            StopReason::EvidenceExhausted => "本轮可取得的证据已用尽",
            StopReason::InsufficientEvidence => "本轮证据不足",
            StopReason::ToolError => "工具调用中断",
            StopReason::ModelError => "模型综合中断",
            StopReason::LocalOnly => "本地检索",
            StopReason::UserStopped => return None,
        };
        writeln!(
            body,
            "调研过程：{} 轮模型决策，{} 次工具调用。结束原因：{reason}。\n",
            run.iterations, run.tool_calls
        )
        .ok()?;
    } else if intro.starts_with("PubMed 文献检索 · ") || intro.starts_with("Crossref 书目检索 · ")
    {
        writeln!(body, "检索回执：{}。\n", text(intro)).ok()?;
    }
    let visible = tool.synthesis_sources.as_deref().unwrap_or_default();
    let valid_visible = !visible.is_empty()
        && visible.iter().enumerate().all(|(i, s)| {
            s.id > 0
                && s.id <= count
                && !visible[..i].iter().any(|prior| prior.id == s.id)
                && matches!(
                    s.level.as_str(),
                    "题录" | "题录（未收录摘要）" | "目录元数据" | "摘要" | "全文节选"
                )
        });
    let prose = intro
        .strip_prefix("科研回答")
        .and_then(|s| s.split_once("\n\n"))
        .map_or(intro, |(_, s)| s);
    let incomplete = tool.status == kagent_core::agent::research_loop::ResearchToolStatus::Failed
        || turn.agent_run.is_some_and(|r| {
            matches!(
                r.stop_reason,
                StopReason::ModelError | StopReason::ToolError | StopReason::InsufficientEvidence
            )
        });
    let accepted = !incomplete
        && valid_visible
        && cites_known_sources(prose, |id| visible.iter().any(|s| s.id == id));
    body.push_str("## 调研总结\n\n");
    if accepted {
        writeln!(body, "{}\n", text(prose)).ok()?;
    } else {
        if incomplete {
            body.push_str("本轮未完成证据综合，以下仅汇总已取得的书目。\n\n");
        }
        writeln!(
            body,
            "本次检索收录 {count} 条可追溯记录。可从以下文献开始核对：\n"
        )
        .ok()?;
        for row in rows.iter().take(3) {
            writeln!(body, "- [{}] {}", row.id, text(&row.title)).ok()?;
        }
        body.push('\n');
    }
    body.push_str("## 证据范围与限制\n\n");
    let mut levels = BTreeMap::new();
    for row in &rows {
        *levels.entry(row.level.as_str()).or_insert(0usize) += 1;
    }
    writeln!(
        body,
        "收录材料：{}。\n",
        levels
            .into_iter()
            .map(|(level, n)| format!("{level} {n} 条"))
            .collect::<Vec<_>>()
            .join("、")
    )
    .ok()?;
    if accepted {
        let readable = visible
            .iter()
            .filter(|s| matches!(s.level.as_str(), "摘要" | "全文节选"))
            .count();
        writeln!(
            body,
            "综述使用 {} 条来源，其中 {readable} 条提供摘要或全文节选。",
            visible.len()
        )
        .ok()?;
        if readable == 0 {
            body.push_str("本轮综述仅依据书目信息，研究结果和效应仍需查阅原文。\n");
        }
    } else {
        body.push_str(
            "本次记录提供检索范围和阅读线索。研究方法、结果和适用条件仍需结合摘要或原文核实。\n",
        );
    }
    let mut relations = BTreeSet::new();
    for edge in &tool.source_relations {
        let (from, to) = match edge.direction {
            RelationDirection::References => (edge.seed, edge.related),
            RelationDirection::CitedBy => (edge.related, edge.seed),
        };
        if from != to && (1..=count).contains(&from) && (1..=count).contains(&to) {
            relations.insert((from, to));
        }
    }
    if !relations.is_empty() {
        body.push_str("\n### OpenAlex 收录的引用关系\n\n");
        for (from, to) in relations {
            writeln!(body, "- 来源 [{from}] 引用了来源 [{to}]。").ok()?;
        }
    }
    body.push_str("\n## 参考文献\n");
    for row in rows {
        writeln!(body, "\n### [{}] {}\n", row.id, text(&row.title)).ok()?;
        let material = visible.iter().find(|s| s.id == row.id).filter(|_| accepted);
        write!(body, "材料：{}", text(&row.level)).ok()?;
        if let Some(source) = material {
            write!(
                body,
                " · 用于综述：{}{}",
                text(&source.level),
                if source.text_truncated {
                    "（节选）"
                } else {
                    ""
                }
            )
            .ok()?;
        }
        body.push_str("\n\n");
        if !row.details.is_empty() {
            writeln!(body, "{}\n", text(&row.details)).ok()?;
        }
        if let Some(excerpt) = row.excerpt {
            writeln!(body, "已留存原文节选：{}\n", text(&excerpt)).ok()?;
        }
        for url in row.urls {
            writeln!(body, "- <{url}>").ok()?;
        }
    }
    Some(Stored {
        title,
        markdown: body,
    })
}

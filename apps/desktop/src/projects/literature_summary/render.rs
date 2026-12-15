use super::{sources, Stored};
use crate::projects::{
    evidence_package::{EvidenceSection, FrozenReport},
    report::{literal, Format},
};
use kagent_core::{
    agent::research_loop::{
        cites_known_sources, BatchResult, DatabaseSearch, RelationDirection, SearchKind,
        SearchStatus, StopReason,
    },
    chat::ChatTurn,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

fn text(value: &str) -> String {
    literal(value, Format::Markdown)
}

pub(super) fn render(
    turn: &ChatTurn,
    session: i64,
    topic: &str,
    project: Option<&str>,
) -> Option<Stored> {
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
            StopReason::Checkpoint => return None,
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
    // Only the exact suffix recorded by the host may cite non-visible hits.
    // A model-written copy of the heading still belongs to the model's prose.
    let (prose, facets) = tool
        .source_evidence
        .as_ref()
        .filter(|e| e.project.as_deref() == project)
        .and_then(|e| e.facet_summary.as_deref())
        .and_then(|summary| {
            let body = prose.strip_suffix(summary)?.strip_suffix('\n')?;
            Some((body.trim_end_matches('\n'), Some(summary)))
        })
        .unwrap_or((prose, None));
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
    let sections = project.map(|project| evidence_sections(turn, &rows, accepted, prose, project));
    body.push_str("## 调研总结\n\n");
    if accepted {
        writeln!(body, "{}\n", text(prose)).ok()?;
        if let Some(summary) =
            facets.filter(|s| cites_known_sources(s, |id| (1..=count).contains(&id)))
        {
            writeln!(body, "{}\n", text(summary)).ok()?;
        }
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
    let report = match sections {
        Some(sections) => FrozenReport::new(body, sections, vec![]),
        None => FrozenReport {
            markdown: body,
            package: None,
        },
    };
    Some(Stored {
        title,
        markdown: report.markdown,
        package: report.package,
    })
}

fn database_section(search: &DatabaseSearch) -> EvidenceSection {
    let kind = match search.kind {
        SearchKind::Topic => "主题检索",
        SearchKind::Citations => "引文追踪",
    };
    let status = match search.status {
        SearchStatus::Planned => "待执行",
        SearchStatus::Succeeded => "已完成",
        SearchStatus::Failed => "失败",
        SearchStatus::Skipped => "已跳过",
    };
    let mut text = format!("数据库：{}\n状态：{status}\n", search.database);
    if search.partial_history {
        text.push_str("统计从恢复检索起\n");
    }
    write!(
        text,
        "已读 {} 页 · 返回 {} 条 · 去重新增 {} 条",
        search.pages_read, search.returned, search.added
    )
    .unwrap();
    if let Some(reason) = search.reason.as_deref().filter(|s| !s.trim().is_empty()) {
        write!(text, "\n{reason}").unwrap();
    }
    if search.omitted_batches > 0 {
        write!(text, "\n已省略 {} 条早期记录", search.omitted_batches).unwrap();
    }
    for batch in &search.batches {
        let result = match &batch.result {
            BatchResult::Pending => "状态待确认".into(),
            BatchResult::Succeeded { returned } => format!("返回 {returned} 条"),
            BatchResult::Failed { reason } => format!("失败 · {reason}"),
            BatchResult::Interrupted { reason } => format!("状态待确认 · {reason}"),
            BatchResult::Cached { added } => format!("缓存补入 {added} 条"),
        };
        write!(text, "\n\n第 {} 页 · {result}\n{}", batch.page, batch.query).unwrap();
        if let Some(filters) = &batch.filters {
            write!(text, "\n{filters}").unwrap();
        }
    }
    EvidenceSection {
        title: format!("{kind} · {}", search.label),
        text,
    }
}

/// The caller projects the turn to its original project before rendering.
fn evidence_sections(
    turn: &ChatTurn,
    rows: &[super::SummarySource],
    accepted: bool,
    prose: &str,
    project: &str,
) -> Vec<EvidenceSection> {
    use kagent_core::agent::research_loop::{ClaimRelation, EvidenceLevel, SourceEvidence};
    let tool = turn
        .research_tool
        .as_ref()
        .expect("validated literature turn");
    let mut parameters = format!("检索工具：{}\n收录来源：{}", tool.label, rows.len());
    if let Some(run) = turn.agent_run {
        write!(
            parameters,
            "\n模型决策：{} / {} 轮\n工具调用：{} 次",
            run.iterations, run.max_iterations, run.tool_calls
        )
        .unwrap();
        if let Some(pages) = run.max_search_pages {
            write!(parameters, "\n检索页数上限：{pages}").unwrap();
        }
        if let Some(limit) = run.max_context_sources {
            write!(parameters, "\n每轮可见来源上限：{limit}").unwrap();
        }
    }
    let mut sections = vec![EvidenceSection {
        title: "检索记录".into(),
        text: parameters,
    }];
    sections.extend(tool.database_searches.iter().map(database_section));
    let saved = tool
        .source_evidence
        .as_ref()
        .filter(|receipt| receipt.project.as_deref() == Some(project))
        .filter(|_| {
            tool.pubmed_bibliography
                .as_ref()
                .is_none_or(|bib| bib.project.as_deref() == Some(project))
                && tool
                    .continuation_project
                    .as_deref()
                    .is_none_or(|p| p == project)
        });
    let mut matched = BTreeMap::<usize, &SourceEvidence>::new();
    for row in rows {
        let source = saved.and_then(|receipt| {
            let mut candidates = receipt.sources.iter().filter(|s| s.id == row.id);
            let first = candidates.next()?;
            (candidates.next().is_none()
                && !first.title.is_empty()
                && crate::research::byte_prefix(&row.title, 500) == first.title)
                .then_some(first)
        });
        let mut material = Vec::new();
        if !row.details.is_empty() {
            material.push(row.details.clone());
        }
        material.extend(row.urls.iter().cloned());
        let mut providers = tool
            .source_providers
            .iter()
            .filter(|entry| entry.id == row.id);
        if let Some(entry) = providers.next() {
            if providers.next().is_none() && !entry.providers.is_empty() {
                material.push(format!("检索来源：{}", entry.providers.join("、")));
            }
        }
        if let Some(source) = source {
            matched.insert(row.id, source);
            let level = match source.level {
                EvidenceLevel::Abstract => "摘要",
                EvidenceLevel::FulltextExcerpt => "全文节选",
                EvidenceLevel::Bibliography => "题录",
            };
            material.push(format!(
                "材料：{level}{}",
                if source.truncated {
                    "（已截短）"
                } else {
                    ""
                }
            ));
            if let Some(page) = source.page.filter(|p| *p > 0) {
                material.push(format!("第 {page} 页"));
            }
            if let Some(excerpt) = source
                .text
                .as_deref()
                .filter(|s| !s.trim().is_empty() && source.level != EvidenceLevel::Bibliography)
            {
                material.push(excerpt.into());
            } else {
                material.push("未留存结果原文。".into());
            }
        } else if let Some(excerpt) = &row.excerpt {
            material.push(format!("本次回执中的节选：{excerpt}"));
        } else {
            material.push("未留存结果原文。".into());
        }
        sections.push(EvidenceSection {
            title: format!("来源 [{}] {}", row.id, row.title),
            text: material.join("\n"),
        });
    }
    for claim in saved
        .into_iter()
        .flat_map(|r| &r.claims)
        .filter(|c| accepted && !c.text.is_empty() && prose.contains(&c.text))
    {
        let mut parts = Vec::new();
        if !claim.conditions.is_empty() && claim.text.contains(&claim.conditions) {
            parts.push(format!("结论适用条件：{}", claim.conditions));
        }
        let mut missing: BTreeSet<_> = claim
            .missing_source_ids
            .iter()
            .copied()
            .filter(|id| rows.iter().any(|r| r.id == *id))
            .collect();
        let mut linked = BTreeSet::new();
        for entry in &claim.evidence {
            let Some(text) = matched
                .get(&entry.source_id)
                .filter(|s| s.level != EvidenceLevel::Bibliography)
                .and_then(|s| s.text.as_deref())
                .filter(|s| {
                    !entry.quote.trim().is_empty()
                        && crate::models::contains_paper_quote(s, &entry.quote)
                })
            else {
                if rows.iter().any(|r| r.id == entry.source_id) {
                    missing.insert(entry.source_id);
                }
                continue;
            };
            linked.insert(entry.source_id);
            let role = match entry.relation {
                ClaimRelation::Supports => "支持证据",
                ClaimRelation::Contradicts => "相反证据",
            };
            parts.push(format!("{role} [{}] {}", entry.source_id, entry.quote));
            if !entry.condition.trim().is_empty()
                && crate::models::contains_paper_quote(text, &entry.condition)
            {
                parts.push(format!(
                    "来源 [{}] 适用条件：{}",
                    entry.source_id, entry.condition
                ));
            }
        }
        let missing: Vec<_> = missing
            .difference(&linked)
            .map(|id| format!("[{id}]"))
            .collect();
        if !missing.is_empty() || linked.is_empty() {
            parts.push(
                format!("缺少结果证据 {}", missing.join(" "))
                    .trim_end()
                    .into(),
            );
        }
        sections.push(EvidenceSection {
            title: format!("结论 · {}", claim.text),
            text: parts.join("\n"),
        });
    }
    sections
}

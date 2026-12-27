//! Only the parent owns the citation registry. The order of a page's records
//! supplies one-based local ids, with its original text and locator intact.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Ticket<'a> {
    nonce: uuid::Uuid,
    slot: usize,
    page: u32,
    source: &'a str,
}

pub(super) struct Reply<'a> {
    ticket: Ticket<'a>,
    result: Result<Page, String>,
}

impl<'a> Ticket<'a> {
    pub(super) fn new(slot: usize, cell: &Cell, source: &'a str) -> Self {
        Self {
            nonce: uuid::Uuid::new_v4(),
            slot,
            page: cell.cursor.next_page,
            source,
        }
    }

    pub(super) async fn read(
        self,
        cursor: &IndexCursor,
        call: &mut Call<'_>,
        count: usize,
        report: impl Fn(&str),
    ) -> Reply<'a> {
        let result = if cursor.next_page != self.page
            || call.topic_database().map(|d| d.0) != Some(self.source)
        {
            Err("检索任务与已批准来源或页码不符。".into())
        } else {
            cursor.fetch(call, count, report).await
        };
        Reply {
            ticket: self,
            result,
        }
    }

    // Drop stale or revoked results *before* looking at their records, including
    // sidecar abstracts. The local number alone never identifies a citation.
    pub(super) fn verify(self, reply: Reply<'_>, enabled: bool) -> Result<Page, String> {
        if !enabled || self != reply.ticket {
            return Err("分题检索已取消或来源已关闭，本批未收录。".into());
        }
        let mut page = reply.result?;
        if page.records.iter().any(|r| {
            r.providers.len() != 1 || r.providers[0] != self.source || r.locator.trim().is_empty()
        }) {
            return Err("分题候选来源无法核对，本批未收录。".into());
        }
        page.arxiv_abstracts.retain(|url, _| {
            self.source == "arxiv" && page.records.iter().any(|r| r.urls.contains(url))
        });
        Ok(page)
    }
}

pub(super) fn requested(text: &str) -> bool {
    text.split(['。', '，', '；', ',', ';', '\n']).any(|part| {
        matches!(
            part.trim().trim_start_matches('请'),
            "并行分题检索" | "并行分题" | "parallel subqueries"
        )
    })
}

// Only pair cells already required for first-page coverage. Do not speculate
// across a quota, retry, saved row, or source-specific PubMed session.
pub(super) fn can_pair(
    plan: &Plan,
    slot: usize,
    db: &str,
    other: &str,
    prefs: &ExtensionPreferences,
) -> bool {
    db != other
        && db != "pubmed"
        && other != "pubmed"
        && prefs.enabled(db)
        && prefs.enabled(other)
        && plan.cells.get(slot..slot + 2).is_some_and(|pair| {
            plan.uses_secondary(slot) != plan.uses_secondary(slot + 1)
                && pair.iter().all(|cell| {
                    cell.error.is_none()
                        && cell.cursor.next_page == 0
                        && cell.cursor.has_more
                        && cell.cursor.pending.is_empty()
                })
        })
}

pub(super) async fn pair(
    agent: &DesktopAgent<'_>,
    model: &ModelSelection,
    run: &mut AgentRun,
    plan: &mut Plan,
    slot: usize,
    topic: &str,
    years: PublicationYears,
    databases: [&str; 2],
    fetched: &mut Retrieved,
    search: &mut LiteratureSearch,
    failed: &mut std::collections::HashSet<usize>,
) -> Result<(), String> {
    let [a, b] = databases;
    let queries =
        [slot, slot + 1].map(|i| format!("{topic} {}", plan.labels[i % plan.labels.len()]));
    let make_call = |i: usize| -> Result<Call<'_>, String> {
        Ok(Call::Source(
            sources::find(databases[i]).ok_or("未知分题来源。")?,
            &queries[i],
            years,
        ))
    };
    let (mut left, mut right) = (make_call(0)?, make_call(1)?);
    let command = format!(
        "并行分题检索 · {} / {}",
        comparison::index_label(a),
        comparison::index_label(b)
    );
    let op = agent.console.start(Source::Research, &command)?;
    for (i, call) in [(slot, &left), (slot + 1, &right)] {
        plan.cells[i]
            .cursor
            .prepare_source_terms(call, agent, model, run)
            .await;
        op.append(&call.input());
    }
    left.recheck_source(agent).await?;
    right.recheck_source(agent).await?;
    let tickets = [
        Ticket::new(slot, &plan.cells[slot], a),
        Ticket::new(slot + 1, &plan.cells[slot + 1], b),
    ];
    fetched.begin_topic(&left, &plan.cells[slot].cursor);
    fetched.begin_topic(&right, &plan.cells[slot + 1].cursor);
    // Charge the pair together. Both futures are scoped to this turn, so
    // dropping the parent cannot leave a detached writer or a late publisher.
    run.tool_calls += 2;
    agent.report_progress(run, Phase::Searching, Some(&command));
    let (one, two) = tokio::join!(
        tickets[0].read(
            &plan.cells[slot].cursor,
            &mut left,
            pubmed::PAGE_SIZE,
            |n| op.append(n)
        ),
        tickets[1].read(
            &plan.cells[slot + 1].cursor,
            &mut right,
            pubmed::PAGE_SIZE,
            |n| op.append(n)
        ),
    );
    let prefs = ExtensionPreferences::load(agent.store).await?;
    let before = fetched.evidence.len();
    let mut errors = Vec::new();
    for (ticket, reply, call) in [(tickets[0], one, left), (tickets[1], two, right)] {
        let i = ticket.slot;
        let db = ticket.source;
        let result = ticket.verify(reply, prefs.enabled(db));
        plan.record_call(i, db, result.is_err());
        let limit = if plan.pending() > 1 {
            fetched.evidence.len().saturating_add(pubmed::PAGE_SIZE)
        } else {
            usize::MAX
        };
        let cell = &mut plan.cells[i];
        cell.dispatched = true;
        match result {
            Ok(page) => {
                cell.receive(fetched, &call, page);
                cell.admit(fetched, search, &call, limit, false, Depth::Bibliography);
            }
            Err(e) => {
                if let Some(row) = fetched.topic_search(call.topic_database()) {
                    row.stop(SearchStatus::Failed, &e);
                }
                failed.insert(i);
                errors.push(format!("{} · {e}", comparison::index_label(db)));
                cell.error = Some(e);
            }
        }
    }
    let count = fetched.evidence.len() - before;
    fetched.append_note(&format!("{command}，按计划顺序合并，新增 {count} 篇。"));
    if errors.is_empty() {
        op.finish(Ok(&format!("并行检索两页，合并后新增 {count} 篇。")));
    } else {
        op.finish(Err(&errors.join("。")));
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    fn record(source: &str, id: &str) -> Page {
        Page::single(vec![serde_json::from_value(json!({
            "providers":[source],"title":id,"locator":format!("{source} · {id}"),
            "text":"passage", "urls":[format!("https://doi.org/10.1234/{id}")], "level":"目录元数据"
        }))
        .unwrap()])
    }

    #[test]
    fn cancelled_old_or_misdirected_local_one_never_enters_the_registry() {
        let cell = Cell::default();
        let a = Ticket::new(0, &cell, "crossref");
        let b = Ticket::new(1, &cell, "openalex");
        let retry = Ticket::new(0, &cell, "crossref");
        let late = || Reply {
            ticket: a,
            result: Ok(record("crossref", "late")),
        };
        assert!(a.verify(late(), false).is_err());
        assert!(b.verify(late(), true).is_err());
        assert!(retry.verify(late(), true).is_err());
        assert!(b
            .verify(
                Reply {
                    ticket: b,
                    result: Ok(record("crossref", "wrong"))
                },
                true
            )
            .is_err());
        let kept = b
            .verify(
                Reply {
                    ticket: b,
                    result: Ok(record("openalex", "kept")),
                },
                true,
            )
            .unwrap();
        assert_eq!(kept.records[0].title, "kept");
    }

    #[test]
    fn only_explicit_delegation_opts_in() {
        assert!(requested(
            "只从 Crossref 和 OpenAlex 检索论文。请并行分题检索。"
        ));
        assert!(!requested("不要并行分题检索。"));
        assert!(!requested("比较并行分题检索和串行检索。"));
    }

    #[tokio::test]
    async fn reverse_completion_still_assigns_global_ids_in_plan_order() {
        let cell = Cell::default();
        let first = Ticket::new(0, &cell, "crossref");
        let second = Ticket::new(1, &cell, "openalex");
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (a, b) = tokio::join!(
            async {
                rx.await.unwrap();
                Reply {
                    ticket: first,
                    result: Ok(record(first.source, "A")),
                }
            },
            async {
                let page = record(second.source, "B");
                tx.send(()).unwrap();
                Reply {
                    ticket: second,
                    result: Ok(page),
                }
            }
        );
        let mut search = LiteratureSearch::default();
        let mut rows = Vec::new();
        for (ticket, reply) in [(first, a), (second, b)] {
            let mut cursor = IndexCursor::default();
            cursor.pending = ticket.verify(reply, true).unwrap().records;
            assert_eq!(
                cursor.take_records(&mut rows, &mut search, usize::MAX),
                [ticket.slot + 1]
            );
        }
        assert_eq!([rows[0].title.as_str(), rows[1].title.as_str()], ["A", "B"]);
    }
}

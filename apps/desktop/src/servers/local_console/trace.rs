use super::{Activity, Entry, LocalConsole, Scope, Source};
use kagent_core::agent::research_loop::{DatabaseSearch, SearchKind, SearchStatus};
use kagent_core::chat::{
    trace::{AgentDispatch, ExecutionStep, ExecutionTrace, StepState},
    ChatTurn, Conversation,
};
use std::{
    future::Future,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Instant,
};

const MAX_STEPS: usize = 32;

tokio::task_local! {
    static REQUEST: Arc<Recorder>;
}

pub(crate) fn current() -> Option<Arc<Recorder>> {
    REQUEST.try_with(Arc::clone).ok()
}

#[derive(serde::Serialize)]
pub(crate) struct ActiveSearch<'a> {
    pub database: &'a str,
    pub kind: SearchKind,
}

#[derive(serde::Serialize)]
pub(crate) struct DatabaseSnapshot<'a> {
    pub revision: u64,
    pub database_searches: &'a [DatabaseSearch],
    pub active_search: Option<ActiveSearch<'a>>,
}

pub(crate) fn database_searches(rows: &[DatabaseSearch], active: Option<(&str, SearchKind)>) {
    if rows.is_empty() {
        return;
    }
    let _ = REQUEST.try_with(|recorder| {
        let revision = recorder.database_revision.fetch_add(1, Ordering::Relaxed) + 1;
        (recorder.notify_databases)(&DatabaseSnapshot {
            revision,
            database_searches: rows,
            active_search: active.map(|(database, kind)| ActiveSearch { database, kind }),
        });
    });
}

/// A one-shot command builds its successful receipt from its adapter result.
/// A failed command has no final turn, so publish the observed failure here.
pub(crate) async fn topic_query<T>(
    database: &str,
    label: &str,
    request: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    let mut search = DatabaseSearch::planned(database, label, SearchKind::Topic);
    database_searches(std::slice::from_ref(&search), Some((database, search.kind)));
    let result = request.await;
    if let Err(error) = &result {
        search.stop(SearchStatus::Failed, error);
        database_searches(std::slice::from_ref(&search), None);
    }
    result
}

// SQLite transactions execute on a blocking worker. Propagate only their own chat request.
pub(crate) fn with_recorder<T>(recorder: Option<Arc<Recorder>>, work: impl FnOnce() -> T) -> T {
    match recorder {
        Some(recorder) => REQUEST.sync_scope(recorder, work),
        None => work(),
    }
}

pub(crate) struct Recorder {
    console: LocalConsole,
    project: Option<String>,
    started: Instant,
    trace: Mutex<ExecutionTrace>,
    notify: Box<dyn Fn(&ExecutionTrace) + Send + Sync>,
    database_revision: AtomicU64,
    notify_databases: Box<dyn Fn(&DatabaseSnapshot<'_>) + Send + Sync>,
}

impl Recorder {
    #[cfg(test)]
    pub(crate) fn new(
        console: LocalConsole,
        project: Option<String>,
        notify: impl Fn(&ExecutionTrace) + Send + Sync + 'static,
    ) -> Arc<Self> {
        Self::with_database_updates(console, project, notify, |_| {})
    }

    pub(crate) fn with_database_updates(
        console: LocalConsole,
        project: Option<String>,
        notify: impl Fn(&ExecutionTrace) + Send + Sync + 'static,
        notify_databases: impl Fn(&DatabaseSnapshot<'_>) + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            console,
            project,
            started: Instant::now(),
            trace: Mutex::default(),
            notify: Box::new(notify),
            database_revision: AtomicU64::new(0),
            notify_databases: Box::new(notify_databases),
        })
    }

    pub(crate) async fn run(
        self: Arc<Self>,
        work: impl Future<Output = Result<ChatTurn, String>>,
    ) -> Result<ChatTurn, String> {
        REQUEST
            .scope(self.clone(), async {
                match work.await {
                    Ok(mut turn) => {
                        if let Some(activity) = turn
                            .research_tool
                            .as_ref()
                            .filter(|_| turn.mode != "replay")
                        {
                            database_searches(&activity.database_searches, None);
                        }
                        // An idempotent retry may return its stored receipt without a new save.
                        self.record_if_idle("读取已保存的回复", &turn.answer);
                        if turn.execution_trace.is_none() {
                            turn.execution_trace = self.snapshot();
                        }
                        Ok(turn)
                    }
                    Err(error) => {
                        let failed = self
                            .trace
                            .lock()
                            .unwrap()
                            .steps
                            .last()
                            .is_some_and(|step| step.state == StepState::Failed);
                        if !failed {
                            if let Ok(op) = self.start(Source::Local, "处理对话请求") {
                                op.finish(Err(&error));
                            }
                        }
                        Err(error)
                    }
                }
            })
            .await
    }

    pub(crate) fn snapshot(&self) -> Option<ExecutionTrace> {
        let trace = self.trace.lock().unwrap();
        (!trace.steps.is_empty()).then(|| trace.clone())
    }

    fn record_if_idle(&self, label: &str, answer: &str) {
        if self.trace.lock().unwrap().steps.is_empty() {
            if let Ok(op) = self.start(Source::Local, label) {
                op.finish(Ok(answer));
            }
        }
    }

    pub(crate) fn dispatched(&self, op: &Activity, dispatch: AgentDispatch) {
        let mut trace = self.trace.lock().unwrap();
        if let Some(step) = trace.steps.iter_mut().find(|s| s.id == op.id) {
            step.dispatch = Some(dispatch);
            self.publish(&mut trace);
        }
    }

    // Keep the returned text within this request. The project-wide local
    // console continues to receive just the ordinary model output summary.
    pub(crate) fn replied(&self, op: &Activity, answer: &str) {
        let mut trace = self.trace.lock().unwrap();
        if let Some(call) = trace
            .steps
            .iter_mut()
            .find(|s| s.id == op.id)
            .and_then(|step| step.dispatch.as_mut())
        {
            call.reply = Some(super::display_text(answer, &op.credentials).to_owned());
        }
    }

    pub(super) fn observe(&self, entry: &Entry, start: bool) {
        let mut trace = self.trace.lock().unwrap();
        let elapsed = self.started.elapsed().as_millis() as u64;
        let mut step = ExecutionStep {
            id: entry.id,
            source: Some(entry.source),
            state: entry.state,
            label: entry.command.clone(),
            output: entry.output.clone(),
            dispatch: None,
            started_ms: start.then_some(elapsed),
            finished_ms: (entry.state != StepState::Running).then_some(elapsed),
        };
        if let Some(previous) = trace.steps.iter_mut().find(|s| s.id == step.id) {
            step.started_ms = previous.started_ms;
            step.dispatch = previous.dispatch.take();
            *previous = step;
        } else {
            // A call may start while every visible slot is running. Its terminal
            // error still belongs in the receipt when the call settles.
            let diagnostic = matches!(step.state, StepState::Failed | StepState::Stopped);
            if !start && !diagnostic {
                return;
            }
            if trace.steps.len() == MAX_STEPS {
                if start {
                    trace.omitted_steps += 1;
                }
                let old = trace
                    .steps
                    .iter()
                    .enumerate()
                    .filter_map(|(index, previous)| {
                        let priority = match previous.state {
                            StepState::Succeeded | StepState::NoResults => 0,
                            StepState::Running if diagnostic => 1,
                            StepState::Failed | StepState::Stopped
                                if diagnostic && previous.id < step.id =>
                            {
                                2
                            }
                            _ => return None,
                        };
                        Some((priority, index))
                    })
                    .min();
                let Some((_, old)) = old else {
                    if start {
                        self.publish(&mut trace);
                    }
                    return;
                };
                trace.steps.remove(old);
            }
            let position = trace.steps.partition_point(|s| s.id < step.id);
            trace.steps.insert(position, step);
        }
        self.publish(&mut trace);
    }

    fn publish(&self, trace: &mut ExecutionTrace) {
        trace.elapsed_ms = self.started.elapsed().as_millis() as u64;
        (self.notify)(trace);
    }

    pub(crate) fn start(&self, source: Source, label: &str) -> Result<Activity, String> {
        Scope {
            console: &self.console,
            project: self.project.as_deref(),
        }
        .start(source, label)
    }
}

pub(crate) fn attach(conversation: &mut Conversation) {
    let Some(recorder) = current() else { return };
    let Some(turn) = conversation.history().last() else {
        return;
    };
    if turn.execution_trace.is_some() {
        return;
    }
    let label = if turn.mode == "replay" {
        "读取历史回复"
    } else {
        "本机处理对话"
    };
    recorder.record_if_idle(label, &turn.answer);
    if let Some(trace) = recorder.snapshot() {
        conversation.attach_execution_trace(trace);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::chat::ChatStore;

    #[tokio::test]
    async fn a_concurrent_failure_can_reenter_a_full_trace() {
        let recorder = Recorder::new(LocalConsole::default(), None, |_| {});
        let turn = recorder
            .clone()
            .run(async {
                let mut pending = Vec::new();
                recorder
                    .start(Source::Research, "首页")?
                    .finish(Err("服务不可用"));
                for _ in 1..MAX_STEPS {
                    pending.push(recorder.start(Source::Research, "在途查询")?);
                }
                recorder
                    .start(Source::Research, "临时查询")?
                    .finish(Ok("已返回"));
                recorder
                    .start(Source::Research, "并发查询")?
                    .finish(Err("连接中断"));
                pending.remove(0).finish(Err("超时"));
                for op in pending {
                    op.finish(Ok("已返回"));
                }
                Ok(Conversation::default().record_research("检索", "部分完成".into()))
            })
            .await
            .unwrap();
        let trace = turn.execution_trace.unwrap();
        assert_eq!(trace.omitted_steps, 2);
        assert_eq!(trace.steps.len(), MAX_STEPS);
        assert!(trace.steps.windows(2).all(|pair| pair[0].id < pair[1].id));
        let errors: Vec<_> = trace
            .steps
            .iter()
            .filter(|s| s.state == StepState::Failed)
            .map(|s| s.output.as_str())
            .collect();
        assert_eq!(errors, ["服务不可用", "超时", "连接中断"]);
    }

    #[tokio::test]
    async fn a_long_research_trace_keeps_the_tool_failure_after_reopening() {
        let directory = tempfile::tempdir().unwrap();
        let store = ChatStore::new(directory.path().into());
        let console = LocalConsole::default();
        let request = Recorder::new(console.clone(), None, |_| {});
        let reason = "数据库连接超时，请稍后重试。";
        let turn = request
            .clone()
            .run(async {
                let (revision, mut chat) = store.load().await?;
                let op = request.start(Source::Research, "检索第二页")?;
                op.append(&"文".repeat(super::super::MAX_OUTPUT));
                op.finish(Err(reason));
                for _ in 0..MAX_STEPS + 4 {
                    request.start(Source::Model, "核对材料")?.finish(Ok("完成"));
                }
                let turn = chat.record_research("检索并核对", "已取得部分资料".into());
                store.save(revision, chat).await?;
                Ok(turn)
            })
            .await
            .unwrap();

        let saved = ChatStore::new(directory.path().into())
            .load()
            .await
            .unwrap()
            .1;
        for trace in [
            turn.execution_trace.as_ref(),
            saved.history()[0].execution_trace.as_ref(),
        ] {
            let trace = trace.unwrap();
            assert_eq!(trace.steps.len(), MAX_STEPS);
            assert_eq!(trace.omitted_steps, 5);
            let failure = trace
                .steps
                .iter()
                .find(|s| s.state == StepState::Failed)
                .expect("tool failure");
            assert_eq!(failure.label, "检索第二页");
            assert!(failure.output.starts_with("文"));
            assert!(failure.output.ends_with(reason));
            assert!(trace.steps.windows(2).all(|pair| pair[0].id < pair[1].id));
        }
        assert!(console.snapshot(None)[0].output.ends_with(reason));
    }

    #[tokio::test]
    async fn concurrent_chats_and_manual_commands_have_separate_output() {
        let console = LocalConsole::default();
        let scope = Scope {
            console: &console,
            project: Some("same-project"),
        };
        let work = |label: &'static str| {
            let recorder = Recorder::new(console.clone(), Some("same-project".into()), |_| {});
            recorder.run(async move {
                let op = scope.start(Source::Research, label)?;
                tokio::task::yield_now().await;
                op.finish(Ok(label));
                Ok(Conversation::default().record_research(label, label.into()))
            })
        };
        let (a, b, _) = tokio::join!(work("first"), work("second"), async {
            scope
                .start(Source::PowerShell, "manual")
                .unwrap()
                .finish(Ok("unrelated"));
        });
        for (turn, expected) in [(a.unwrap(), "first"), (b.unwrap(), "second")] {
            let trace = turn.execution_trace.unwrap();
            assert_eq!(trace.steps.len(), 1);
            assert_eq!(trace.steps[0].label, expected);
            assert_eq!(trace.steps[0].source, Some(Source::Research));
            assert_eq!(trace.steps[0].output, expected);
            assert_eq!(trace.steps[0].state, StepState::Succeeded);
        }
        assert_eq!(console.snapshot(Some("same-project")).len(), 3);
    }

    #[tokio::test]
    async fn zero_hits_survive_the_console_event_and_history_round_trip() {
        let directory = tempfile::tempdir().unwrap();
        let store = ChatStore::new(directory.path().into());
        let console = LocalConsole::default();
        let request = Recorder::new(console.clone(), None, |_| {});
        let turn = request
            .clone()
            .run(async {
                let (revision, mut chat) = store.load().await?;
                let op = request.start(Source::Research, "PubMed MCP · 查题录")?;
                op.no_results("未找到匹配资料。");
                let turn = chat.record_research("查询文献", "未找到匹配资料。".into());
                store.save(revision, chat).await?;
                Ok(turn)
            })
            .await
            .unwrap();
        let saved = store.load().await.unwrap().1;
        let entry = &console.snapshot(None)[0];
        assert_eq!(entry.state, StepState::NoResults);
        for trace in [
            turn.execution_trace.as_ref(),
            saved.history()[0].execution_trace.as_ref(),
        ] {
            let step = serde_json::to_value(&trace.unwrap().steps[0]).unwrap();
            assert_eq!(step["source"], "research");
            assert_eq!(step["state"], "no_results");
            assert_eq!(step["output"], entry.output);
        }
    }

    #[tokio::test]
    async fn local_replies_have_a_persisted_step_and_errors_settle_live_steps() {
        let directory = tempfile::tempdir().unwrap();
        let store = ChatStore::new(directory.path().into());
        let console = LocalConsole::default();
        let trace = Recorder::new(console.clone(), None, |_| {});
        let turn = trace
            .run(async {
                let (revision, mut chat) = store.load().await?;
                let turn = chat.record_job_report("任务进度", "当前没有运行中的任务。".into());
                store.save(revision, chat).await?;
                Ok(turn)
            })
            .await
            .unwrap();
        let returned = turn.execution_trace.unwrap();
        assert_eq!(returned.steps[0].output, turn.answer);
        let reopened = ChatStore::new(directory.path().into())
            .load()
            .await
            .unwrap()
            .1;
        assert_eq!(
            reopened.history()[0]
                .execution_trace
                .as_ref()
                .unwrap()
                .steps[0]
                .id,
            returned.steps[0].id
        );
        let request = Recorder::new(console, None, |_| {});
        assert_eq!(
            request
                .clone()
                .run(async { Err("服务不可用".into()) })
                .await
                .unwrap_err(),
            "服务不可用"
        );
        let failed = request.snapshot().unwrap();
        assert_eq!(failed.steps.len(), 1);
        assert_eq!(failed.steps[0].state, StepState::Failed);
        assert_eq!(failed.steps[0].output, "服务不可用");
    }
}

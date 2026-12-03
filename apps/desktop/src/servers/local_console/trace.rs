use super::{Activity, Entry, LocalConsole, Scope, Source};
use kagent_core::chat::{
    trace::{ExecutionStep, ExecutionTrace, StepState},
    ChatTurn, Conversation,
};
use std::{
    future::Future,
    sync::{Arc, Mutex},
    time::Instant,
};

const MAX_STEPS: usize = 32;

tokio::task_local! {
    static REQUEST: Arc<Recorder>;
}

pub(crate) fn current() -> Option<Arc<Recorder>> {
    REQUEST.try_with(Arc::clone).ok()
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
}

impl Recorder {
    pub(crate) fn new(
        console: LocalConsole,
        project: Option<String>,
        notify: impl Fn(&ExecutionTrace) + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            console,
            project,
            started: Instant::now(),
            trace: Mutex::default(),
            notify: Box::new(notify),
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

    pub(super) fn observe(&self, entry: &Entry, start: bool) {
        let mut trace = self.trace.lock().unwrap();
        let step = ExecutionStep {
            id: entry.id,
            source: Some(entry.source),
            state: entry.state,
            label: entry.command.clone(),
            output: entry.output.clone(),
        };
        if start {
            if trace.steps.len() == MAX_STEPS {
                trace.omitted_steps += 1;
                let Some(old) = trace
                    .steps
                    .iter()
                    .position(|s| s.state != StepState::Running)
                else {
                    return;
                };
                trace.steps.remove(old);
            }
            trace.steps.push(step);
        } else if let Some(previous) = trace.steps.iter_mut().find(|s| s.id == step.id) {
            *previous = step;
        } else {
            return;
        }
        trace.elapsed_ms = self.started.elapsed().as_millis() as u64;
        (self.notify)(&trace);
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

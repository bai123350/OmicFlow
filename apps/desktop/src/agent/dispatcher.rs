use crate::{
    servers::ssh,
    storage::{
        chat::ChatStore,
        jobs::{Binding, Job},
    },
};
use kagent_core::{
    agent::workflow::{assess_workflow, OperationReceipt, WorkflowPlan},
    chat::ChatTurn,
    dispatch::{candidates, Assignment, JobKind, JobRequest, Target},
    monitor::FleetMonitor,
};
use std::{collections::BTreeMap, sync::Mutex, time::Duration};
use tokio::task::JoinSet;

/// The subscription that enrolled a host owns the helper path used for new jobs.
/// Accepted operations store their own binding so that reconnecting a panel
/// cannot redirect an existing job to a different helper.
#[derive(Default)]
pub struct Dispatcher {
    pub subscriptions: Mutex<BTreeMap<u64, (String, String)>>,
    scheduling: tokio::sync::Mutex<()>,
}

pub fn asks_job_report(question: &str) -> bool {
    let q = question.trim().trim_end_matches(['？', '?', '。']);
    matches!(
        q,
        "任务状态"
            | "任务进度"
            | "任务结果"
            | "查看任务进度"
            | "查看任务结果"
            | "刚才的任务完成了吗"
            | "我的任务完成了吗"
            | "刚才的任务怎么样了"
            | "刚才的任务结果"
            | "查看上次作业的输出"
            | "查看刚才的任务输出"
    )
}

pub async fn report(question: &str, store: &ChatStore) -> Result<ChatTurn, String> {
    let (revision, mut conversation) = store.load().await?;
    if let Some(turn) = conversation.replay_literature_search(question) {
        store.save(revision, conversation).await?;
        return Ok(turn);
    }
    let answer = match conversation.latest_task() {
        None => "最近的对话中没有任务分配记录。".into(),
        Some(turn) if turn.action == kagent_core::chat::Action::Research => turn.answer.clone(),
        Some(turn) => {
            let id = turn.request_id.as_deref().ok_or("缺少任务编号")?;
            let jobs = store.jobs_for_request(id.to_owned()).await?;
            let contract = store.contract(id.to_owned()).await?;
            if jobs.is_empty() && contract.is_none() {
                "上一条任务需求未派发，尚无远端作业回执。".into()
            } else {
                let (steps, hosts) = contract.unwrap_or_else(|| {
                    // v1 reserved one operation per host and only supported a single step.
                    (1, jobs.iter().map(|j| j.host.clone()).collect())
                });
                let names = hosts.iter().map(String::as_str).collect::<Vec<_>>();
                let receipts = jobs
                    .iter()
                    .map(|j| OperationReceipt {
                        step: j.step_index,
                        host: &j.host,
                        operation: &j.operation,
                        state: &j.state,
                        exit_code: j.exit_code,
                    })
                    .collect::<Vec<_>>();
                let assessment = assess_workflow(steps, &names, &receipts);
                let mut lines = vec![format!(
                    "上一条需求分配至 {} 台主机，共 {steps} 步。任务{}，已验收 {}/{} 项作业。",
                    hosts.len(),
                    assessment.phase.label(),
                    assessment.succeeded,
                    assessment.expected
                )];
                for job in jobs.iter().take(8) {
                    let state = match job.state.as_str() {
                        "queued" => "已排队",
                        "waiting" => "等待前置步骤",
                        "blocked" => "受前置失败阻止",
                        "starting" => "正在启动",
                        "running" => "运行中",
                        "succeeded" => "已完成",
                        "failed" => "失败",
                        _ => "待核对",
                    };
                    let code = job
                        .exit_code
                        .map(|n| format!("，退出码 {n}"))
                        .unwrap_or_default();
                    lines.push(format!(
                        "第 {} 步 · {} · {} · {} · {state}{code}",
                        job.step_index,
                        job.kind.label(),
                        job.host,
                        job.workdir
                    ));
                    if !job.detail.is_empty() {
                        lines.push(job.detail.chars().take(300).collect());
                    }
                    let wants_metrics = question.contains("结果")
                        && job.kind == JobKind::MetricsSummary
                        && job.state == "succeeded"
                        && job.exit_code == Some(0);
                    if (question.contains("输出") || wants_metrics) && !job.output.is_empty() {
                        let excerpt: String = job.output.chars().take(1200).collect();
                        lines.push(format!("输出摘录\n{excerpt}"));
                    }
                }
                if jobs.len() > 8 {
                    lines.push("其余作业见回执列表。".into());
                }
                lines.join("\n")
            }
        }
    };
    let turn = conversation.record_job_report(question, answer);
    store.save(revision, conversation).await?;
    Ok(turn)
}

impl Dispatcher {
    fn helpers(&self) -> BTreeMap<String, String> {
        self.subscriptions
            .lock()
            .expect("subscriptions poisoned")
            .values()
            .cloned()
            .collect()
    }

    pub async fn submit(
        &self,
        request: Result<WorkflowPlan, String>,
        id: &str,
        question: &str,
        store: &ChatStore,
        fleet: &FleetMonitor,
    ) -> Result<ChatTurn, String> {
        let _guard = self.scheduling.lock().await;
        if let Some(old) = store
            .previous_request(id.to_owned(), question.to_owned())
            .await?
        {
            return Ok(old);
        }
        let (revision, mut conversation) = store.load().await?;
        let sources = fleet.all_snapshots();
        let plan = match request {
            Ok(plan) => plan,
            Err(reason) => {
                let turn = conversation.record_assignment(id, question, reason, &[], &sources);
                return store
                    .reserve(revision, conversation, turn, String::new(), vec![], vec![])
                    .await;
            }
        };
        let mut request = plan.steps.first().ok_or("任务计划缺少步骤")?.clone();
        if plan
            .steps
            .iter()
            .any(|s| s.workdir != request.workdir || s.target != request.target)
        {
            return Err("同一任务计划必须绑定相同的工作目录与目标主机。".into());
        }
        let steps = plan.steps.iter().map(|s| s.kind).collect::<Vec<_>>();
        let counts = store.active_counts().await?;
        let selection = async {
            if request.target == Target::Focused {
                let name = conversation
                    .dispatch_focus()
                    .ok_or("当前对话还没有选定一台服务器，请给出主机名。")?;
                request.target = Target::Host(name.to_owned());
            }
            let ranked = candidates(&request, &sources, &counts)?;
            let bindings = preflight(&request, &steps, ranked, &self.helpers()).await?;
            // Enrollment or the freshness of a sample can change during SSH.
            let latest = candidates(&request, &fleet.all_snapshots(), &counts)?;
            let helpers = self.helpers();
            if (request.target == Target::All && latest.len() != bindings.len())
                || bindings.iter().any(|b| {
                    helpers.get(&b.host) != Some(&b.helper)
                        || !latest.iter().any(|a| a.host == b.host)
                })
            {
                return Err("预检期间主机配置或采样状态发生变化，本轮未派发，请重试。".into());
            }
            Ok::<_, String>(bindings)
        }
        .await;
        let (answer, bindings) = match selection {
            Ok(bindings) => {
                let mut lines = vec![format!(
                    "已将{}加入作业队列，工作目录 {}。",
                    steps
                        .iter()
                        .map(|k| k.label())
                        .collect::<Vec<_>>()
                        .join(" → "),
                    request.workdir
                )];
                if steps.len() > 1 {
                    lines.push("每一步在全部目标主机正常退出后才启动下一步。".into());
                }
                lines.extend(
                    bindings
                        .iter()
                        .map(|b| format!("{} · {}", b.host, b.reason)),
                );
                (lines.join("\n"), bindings)
            }
            Err(message) => (message, Vec::new()),
        };
        let names = bindings.iter().map(|b| b.host.clone()).collect::<Vec<_>>();
        let turn = conversation.record_assignment(id, question, answer, &names, &sources);
        store
            .reserve(
                revision,
                conversation,
                turn,
                request.workdir,
                steps,
                bindings,
            )
            .await
    }
}

async fn check(
    assignment: Assignment,
    helper: Option<String>,
    request: &JobRequest,
    steps: &[JobKind],
) -> Result<Binding, String> {
    let helper = helper.ok_or_else(|| format!("{} 缺少已登记的作业辅助程序", assignment.host))?;
    let mut fingerprint = None;
    let mut checked = Vec::new();
    for kind in steps {
        if checked.contains(kind) {
            continue;
        }
        let observed = ssh::preflight(&assignment.host, &helper, &request.workdir, *kind)
            .await
            .map_err(|e| format!("{} · {e}", assignment.host))?;
        if fingerprint.as_ref().is_some_and(|first| first != &observed) {
            return Err(format!(
                "{} 预检期间主机或目录绑定发生变化。",
                assignment.host
            ));
        }
        fingerprint = Some(observed);
        checked.push(*kind);
    }
    Ok(Binding {
        host: assignment.host,
        reason: assignment.reason,
        helper,
        fingerprint: fingerprint.ok_or("任务计划缺少步骤")?,
    })
}

async fn preflight(
    request: &JobRequest,
    steps: &[JobKind],
    ranked: Vec<Assignment>,
    helpers: &BTreeMap<String, String>,
) -> Result<Vec<Binding>, String> {
    if request.target == Target::Auto {
        let mut reasons = Vec::new();
        for candidate in ranked {
            let helper = helpers.get(&candidate.host).cloned();
            let result = check(candidate, helper, request, steps).await;
            match result {
                Ok(ok) => return Ok(vec![ok]),
                Err(reason) => reasons.push(reason),
            }
        }
        return Err(format!(
            "没有主机通过目录及依赖预检，本轮未派发。\n{}",
            reasons.join("\n")
        ));
    }
    let mut checks = JoinSet::new();
    let mut checked = Vec::new();
    for candidate in ranked {
        let helper = helpers.get(&candidate.host).cloned();
        let request = request.clone();
        let steps = steps.to_vec();
        checks.spawn(async move { check(candidate, helper, &request, &steps).await });
        if checks.len() == 8 {
            checked.push(
                checks
                    .join_next()
                    .await
                    .unwrap()
                    .map_err(|e| e.to_string())??,
            );
        }
    }
    while let Some(result) = checks.join_next().await {
        checked.push(result.map_err(|e| e.to_string())??);
    }
    checked.sort_by(|a, b| a.host.cmp(&b.host));
    Ok(checked)
}

async fn advance(
    store: ChatStore,
    mut job: Job,
    backend: &impl kagent_core::agent::execution::JobBackend,
) -> Result<(), String> {
    use kagent_core::agent::execution::{
        next_action, DispatchError, NextAction, OperationRef, PersistedIntent, Progress,
    };

    let action = next_action(&job.state);
    if action == NextAction::Idle {
        return Ok(());
    }
    let operation = OperationRef {
        id: &job.operation,
        host: &job.host,
        helper: &job.helper,
    };
    if action == NextAction::ClaimAndDispatch {
        if !store.claim(job.operation.clone()).await? {
            return Ok(());
        }
        job.version += 1;
        let intent = PersistedIntent {
            operation,
            workdir: &job.workdir,
            kind: job.kind,
            fingerprint: &job.fingerprint,
        };
        if let Err(e) = backend
            .dispatch(&intent)
            .await
            .and_then(|receipt| receipt.verify(operation.id))
        {
            return match e {
                DispatchError::Rejected(reason) => store.reject(job.operation, reason).await,
                DispatchError::Unknown(reason) => {
                    store
                        .observed(job, "unknown".into(), reason, None, None)
                        .await
                }
            };
        }
    }
    // A durable starting record is only observed after a restart. An SSH
    // timeout can occur after acceptance; re-dispatch would be ambiguous.
    match backend.observe(&operation).await {
        Ok(obs) => {
            let detail = if obs.progress == Progress::Unknown {
                "尚无可确认的远端回执"
            } else {
                ""
            };
            let output = if obs.progress == Progress::Unknown && obs.output.is_empty() {
                None
            } else {
                Some(obs.output)
            };
            let (state, code) = obs.progress.state_and_exit();
            store
                .observed(job, state.into(), detail.into(), output, code)
                .await
        }
        Err(e) => {
            store
                .observed(job, "unknown".into(), e.to_string(), None, None)
                .await
        }
    }
}

pub async fn run_worker(store: ChatStore) {
    loop {
        match store.jobs(true).await {
            Ok(jobs) => {
                let mut tasks = JoinSet::new();
                let mut pending = jobs.into_iter();
                loop {
                    while tasks.len() < 8 {
                        let Some(job) = pending.next() else {
                            break;
                        };
                        tasks.spawn(advance(store.clone(), job, &ssh::SshTmux));
                    }
                    match tasks.join_next().await {
                        Some(Ok(Ok(()))) => (),
                        Some(Ok(Err(e))) => eprintln!("更新作业记录失败：{e}"),
                        Some(Err(e)) => eprintln!("作业观察中断：{e}"),
                        None => break,
                    }
                }
            }
            Err(e) => eprintln!("读取作业队列失败：{e}"),
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kagent_core::agent::execution::{
        DispatchError, JobBackend, JobObservation, OperationRef, PersistedIntent, Progress,
        QueryError, Receipt,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn a_job_status_followup_reads_its_receipt_without_dispatching_new_work() {
        assert!(asks_job_report("刚才的任务完成了吗？"));
        assert!(asks_job_report("查看上次作业的输出"));
        assert!(!asks_job_report("如果任务完成了就运行另一个作业"));
    }

    enum LaunchScenario {
        LostAcknowledgment,
        Rejected,
        WrongReceipt,
    }

    struct FakeBackend {
        scenario: LaunchScenario,
        id: String,
        starts: AtomicUsize,
        reads: AtomicUsize,
    }

    impl JobBackend for FakeBackend {
        async fn dispatch(&self, intent: &PersistedIntent<'_>) -> Result<Receipt, DispatchError> {
            assert_eq!(intent.operation.id, self.id);
            assert_eq!(intent.workdir, "/work");
            assert_eq!(intent.fingerprint, "0".repeat(64));
            self.starts.fetch_add(1, Ordering::SeqCst);
            match self.scenario {
                LaunchScenario::LostAcknowledgment => Err(DispatchError::Unknown("断线".into())),
                LaunchScenario::Rejected => Err(DispatchError::Rejected("目录变更".into())),
                LaunchScenario::WrongReceipt => Ok(Receipt {
                    operation_id: "unrelated".into(),
                    session: "kagent-unrelated".into(),
                    reused: false,
                }),
            }
        }

        async fn observe(&self, op: &OperationRef<'_>) -> Result<JobObservation, QueryError> {
            assert_eq!(
                (op.host, op.helper, op.id),
                ("node-a", "/opt/helper", self.id.as_str())
            );
            match self.reads.fetch_add(1, Ordering::SeqCst) {
                0 => Err(QueryError::Unavailable("SSH 断开".into())),
                _ => Ok(JobObservation {
                    progress: Progress::Succeeded,
                    output: "done".into(),
                }),
            }
        }
    }

    async fn reserved(scenario: LaunchScenario) -> (tempfile::TempDir, ChatStore, FakeBackend) {
        let tmp = tempfile::tempdir().unwrap();
        let store = ChatStore::new(tmp.path().into());
        let (rev, mut convo) = store.load().await.unwrap();
        let turn = convo.record_assignment(
            "r",
            "在 /work 做目录巡检",
            "已排队".into(),
            &[],
            &BTreeMap::new(),
        );
        let binding = Binding {
            host: "node-a".into(),
            helper: "/opt/helper".into(),
            fingerprint: "0".repeat(64),
            reason: "ok".into(),
        };
        store
            .reserve(
                rev,
                convo,
                turn,
                "/work".into(),
                vec![JobKind::Directory],
                vec![binding],
            )
            .await
            .unwrap();
        let job = load_one(&store).await;
        (
            tmp,
            store,
            FakeBackend {
                scenario,
                id: job.operation,
                starts: 0.into(),
                reads: 0.into(),
            },
        )
    }

    async fn load_one(store: &ChatStore) -> Job {
        store
            .jobs_for_request("r".into())
            .await
            .unwrap()
            .pop()
            .unwrap()
    }

    #[tokio::test]
    async fn uncertain_dispatch_reopens_the_same_operation_without_starting_again() {
        for scenario in [
            LaunchScenario::LostAcknowledgment,
            LaunchScenario::WrongReceipt,
        ] {
            let (tmp, store, backend) = reserved(scenario).await;
            advance(store.clone(), load_one(&store).await, &backend)
                .await
                .unwrap();
            assert_eq!(load_one(&store).await.state, "unknown");
            let reopened = ChatStore::new(tmp.path().into());
            for state in ["unknown", "succeeded", "succeeded"] {
                advance(reopened.clone(), load_one(&reopened).await, &backend)
                    .await
                    .unwrap();
                assert_eq!(load_one(&reopened).await.state, state);
            }
            assert_eq!(backend.starts.load(Ordering::SeqCst), 1);
            assert_eq!(backend.reads.load(Ordering::SeqCst), 2);
            assert_eq!(load_one(&reopened).await.output, "done");
        }
    }

    #[tokio::test]
    async fn durable_starting_row_and_definitive_rejection_never_dispatch_on_recovery() {
        let (tmp, store, backend) = reserved(LaunchScenario::Rejected).await;
        let stale = load_one(&store).await;
        advance(store.clone(), load_one(&store).await, &backend)
            .await
            .unwrap();
        let reopened = ChatStore::new(tmp.path().into());
        advance(reopened.clone(), stale, &backend).await.unwrap();
        advance(reopened.clone(), load_one(&reopened).await, &backend)
            .await
            .unwrap();
        assert_eq!(load_one(&reopened).await.state, "failed");
        assert_eq!(backend.starts.load(Ordering::SeqCst), 1);
        assert_eq!(backend.reads.load(Ordering::SeqCst), 0);

        let (tmp, store, backend) = reserved(LaunchScenario::LostAcknowledgment).await;
        assert!(store.claim(backend.id.clone()).await.unwrap());
        let reopened = ChatStore::new(tmp.path().into());
        advance(reopened.clone(), load_one(&reopened).await, &backend)
            .await
            .unwrap();
        assert_eq!(load_one(&reopened).await.state, "unknown");
        assert_eq!(backend.starts.load(Ordering::SeqCst), 0);
        assert_eq!(backend.reads.load(Ordering::SeqCst), 1);
    }
}

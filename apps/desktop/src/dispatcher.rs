use crate::{
    chat_store::ChatStore,
    job_store::{Binding, Job},
    snapshot,
};
use kagent_core::{
    chat::ChatTurn,
    dispatch::{candidates, Assignment, JobRequest, Target},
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
    let latest = conversation
        .history()
        .iter()
        .rev()
        .find_map(|turn| turn.request_id.as_deref());
    let answer = match latest {
        None => "最近的对话中没有任务分配记录。".into(),
        Some(id) => {
            let jobs = store.jobs_for_request(id.to_owned()).await?;
            if jobs.is_empty() {
                "上一条任务需求未派发，尚无远端作业回执。".into()
            } else {
                let mut lines = vec![format!("上一条需求分配至 {} 台主机。", jobs.len())];
                for job in jobs.iter().take(8) {
                    let state = match job.state.as_str() {
                        "queued" => "已排队",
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
                    lines.push(format!("{} · {} · {state}{code}", job.host, job.workdir));
                    if !job.detail.is_empty() {
                        lines.push(job.detail.chars().take(300).collect());
                    }
                    if question.contains("输出") && !job.output.is_empty() {
                        lines.push(job.output.chars().take(1200).collect());
                    }
                }
                if jobs.len() > 8 {
                    lines.push("其余主机见作业回执列表。".into());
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
        request: Result<JobRequest, String>,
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
        let mut request = match request {
            Ok(request) => request,
            Err(reason) => {
                let turn = conversation.record_assignment(id, question, reason, &[], &sources);
                store.save(revision, conversation).await?;
                return Ok(turn);
            }
        };
        let counts = store.active_counts().await?;
        let selection = async {
            if request.target == Target::Focused {
                let name = conversation
                    .dispatch_focus()
                    .ok_or("当前对话还没有选定一台服务器，请给出主机名。")?;
                request.target = Target::Host(name.to_owned());
            }
            let ranked = candidates(&request, &sources, &counts)?;
            let bindings = preflight(&request, ranked, &self.helpers()).await?;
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
                    request.kind.label(),
                    request.workdir
                )];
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
                request.kind,
                bindings,
            )
            .await
    }
}

async fn check(
    assignment: Assignment,
    helper: Option<String>,
    request: &JobRequest,
) -> Result<Binding, String> {
    let helper = helper.ok_or_else(|| format!("{} 缺少已登记的作业辅助程序", assignment.host))?;
    let fingerprint =
        snapshot::preflight(&assignment.host, &helper, &request.workdir, request.kind)
            .await
            .map_err(|e| format!("{} · {e}", assignment.host))?;
    Ok(Binding {
        host: assignment.host,
        reason: assignment.reason,
        helper,
        fingerprint,
    })
}

async fn preflight(
    request: &JobRequest,
    ranked: Vec<Assignment>,
    helpers: &BTreeMap<String, String>,
) -> Result<Vec<Binding>, String> {
    if request.target == Target::Auto {
        let mut reasons = Vec::new();
        for candidate in ranked {
            let helper = helpers.get(&candidate.host).cloned();
            let result = check(candidate, helper, request).await;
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
        checks.spawn(async move { check(candidate, helper, &request).await });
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

async fn advance(store: ChatStore, mut job: Job) -> Result<(), String> {
    if job.state == "queued" {
        if !store.claim(job.operation.clone()).await? {
            return Ok(());
        }
        job.version += 1;
        if let Err(e) = snapshot::start_job(
            &job.host,
            &job.helper,
            &job.workdir,
            job.kind,
            &job.operation,
            &job.fingerprint,
        )
        .await
        {
            return match e {
                snapshot::StartError::Rejected(reason) => store.reject(job.operation, reason).await,
                snapshot::StartError::Unknown(reason) => {
                    store
                        .observed(job, "unknown".into(), reason, None, None)
                        .await
                }
            };
        }
    }
    // A durable starting record is only observed after a restart. An SSH
    // timeout can occur after acceptance; re-dispatch would be ambiguous.
    match snapshot::job_status(&job.host, &job.helper, &job.operation).await {
        Ok(obs) => {
            let detail = if obs.phase == "unknown" {
                "尚无可确认的远端回执"
            } else {
                ""
            };
            let output = if obs.phase == "unknown" && obs.output.is_empty() {
                None
            } else {
                Some(obs.output)
            };
            store
                .observed(job, obs.phase, detail.into(), output, obs.exit_code)
                .await
        }
        Err(e) => store.observed(job, "unknown".into(), e, None, None).await,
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
                        tasks.spawn(advance(store.clone(), job));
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

    #[test]
    fn a_job_status_followup_reads_its_receipt_without_dispatching_new_work() {
        assert!(asks_job_report("刚才的任务完成了吗？"));
        assert!(asks_job_report("查看上次作业的输出"));
        assert!(!asks_job_report("如果任务完成了就运行另一个作业"));
    }
}

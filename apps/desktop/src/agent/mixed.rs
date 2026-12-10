//! Drive independent research branches. Remote execution remains owned by the tmux job worker.
use super::dispatcher::Dispatcher;
use crate::storage::workers::Queue;
use crate::{
    research,
    servers::{
        local_console::{LocalConsole, Scope, Source},
        ssh,
    },
    storage::{chat::ChatStore, jobs::Binding, mixed::MixedWork},
};
use kagent_core::{
    dispatch::{candidates, JobKind, JobRequest, Target},
    monitor::FleetMonitor,
};
use std::{collections::BTreeMap, future::Future, sync::Arc};
use tauri::{AppHandle, Manager};
use tokio::task::JoinSet;

pub(super) trait ResearchIo: Sync + Send + 'static {
    fn bibliography(
        &self,
        work: &MixedWork,
        store: &ChatStore,
    ) -> impl Future<Output = Result<String, String>> + Send;
    fn preflight(&self, work: &MixedWork) -> impl Future<Output = Result<Binding, String>> + Send;
}

struct DesktopIo(AppHandle);

impl DesktopIo {
    fn eligible(&self, work: &MixedWork, request: &JobRequest) -> Result<(), String> {
        let registered = self.0.state::<Dispatcher>().helpers();
        match registered.get(&work.host) {
            None => return Err(format!("等待已登记的 {} 重新连接。", work.host)),
            Some(helper) if helper != &work.helper => {
                return Err(format!(
                    "{} 的辅助程序与计划绑定不同，等待恢复原配置。",
                    work.host
                ))
            }
            _ => (),
        }
        let snapshot = self.0.state::<FleetMonitor>().all_snapshots();
        // A fixed host is checked for eligibility without ranking it against the fleet.
        candidates(request, &snapshot, &BTreeMap::new()).map(|_| ())
    }
}

impl ResearchIo for DesktopIo {
    async fn bibliography(&self, work: &MixedWork, store: &ChatStore) -> Result<String, String> {
        let console = self.0.state::<LocalConsole>();
        let scope = Scope {
            console: &console,
            project: (!work.project.is_empty()).then_some(work.project.as_str()),
        };
        let activity = scope.start(
            Source::Research,
            &format!("Crossref · 检索书目「{}」", work.topic),
        )?;
        let result = research::plan_bibliography(&work.topic, store).await;
        activity.finish(result.as_deref().map_err(String::as_str));
        result
    }

    async fn preflight(&self, work: &MixedWork) -> Result<Binding, String> {
        let request = JobRequest {
            workdir: work.workdir.clone(),
            target: Target::Host(work.host.clone()),
            kind: JobKind::MetricsSummary,
        };
        self.eligible(work, &request)?;
        let fingerprint =
            ssh::preflight(&work.host, &work.helper, &work.workdir, request.kind).await?;
        self.eligible(work, &request)?;
        Ok(Binding {
            fingerprint,
            helper: work.helper.clone(),
            host: work.host.clone(),
            reason: "指定主机采样正常，已核对实验目录并确认 metrics.csv 可读。".into(),
        })
    }
}

async fn advance(store: ChatStore, work: MixedWork, io: &impl ResearchIo) -> Result<(), String> {
    let id = work.plan_id.clone();
    let ordinal = work.ordinal;
    match work.kind.as_str() {
        "literature" => {
            if let Some(token) = store.mixed_claim_local(id.clone(), ordinal).await? {
                let result = io.bibliography(&work, &store).await;
                store.mixed_local_result(id, ordinal, token, result).await?;
            }
        }
        "metrics" => match io.preflight(&work).await {
            Ok(binding) => {
                store.mixed_remote_ready(id, ordinal, binding).await?;
            }
            Err(reason) => store.mixed_remote_wait(id, ordinal, reason).await?,
        },
        _ => return Err(format!("无法处理研究步骤类型 {}", work.kind)),
    }
    Ok(())
}

pub(super) async fn tick(store: &ChatStore, io: &Arc<impl ResearchIo>) -> Result<(), String> {
    let mut pending = store.mixed_pending().await?.into_iter();
    let mut tasks = JoinSet::new();
    loop {
        while tasks.len() < 8 {
            let Some(work) = pending.next() else { break };
            let store = store.clone();
            let io = Arc::clone(io);
            tasks.spawn(async move { advance(store, work, io.as_ref()).await });
        }
        match tasks.join_next().await {
            Some(Ok(Ok(()))) => (),
            Some(Ok(Err(err))) => eprintln!("更新研究步骤失败：{err}"),
            Some(Err(err)) => eprintln!("研究步骤中断：{err}"),
            None => return Ok(()),
        }
    }
}

pub(crate) async fn run_worker(app: AppHandle, store: ChatStore) {
    let io = Arc::new(DesktopIo(app));
    let mut changed = store.work_changed.subscribe();
    loop {
        changed.borrow_and_update();
        if let Err(err) = tick(&store, &io).await {
            eprintln!("读取研究计划失败：{err}");
        }
        Queue::Mixed.wait(&store, &mut changed).await;
    }
}

#[cfg(test)]
mod tests;

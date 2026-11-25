use crate::{
    servers::ssh,
    storage::{chat::ChatStore, evidence::JobEvidence, jobs::Job},
};
use kagent_core::chat::{Action, ChatTurn, Conversation};

#[derive(Debug, PartialEq)]
enum Scope<'a> {
    Batch,
    Focus,
    Host(&'a str),
}

fn scope(question: &str) -> Option<Scope<'_>> {
    let q = question
        .trim()
        .trim_end_matches(['？', '?', '。'])
        .trim_end();
    let q = q.strip_prefix("请问").unwrap_or(q).trim_start();
    let subject = [
        "为什么报错",
        "为什么失败",
        "为什么会报错",
        "为什么会失败",
        "报了什么错",
        "报错原因是什么",
        "失败原因是什么",
    ]
    .iter()
    .find_map(|suffix| q.strip_suffix(suffix))?
    .trim_end();
    let mut name = subject;
    // Both “node-a 刚才的任务” and “node-a 的任务刚才” refer to the
    // same bound operation in the most recent request.
    for _ in 0..4 {
        match [
            "的任务",
            "的作业",
            "任务",
            "作业",
            "上次",
            "刚才",
            "刚刚",
            "上一个",
            "上一批",
            "的",
        ]
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        {
            Some(prefix) => name = prefix.trim_end(),
            None => break,
        }
    }
    match name {
        "" => Some(Scope::Batch),
        "它" | "这台" | "这台服务器" | "这台主机" | "刚才那台" => {
            Some(Scope::Focus)
        }
        _ => {
            let host = name
                .strip_prefix("主机")
                .or_else(|| name.strip_prefix("服务器"))
                .unwrap_or(name)
                .trim_start();
            (host == kagent_core::agent::node::LOCAL_WINDOWS || ssh::validate_host(host).is_ok())
                .then_some(Scope::Host(host))
        }
    }
}

pub fn is_diagnosis(question: &str) -> bool {
    scope(question).is_some()
}

fn targets<'a>(
    scope: Scope<'_>,
    conversation: &Conversation,
    jobs: &'a [Job],
) -> Result<Vec<&'a Job>, String> {
    if jobs.is_empty() {
        return Err("上一条任务需求未派发，没有作业记录可供诊断。".into());
    }
    let name = match scope {
        Scope::Batch => return Ok(jobs.iter().collect()),
        Scope::Host(name) => Some(name),
        Scope::Focus => conversation.dispatch_focus().or_else(|| {
            let last = conversation.history().last()?;
            if last.action != Action::JobReport {
                return None;
            }
            if let Some(Scope::Host(name)) = self::scope(&last.user) {
                return Some(name);
            }
            jobs.iter()
                .all(|j| j.host == jobs[0].host)
                .then(|| jobs[0].host.as_str())
        }),
    };
    let Some(name) = name else {
        let names = jobs
            .iter()
            .take(12)
            .map(|j| j.host.as_str())
            .collect::<Vec<_>>()
            .join("、");
        return Err(format!(
            "请指定要诊断的主机。上一批任务的主机包括 {names}。"
        ));
    };
    let selected: Vec<_> = jobs.iter().filter(|j| j.host == name).collect();
    if selected.is_empty() {
        return Err(format!(
            "上一批任务没有分配给 {name}。可以从对应任务回执展开“关键输出证据”。"
        ));
    }
    Ok(selected)
}

fn summarize(job: &Job, evidence: &JobEvidence) -> String {
    let state = match job.state.as_str() {
        "succeeded" => "已完成",
        "failed" => "失败",
        "waiting" => "等待前置步骤",
        "blocked" => "前置步骤失败，未启动",
        "queued" => "已排队",
        "starting" => "正在启动",
        "running" => "运行中",
        _ => "待核对",
    };
    let code = job
        .exit_code
        .map(|v| format!("，退出码 {v}"))
        .unwrap_or_default();
    let mut lines = vec![
        format!(
            "{} · {} · {} · {state}{code}",
            job.host,
            job.kind.label(),
            job.workdir
        ),
        format!(
            "步骤 {}/{} · 作业 {}",
            job.step_index, job.step_count, job.operation
        ),
    ];
    if !job.detail.is_empty() {
        lines.push(format!("回执说明：{}", job.detail));
    }
    let progress = match evidence.status.as_str() {
        "pending" => "等待采集",
        "tracking" => "采集中",
        "complete" => "采集完成",
        _ => "暂时无法读取",
    };
    lines.push(format!(
        "关键输出{progress}，已保留 {} 条。",
        evidence.findings.len()
    ));
    if !evidence.detail.is_empty() {
        lines.push(evidence.detail.clone());
    }
    if evidence.dropped > 0 {
        lines.push(format!("中段已省略 {} 条。", evidence.dropped));
    }
    // Prioritize explicit error text over warnings and generic stderr when
    // selecting excerpts. Classification alone cannot prove causality.
    let mut shown = evidence.findings.iter().rev().collect::<Vec<_>>();
    shown.sort_by_key(|item| match item.kind.as_str() {
        "error" => 0,
        "warning" => 1,
        _ => 2,
    });
    for item in shown.iter().take(3) {
        lines.push(format!(
            "{} 字节 [{}, {}) · {}",
            item.stream, item.offset, item.end, item.text
        ));
    }
    if !shown.is_empty() {
        if job.exit_code == Some(0) {
            lines.push("进程正常退出，以上片段是运行时记录的提示。".into());
        } else {
            let clues = shown
                .iter()
                .take(3)
                .map(|f| f.text.to_lowercase())
                .collect::<Vec<_>>();
            let check = if clues
                .iter()
                .any(|line| line.contains("permission denied") || line.contains("权限不足"))
            {
                "核对该作业执行账号对报错路径的访问权限。"
            } else if clues
                .iter()
                .any(|line| line.contains("no such file or directory"))
            {
                "核对报错路径在该主机上是否存在。"
            } else if clues
                .iter()
                .any(|line| line.contains("no space left on device"))
            {
                "核对报错路径所在文件系统的剩余容量和 inode。"
            } else {
                "结合该作业的上下文核实原因。"
            };
            lines.push(format!("排查方向：{check}"));
        }
    } else if evidence.status == "complete" && job.exit_code.is_some_and(|code| code != 0) {
        lines.push("进程返回非零退出码。关键输出中缺少能解释原因的片段。".into());
    }
    lines.join("\n")
}

async fn diagnose_plan(
    scope: Scope<'_>,
    plan: crate::storage::mixed::MixedPlan,
    store: &ChatStore,
) -> Result<String, String> {
    let jobs = store.jobs_for_request(plan.id).await?;
    let mut parts = Vec::new();
    for step in &plan.steps {
        let host = match step.kind.as_str() {
            "literature" => kagent_core::agent::node::LOCAL_WINDOWS,
            "metrics" => step.host.as_str(),
            _ => continue,
        };
        match scope {
            Scope::Host(name) if name != host => continue,
            Scope::Focus => return Ok("请指定研究计划中的主机名，或询问本机检索步骤。".into()),
            _ => (),
        }
        if let Some(job) = jobs
            .iter()
            .find(|job| Some(&job.operation) == step.operation.as_ref())
        {
            parts.push(summarize(
                job,
                &store.job_evidence(job.operation.clone()).await?,
            ));
        } else {
            let status = match step.state.as_str() {
                "waiting" => "等待执行",
                "running" => "正在执行",
                "succeeded" => "已完成",
                "failed" => "失败",
                _ => "待核对",
            };
            parts.push(
                format!(
                    "第 {} 步 · {host} · {status}\n{}",
                    step.ordinal, step.reason
                )
                .trim_end()
                .to_owned(),
            );
        }
    }
    Ok(if parts.is_empty() {
        "此主机没有参与这项研究。".into()
    } else {
        parts.join("\n\n")
    })
}

pub async fn diagnose(question: &str, store: &ChatStore) -> Result<ChatTurn, String> {
    let scope = scope(question).ok_or("请说明要诊断的任务或主机。")?;
    let (revision, mut conversation) = store.load().await?;
    let latest = conversation.latest_task();
    let answer = if let Some(id) = latest
        .filter(|turn| turn.mode == "research_plan")
        .and_then(|turn| turn.request_id.clone())
    {
        match store.mixed_plan(id).await? {
            Some(plan) => diagnose_plan(scope, plan, store).await?,
            None => "找不到上次跨节点研究计划，请在侧栏核对任务编号。".into(),
        }
    } else if let Some(local) = latest.filter(|turn| turn.action.is_local_research()) {
        let host = match scope {
            Scope::Host(name) => Some(name),
            Scope::Focus => conversation.dispatch_focus(),
            Scope::Batch => None,
        };
        match host {
            Some(name) if name != kagent_core::agent::node::LOCAL_WINDOWS => {
                format!("上一项任务由本机处理，{name} 没有参与。可从该主机的作业回执查看证据。")
            }
            _ => format!("上一项任务由本机处理。\n{}", local.answer),
        }
    } else if let Some(id) = latest.and_then(|turn| turn.request_id.as_deref()) {
        let jobs = store.jobs_for_request(id.to_owned()).await?;
        if jobs.is_empty() && store.contract(id.to_owned()).await?.is_some() {
            "发现已持久化的任务合同，缺少对应作业记录，执行结果待核对。".into()
        } else {
            match targets(scope, &conversation, &jobs) {
                Err(reason) => reason,
                Ok(selected) => {
                    let mut sections = Vec::new();
                    for job in selected.iter().take(8) {
                        let evidence = store.job_evidence(job.operation.clone()).await?;
                        sections.push(summarize(job, &evidence));
                    }
                    if selected.len() > 8 {
                        sections.push(format!(
                            "本批共 {} 项作业。其余作业可在各自的任务回执中展开证据。",
                            selected.len()
                        ));
                    }
                    sections.join("\n\n")
                }
            }
        }
    } else {
        "最近的对话中没有任务分配记录。可以从作业回执查看已保存的关键输出证据。".into()
    };
    let turn = conversation.record_job_report(question, answer);
    store.save(revision, conversation).await?;
    Ok(turn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binds_only_diagnostic_questions_to_an_exact_subject() {
        assert_eq!(scope("上次任务为什么报错？"), Some(Scope::Batch));
        assert_eq!(scope("这台刚才为什么报错？"), Some(Scope::Focus));
        assert_eq!(
            scope("主机 user@node-a 的作业刚才为什么报错"),
            Some(Scope::Host("user@node-a"))
        );
        assert!(!is_diagnosis("为什么报错，然后重启"));
        assert!(!is_diagnosis("解释为什么报错"));
    }

    #[tokio::test]
    async fn diagnosis_keeps_peer_output_separate_and_does_not_turn_a_warning_into_failure() {
        use crate::storage::jobs::Binding;
        use kagent_core::dispatch::JobKind;
        use std::collections::BTreeMap;

        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().into());
        let (rev, mut chat) = store.load().await.unwrap();
        let turn = chat.record_assignment("batch", "派发", "已排队".into(), &[], &BTreeMap::new());
        let bindings = ["node-a", "node-b"].map(|name| Binding {
            host: name.into(),
            fingerprint: "0".repeat(64),
            helper: "helper.py".into(),
            reason: "已预检".into(),
        });
        store
            .reserve(
                rev,
                chat,
                turn,
                "/project".into(),
                vec![JobKind::Directory],
                bindings.into(),
            )
            .await
            .unwrap();
        store.run(|conn| {
            conn.execute_batch(
                "UPDATE jobs SET state='succeeded',exit_code=0,version=version+1 WHERE host='node-a';
                 UPDATE jobs SET state='failed',exit_code=7,version=version+1 WHERE host='node-b';
                 UPDATE job_log_progress SET status='complete';
                 INSERT INTO job_findings(operation,stream,start_offset,end_offset,kind,excerpt)
                 SELECT operation,'stderr',90,120,'diagnostic',host || ' permission denied' FROM jobs;"
            ).map_err(|e|e.to_string())
        }).await.unwrap();
        let ambiguous = diagnose("这台刚才为什么报错？", &store).await.unwrap();
        assert!(ambiguous.answer.contains("请指定"));
        assert!(!ambiguous.answer.contains("permission denied"));
        let one = diagnose("node-a 刚才为什么报错？", &store).await.unwrap();
        assert!(one.answer.contains("进程正常退出"));
        assert!(one.answer.contains("stderr 字节 [90, 120)"));
        assert!(one.answer.contains("node-a permission denied"));
        assert!(!one.answer.contains("node-b"));
        let unavailable = diagnose("missing 刚才为什么报错？", &store).await.unwrap();
        assert!(!unavailable.answer.contains("permission denied"));
        let all = diagnose("上次任务为什么失败？", &store).await.unwrap();
        assert!(all.answer.contains("退出码 7"));
        assert!(all.answer.contains("node-b permission denied"));
        assert!(all.answer.contains("排查方向"));
        let (_, restored) = ChatStore::new(dir.path().into()).load().await.unwrap();
        assert!(!restored
            .model_context(&BTreeMap::new())
            .to_string()
            .contains("permission denied"));
    }
}

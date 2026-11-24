use crate::storage::{chat::ChatStore, jobs::Job};
use kagent_core::{
    agent::reports::{parse, Output, Query, PAGE_SIZE},
    agent::workflow::{assess_workflow, OperationReceipt},
    chat::{Action, ChatTurn},
    dispatch::JobKind,
};

const USAGE: &str =
    "输入“任务列表”查找远端任务，或输入“任务进度 编号”“任务结果 编号”。翻页时在末尾添加“第2页”。";

pub(crate) fn asks_job_report(question: &str) -> bool {
    parse(question).is_some()
}

pub(crate) async fn report(question: &str, store: &ChatStore) -> Result<ChatTurn, String> {
    let (revision, mut conversation) = store.load().await?;
    let answer = match parse(question) {
        Some(Query::Latest(output)) => {
            if let Some(turn) = conversation.replay_literature_search(question) {
                store.save(revision, conversation).await?;
                return Ok(turn);
            }
            match conversation.latest_task() {
                None => "最近的对话中没有任务分配记录。".into(),
                Some(turn) if turn.action == Action::Research => turn.answer.clone(),
                Some(turn) => {
                    let id = turn.request_id.as_deref().ok_or("缺少任务编号")?;
                    task_answer(store, id, 1, output, true).await?
                }
            }
        }
        Some(Query::List(page)) => list_answer(store, page).await?,
        Some(Query::Task { id, page, output }) => {
            task_answer(store, id, page, output, false).await?
        }
        Some(Query::Invalid) => USAGE.into(),
        None => return Err(USAGE.into()),
    };
    let turn = conversation.record_job_report(question, answer);
    store.save(revision, conversation).await?;
    Ok(turn)
}

async fn list_answer(store: &ChatStore, page: usize) -> Result<String, String> {
    let mut tasks = store
        .recent_tasks(PAGE_SIZE + 1, (page - 1) * PAGE_SIZE)
        .await?;
    if tasks.is_empty() {
        return Ok(if page == 1 {
            "当前没有可查询的远端任务。".to_owned()
        } else {
            format!("远端任务列表第 {page} 页没有记录。输入“任务列表”返回首页。")
        });
    }
    let has_more = tasks.len() > PAGE_SIZE;
    tasks.truncate(PAGE_SIZE);
    let mut lines = vec![format!("远端任务列表 · 第 {page} 页 · 按创建时间从近到远")];
    for task in tasks {
        let dir = task.workdir.as_deref().unwrap_or("多个工作目录");
        let mut state = format!("成功 {}/{}", task.succeeded, task.operation_count);
        let pending = task.operation_count - task.succeeded - task.failed - task.uncertain;
        if pending > 0 {
            state.push_str(&format!("，排队或执行中 {pending}"));
        }
        if task.failed > 0 {
            state.push_str(&format!("，失败或受阻 {}", task.failed));
        }
        if task.uncertain > 0 {
            state.push_str(&format!("，待核对 {}", task.uncertain));
        }
        lines.push(format!(
            "{} · {dir} · {} 台主机 · {} 步 · {state}",
            task.id, task.host_count, task.step_count
        ));
    }
    lines.push("输入“任务进度 编号”或“任务结果 编号”查看回执。".into());
    if has_more {
        lines.push(format!("下一页：任务列表 第{}页", page + 1));
    }
    Ok(lines.join("\n"))
}

async fn task_answer(
    store: &ChatStore,
    id: &str,
    page: usize,
    output: Output,
    latest: bool,
) -> Result<String, String> {
    let jobs = store.jobs_for_request(id.to_owned()).await?;
    let contract = store.contract(id.to_owned()).await?;
    if jobs.is_empty() && contract.is_none() {
        return Ok(if latest {
            "上一条任务需求未派发，尚无远端作业回执。".to_owned()
        } else {
            format!("没有找到编号为 {id} 的远端任务。输入“任务列表”查看现有编号。")
        });
    }
    let pages = jobs.len().div_ceil(PAGE_SIZE).max(1);
    if page > pages {
        return Ok(format!(
            "任务 {id} 共有 {pages} 页回执，请输入 1 至 {pages} 之间的页码。"
        ));
    }
    // Legacy single-step tasks have job rows but no saved contract.
    let (steps, hosts) =
        contract.unwrap_or_else(|| (1, jobs.iter().map(|j| j.host.clone()).collect()));
    let names = hosts.iter().map(String::as_str).collect::<Vec<_>>();
    let receipts = jobs
        .iter()
        .map(|job| OperationReceipt {
            step: job.step_index,
            host: &job.host,
            operation: &job.operation,
            state: &job.state,
            exit_code: job.exit_code,
        })
        .collect::<Vec<_>>();
    let assessment = assess_workflow(steps, &names, &receipts);
    let subject = if latest {
        "上一条需求".to_owned()
    } else {
        format!("任务 {id}")
    };
    let mut lines = vec![format!(
        "{subject}分配至 {} 台主机，共 {steps} 步。任务{}，已验收 {}/{} 项作业。",
        hosts.len(),
        assessment.phase.label(),
        assessment.succeeded,
        assessment.expected
    )];
    if pages > 1 {
        lines.push(format!("作业回执 · 第 {page}/{pages} 页"));
    }
    for job in jobs.iter().skip((page - 1) * PAGE_SIZE).take(PAGE_SIZE) {
        append_receipt(&mut lines, job, output);
    }
    if page < pages {
        let command = if output == Output::None {
            "任务进度"
        } else {
            "任务结果"
        };
        lines.push(format!("下一页：{command}：{id} 第{}页", page + 1));
    }
    Ok(lines.join("\n"))
}

fn append_receipt(lines: &mut Vec<String>, job: &Job, output: Output) {
    let state = match (job.state.as_str(), job.exit_code) {
        ("queued" | "pending", None) => "已排队",
        ("waiting", None) => "等待前置步骤",
        ("blocked", None) => "受前置失败阻止",
        ("starting", None) => "正在启动",
        ("running", None) => "运行中",
        ("succeeded", Some(0)) => "已完成",
        ("failed", Some(1..=255) | None) => "失败",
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
    let show_output = output == Output::All
        || (output == Output::Metrics
            && job.kind == JobKind::MetricsSummary
            && job.state == "succeeded"
            && job.exit_code == Some(0));
    if show_output && !job.output.is_empty() {
        let excerpt: String = job.output.chars().take(1200).collect();
        lines.push(format!("输出摘录\n{excerpt}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pages_list_and_receipts_without_changing_the_assessment() {
        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().into());
        store.run(|mut conn| {
            let tx = conn.transaction().unwrap();
            for n in 0..9 {
                for task in ["old/experiment".to_owned(), format!("other-{n}")] {
                    tx.execute(
                        "INSERT INTO jobs(operation,request_id,host,helper,workdir,kind,
                                          fingerprint,reason,state,exit_code,output)
                         VALUES (?1,?2,?3,'helper','/experiment',?4,'fixture','test','succeeded',0,?5)",
                        rusqlite::params![format!("{task}-{n}"), task, format!("node-{n}"),
                            serde_json::to_string(&JobKind::Directory).unwrap(), format!("file-{n}")],
                    ).unwrap();
                }
            }
            tx.commit().unwrap();
            Ok(())
        }).await.unwrap();
        let listing = report("任务列表", &store).await.unwrap().answer;
        assert!(listing.contains("任务列表 第2页"));
        assert!(!listing.contains("old/experiment"));
        let last_tasks = report("任务列表 第2页", &store).await.unwrap().answer;
        assert!(last_tasks.contains("old/experiment") && !last_tasks.contains("下一页"));

        let front = report("任务结果 old/experiment", &store)
            .await
            .unwrap()
            .answer;
        let more = "任务结果：old/experiment 第2页";
        assert!(front.contains("已验收 9/9") && front.contains(more));
        assert!(front.contains("file-7") && !front.contains("file-8"));
        let back = report(more, &store).await.unwrap().answer;
        assert!(back.contains("已验收 9/9") && back.contains("file-8"));
        assert!(!back.contains("file-7") && !back.contains("下一页"));
        assert!(report("任务进度 old/experiment 第3页", &store)
            .await
            .unwrap()
            .answer
            .contains("共有 2 页"));
    }
}

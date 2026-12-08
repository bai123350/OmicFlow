use super::{
    comparison::{MetricComparison, SplitVerification},
    read, ChatStore, PlanView,
};
use crate::projects::{
    delivery::ReportFile,
    report::{literal, Format},
    ProjectStore,
};
use crate::storage::report_exports::{ExportRequest, ExportState};
use std::fmt::Write;

/// Treat all external evidence (including titles, log excerpts and paths) as literal Markdown.
fn evidence_block(body: &mut String, text: &str) {
    for line in text.replace("\r\n", "\n").split(['\n', '\r']) {
        writeln!(body, "    {line}").unwrap();
    }
    body.push('\n');
}

fn table_cell(value: &str) -> String {
    literal(&value.replace(['\r', '\n'], " "), Format::Markdown)
}

fn write_comparison(body: &mut String, c: &MetricComparison) {
    writeln!(
        body,
        "### {} · {}\n",
        table_cell(&c.metric),
        c.status.label()
    )
    .unwrap();
    for reason in &c.reasons {
        writeln!(body, "- {}", table_cell(reason)).unwrap();
    }
    if c.split_verification != SplitVerification::DeclarationOnly {
        writeln!(
            body,
            "\n**划分文件核验 · {}**\n",
            c.split_verification.label()
        )
        .unwrap();
        body.push_str("核对对象是各节点 split.csv 中属于所选划分的样本编号集合。下表中的观测数来自指标文件，可与划分样本数不同。\n");
    }
    if let Some(verification) = c.observation_verification {
        writeln!(body, "\n**指标文件核验 · {}**\n", verification.label()).unwrap();
        body.push_str(
            "逐台核对 metrics.csv 中该指标有数值的样本编号与 split.csv 中所选划分的样本编号。\n",
        );
    }
    if let Some(verification) = c.prediction_verification {
        writeln!(body, "\n**预测文件核验 · {}**\n", verification.label()).unwrap();
        body.push_str("按样本编号对齐两份文件。predictions.csv 中预测标签与真实标签相同记为 1，不同记为 0，逐行与 metrics.csv 中的 accuracy 核对。\n");
    }
    body.push_str("\n| 步骤 | 节点 | 观测数 | 均值 | 最小值 | 最大值 | 单位 |\n|---|---|---:|---:|---:|---:|---|\n");
    for row in &c.rows {
        let host = table_cell(&row.host);
        let unit = table_cell(row.unit.as_deref().unwrap_or("—"));
        let values = match row.stats {
            Some(s) => format!("{} | {} | {} | {}", s.n, s.mean, s.min, s.max),
            None => "— | — | — | —".to_owned(),
        };
        writeln!(body, "| {} | {host} | {values} | {unit} |", row.ordinal).unwrap();
    }
    body.push('\n');
    for row in &c.rows {
        writeln!(body, "**步骤 {} 的实验记录**\n", row.ordinal).unwrap();
        let mut lines = vec![format!(
            "{} · {}/metrics.csv",
            row.host,
            row.workdir.trim_end_matches('/')
        )];
        for (label, value) in [
            ("操作编号", &row.operation),
            ("数据集", &row.dataset),
            ("数据集版本", &row.dataset_version),
            ("划分", &row.split),
            ("指标定义", &row.definition),
            ("单位", &row.unit),
            ("汇总方式", &row.aggregation),
            ("metrics.csv SHA-256", &row.metrics_sha256),
            ("experiment.json SHA-256", &row.manifest_sha256),
            ("split.csv SHA-256", &row.split_file_sha256),
            ("样本集合 SHA-256", &row.membership_sha256),
            ("指标样本集合 SHA-256", &row.observed_membership_sha256),
            ("predictions.csv SHA-256", &row.predictions_file_sha256),
        ] {
            if let Some(value) = value {
                lines.push(format!("{label} · {value}"));
            }
        }
        if let Some(count) = row.sample_count {
            lines.push(format!("划分样本数 · {count}"));
        }
        if let Some(count) = row.observed_sample_count {
            lines.push(format!("指标样本数 · {count}"));
        }
        if let (Some(checked), Some(different)) =
            (row.prediction_checked_count, row.prediction_mismatch_count)
        {
            lines.push(format!("预测核对数 · {checked}"));
            lines.push(format!("预测不符数 · {different}"));
        }
        evidence_block(body, &lines.join("\n"));
    }
}

fn markdown(plan: &PlanView) -> Result<String, String> {
    let mut body = String::from("# OmicFlow 科研报告\n\n## 研究目标\n\n");
    evidence_block(&mut body, &plan.goal);
    writeln!(
        body,
        "任务编号 · {}  \n采集与决策状态 · {}\n",
        table_cell(&plan.task_id),
        plan.phase
    )
    .unwrap();
    body.push_str("## 跨节点实验指标\n\n各行汇总对应节点的实际观测。数据集、划分和指标定义取自该次作业的实验清单。口径一致时可并列阅读描述统计，显著性与模型优劣仍需独立分析。\n\n");
    if plan.comparisons.is_empty() {
        body.push_str("计划未指定跨机核对的指标列，已采集的观测见下方运行记录。\n\n");
    }
    for c in &plan.comparisons {
        write_comparison(&mut body, c);
    }
    let overview = plan.report[..plan.receipt_start]
        .trim_end()
        .trim_end_matches("证据采集回执")
        .trim_end();
    if !overview.is_empty() {
        body.push_str("## 任务记录\n\n");
        evidence_block(&mut body, overview);
    }
    body.push_str("## 来源与运行记录\n\n");
    writeln!(body, "书目检索词 · {}\n", table_cell(&plan.topic)).unwrap();
    for step in &plan.steps {
        writeln!(body, "### 步骤 {}\n", step.ordinal).unwrap();
        let state = super::mixed::step_state_label(&step.state);
        writeln!(body, "执行状态 · {state}\n").unwrap();
        if !step.reason.is_empty() {
            evidence_block(&mut body, &step.reason);
        }
        let (trace, _) = super::super::provenance::trace(&plan.provenance, Some(step.ordinal))?;
        evidence_block(&mut body, &trace);
    }
    if !plan.source_urls.is_empty() {
        body.push_str("## 书目来源\n\n");
        for url in &plan.source_urls {
            if url.starts_with("https://doi.org/")
                && !url.contains(['<', '>', '\\'])
                && !url.chars().any(|c| c.is_control() || c.is_whitespace())
            {
                writeln!(body, "- <{url}>").unwrap();
            }
        }
    }
    Ok(body)
}

pub(super) async fn export(
    store: &ChatStore,
    projects: &ProjectStore,
    id: &str,
    project: String,
) -> Result<ReportFile, String> {
    let _session = store.session_gate.read().await;
    let plan = read(store, id).await?.ok_or("未找到该跨节点研究计划。")?;
    if plan.project != project {
        return Err("请在该研究计划所属的项目中导出报告。".into());
    }
    let body = markdown(&plan)?;
    let size = body.len() as u64;
    let file = projects.deliver(project.clone(), body).await?;
    store
        .record_workspace_report(id.into(), project, file.sha256.clone(), size)
        .await?;
    Ok(file)
}

pub(in crate::agent) async fn export_chat(
    store: &ChatStore,
    projects: &ProjectStore,
    project: Option<&str>,
    task: Option<&str>,
    question: &str,
    request: &str,
    expected_session: Option<i64>,
) -> Result<kagent_core::chat::ChatTurn, String> {
    let project = project
        .ok_or("请先打开科研项目，再导出研究报告。")?
        .to_owned();
    let request = ExportRequest {
        expected_session,
        id: request.into(),
        project: project.clone(),
        task: task.map(str::to_owned),
        question: question.into(),
    };
    match store
        .prepare_report(request.clone(), |snapshot| markdown(&super::view(snapshot)))
        .await?
    {
        ExportState::Pending { task, markdown } => {
            let file = projects.deliver(project, markdown).await?;
            let answer = format!(
                "研究报告已保存。\n任务编号：{task}\n文件：{}\nSHA-256：{}",
                file.path, file.sha256
            );
            store.finish_report(request, file.sha256, answer).await
        }
        ExportState::Delivered { turn, digest, size } => {
            projects.verify_delivery(project, digest, size).await?;
            Ok(turn)
        }
    }
}

#[cfg(test)]
mod chat_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn partial_report_preserves_missing_evidence_and_requires_the_bound_project() {
        let tmp = tempfile::tempdir().unwrap();
        let store = ChatStore::new(tmp.path().into());
        let id = "experiment-5";
        let (rev, mut chat) = store.load().await.unwrap();
        let turn = chat.record_research_plan(id, "科研计划", "已登记".into());
        store
            .reserve_mixed_with_decision(
                rev,
                chat,
                turn,
                crate::storage::mixed::ResearchPlanRegistration {
                    topic: "public query".into(),
                    goal: "描述实验\r\n![external](https://invalid.test/image)".into(),
                    project: "project-a".into(),
                    targets: vec![("node-a".into(), "/lab".into(), "tmux.py".into())],
                    config: Some((crate::models::ModelSelection::local(), 10)),
                    required_metrics: vec!["accuracy".into()],
                },
            )
            .await
            .unwrap();
        let plan = read(&store, id).await.unwrap().unwrap();
        let body = markdown(&plan).unwrap();
        assert!(body.contains("accuracy · 证据不足") && body.contains("| 2 | node-a | — |"));
        assert!(body.contains("\n    ![external]") && !body.contains("\n![external]"));
        assert!(!body.contains("- <https://"));
        let (in_chat, _) = super::super::answer(&store, id, 1).await.unwrap().unwrap();
        assert!(in_chat.contains("accuracy · 证据不足"));
        let token = store
            .mixed_claim_local(id.into(), 1)
            .await
            .unwrap()
            .unwrap();
        let bibliography = "Crossref 书目检索 · 1 条结果\n\n1. Example study\nDOI：https://doi.org/10.1234/example";
        store
            .mixed_local_result(id.into(), 1, token, Ok(bibliography.into()))
            .await
            .unwrap();
        let updated = read(&store, id).await.unwrap().unwrap();
        let cited = markdown(&updated).unwrap();
        assert!(
            cited.contains("- <https://doi.org/10.1234/example>")
                && !cited.contains("- <https://invalid")
        );
        assert_ne!(body, cited);
        let projects = ProjectStore::new(tmp.path().join("registry"));
        assert!(export(&store, &projects, id, "project-b".into())
            .await
            .err()
            .unwrap()
            .contains("所属"));
        assert!(!tmp.path().join("registry").exists());
    }
}

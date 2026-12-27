use super::DesktopAgent;
use crate::agent::experiments::hypotheses::{self, Plan};
use kagent_core::{agent::research::hypothesis_observation, chat::ChatTurn};
use std::fmt::Write;

fn baseline(question: &str) -> Result<Option<&str>, String> {
    // A numbered request must never silently select a different run.
    if ["不绑定基线", "不使用基线", "不用基线", "without a baseline"]
        .iter()
        .any(|s| question.contains(s))
    {
        return Ok(None);
    }
    for label in ["基线运行编号", "基线编号", "baseline_id"] {
        if let Some((_, rest)) = question.split_once(label) {
            let rest = rest
                .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ':' | '：' | '='));
            let id = rest
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
                .next()
                .unwrap_or("");
            return kagent_core::agent::valid_request_id(id)
                .then_some(Some(id))
                .ok_or_else(|| "请在基线编号后给出完整的实验运行 UUID。".into());
        }
    }
    Ok(Some("latest"))
}

fn summary(plan: &Plan, baseline_request: Option<&str>) -> String {
    let mut text = format!("**待解释的现象**　{}\n", plan.phenomenon);
    if let Some(id) = &plan.baseline_id {
        let source = if baseline_request == Some("latest") {
            "本会话已成功运行中最近登记的基线"
        } else {
            "指定的成功基线"
        };
        let _ = writeln!(text, "\n{source}：{id}");
    } else {
        text.push_str("\n本计划未绑定基线运行。\n");
    }
    for (i, item) in plan.explanations.iter().enumerate() {
        let _ = write!(
            text,
            "\n**候选解释 {}**　{}\n\n可检验的预测：{}\n",
            i + 1,
            item.explanation,
            item.prediction
        );
        for evidence in &item.evidence {
            let _ = writeln!(
                text,
                "\n依据 · {}（{}）：{}",
                evidence.label, evidence.reference, evidence.quote
            );
        }
    }
    if let Some(sources) = &plan.literature {
        text.push_str("\n**文献取舍**\n");
        if !sources
            .iter()
            .any(|s| s.role.is_some_and(|role| role.opposes()))
        {
            text.push_str("\n本次范围内未找到与原结论对应的反例线索。\n");
        }
        for source in sources {
            if let Some(role) = source.role {
                let _ = writeln!(
                    text,
                    "\n{} · {}（{}）",
                    role.description(),
                    source.label,
                    source.reference
                );
            }
        }
    }
    if let Some(test) = &plan.selected {
        let _ = write!(
            text,
            "\n**建议的区分实验**　{}\n\n输入：{}，登记时限：{} 秒。\n\n观测指标：{}。{}\n",
            test.recipe.name, test.input, test.timeout_seconds, test.metric, test.reason
        );
        if let Some(reading) = plan
            .alternatives
            .iter()
            .find(|a| a.name == test.recipe.name)
            .and_then(|a| a.reading.as_ref())
        {
            let _ = writeln!(
                text,
                "\n{}。同等条件下优先选登记时限较短的方案。",
                reading.description()
            );
        }
        for (key, value) in &test.params {
            let _ = writeln!(text, "\n参数 {key} = {value}");
        }
        for (i, expectation) in test.expectations.iter().enumerate() {
            let _ = writeln!(text, "\n解释 {} 的预期结果：{expectation}", i + 1);
        }
    }
    if !plan.missing.is_empty() {
        let _ = writeln!(text, "\n待补材料：{}", plan.missing.join("；"));
    }
    text.trim_end().to_owned()
}

pub(super) async fn try_plan(
    agent: &DesktopAgent<'_>,
    question: &str,
    request_id: Option<&str>,
) -> Result<Option<ChatTurn>, String> {
    let Some(phenomenon) = hypothesis_observation(question) else {
        return Ok(None);
    };
    if phenomenon.is_empty() {
        return Err(
            "请补充实际观察到的现象，例如「提出竞争假设：今年站点的平均测量值升高」。".into(),
        );
    }
    let project = agent
        .console
        .project
        .ok_or("请在科研项目的对话中生成竞争假设。")?;
    agent.projects.registered_name(project.to_owned()).await?;
    let session = agent.session_id.ok_or("请在当前项目会话中生成竞争假设。")?;
    agent.store.verify_session(Some(session)).await?;
    let id = request_id.ok_or("生成竞争假设需要有效的请求编号，请重新发送。")?;
    let (revision, mut chat) = agent.store.load().await?;
    let cached = chat
        .history()
        .iter()
        .chain(chat.latest_task())
        .find(|t| t.request_id.as_deref() == Some(id));
    if let Some(turn) = cached {
        if turn.mode != "hypothesis_plan" || turn.user != question {
            return Err("该请求编号已用于其他操作，请重新发送。".into());
        }
    }
    let base = baseline(question)?;
    let plan = hypotheses::generate(
        agent.store,
        project,
        session,
        id,
        phenomenon,
        base,
        agent.model_selection,
        hypotheses::Limits::default(),
    )
    .await?;
    if let Some(turn) = cached {
        return Ok(Some(turn.clone()));
    }
    let turn = chat.record_hypothesis_plan(&plan.plan_id, question, summary(&plan, base))?;
    agent.store.save(revision, chat).await?;
    Ok(Some(turn))
}

#[cfg(test)]
mod tests;

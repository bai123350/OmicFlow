//! Spoken turns may discuss text or read public literature. Never send a
//! transcript into the general command parser, ACP or an executable workflow.
use super::{papers, DesktopAgent};
use crate::{models, research::sources::public_query};
use kagent_core::{agent::research::PaperCommand, chat::ChatTurn};
use serde_json::json;

#[derive(PartialEq, Debug)]
enum Intent<'a> {
    Search(&'a str),
    Read,
    Continue,
    Discuss,
}
fn intent(text: &str) -> Intent<'_> {
    let s = text
        .trim()
        .trim_end_matches(['。', '!', '！', '?', '？', '.'])
        .trim();
    if [
        "继续检索",
        "接着查",
        "继续查",
        "继续搜索",
        "continue search",
        "keep searching",
    ]
    .iter()
    .any(|t| s.eq_ignore_ascii_case(t))
    {
        return Intent::Continue;
    }
    if s.ends_with("摘要") || s.eq_ignore_ascii_case("read the abstract") {
        return Intent::Read;
    }
    let clean = s.strip_prefix('请').unwrap_or(s).trim_start();
    let clean = clean.strip_prefix("帮我").unwrap_or(clean).trim_start();
    for prefix in [
        "检索文献",
        "搜索文献",
        "查文献",
        "找文献",
        "检索",
        "搜索",
        "查一下",
        "搜一下",
        "查找",
        "search for ",
        "search pubmed ",
        "find papers on ",
        "search ",
    ] {
        if clean
            .get(..prefix.len())
            .is_some_and(|t| t.eq_ignore_ascii_case(prefix))
        {
            let rest = clean[prefix.len()..].trim_start_matches(['：', ':', ' ', '，', ',']);
            return Intent::Search(
                rest.strip_suffix("的相关文献")
                    .or_else(|| rest.strip_suffix("的文献"))
                    .unwrap_or(rest)
                    .trim(),
            );
        }
    }
    Intent::Discuss
}

pub(super) async fn respond(
    agent: &DesktopAgent<'_>,
    text: &str,
    id: &str,
    voice: &str,
    read: Option<(&str, usize)>,
    cursor: Option<&str>,
) -> Result<ChatTurn, String> {
    if models::contains_provider_key(text) {
        return Err("转写包含模型凭据，已停止。".into());
    }
    match (intent(text), read, cursor) {
        (Intent::Search(q), None, None) => {
            if !public_query(q) || q.contains(['\n', '\r', '；', ';']) {
                return Err("请在“检索文献”后说出简短的公开关键词。".into());
            }
            papers::handle(agent, text, Some(id), PaperCommand::PubMedSearch(q)).await
        }
        (Intent::Continue, None, Some(source)) => {
            agent
                .continue_from_receipt("继续检索", Some(id), source)
                .await
        }
        (Intent::Read, Some((source, n)), None) if n > 0 => {
            agent
                .read_from_bibliography(&format!("读第 {n} 篇的摘要"), Some(id), source)
                .await
        }
        (Intent::Discuss, None, None) => {
            let (revision, mut chat) = agent.store.load().await?;
            let binding = json!(["spoken", agent.console.project, voice]).to_string();
            let recent: Vec<_> = chat
                .history()
                .iter()
                .rev()
                .filter(|t| {
                    t.mode == "voice_discussion"
                        && t.request_id.as_deref().and_then(|i| chat.review_binding(i))
                            == Some(binding.as_str())
                })
                .take(3)
                .map(|t| {
                    json!({"user":t.user,"answer":t.answer.chars().take(500).collect::<String>()})
                })
                .collect();
            let model = agent.store.model_for_turn(agent.model_selection).await?;
            let answer = if model.provider == models::catalog::ModelProvider::Local {
                "当前没有可用的对话模型。你可以直接说“讲结论”“看分析结果”或“检索文献”加公开关键词。"
                    .to_owned()
            } else {
                let answer = models::run_text_task(
                    &model,
                    text,
                    "这是语音讨论。使用提问语言，简短解释思路或术语。历史讨论只用于理解指代。没有文献或实验回执，不能断言研究结论、编造来源和数值，也不能声称执行了任何操作。需要证据时建议说“讲结论”或“检索文献”加公开关键词。",
                    json!({"recent_newest_first":recent}),
                    || {},
                ).await?;
                format!("讨论建议（未核验）\n{answer}")
            };
            let turn = chat.record_spoken_discussion(id, binding, text, answer);
            agent.store.save(revision, chat).await?;
            Ok(turn)
        }
        _ => Err("未能唯一定位对应的文献或检索回执。".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn speech_has_a_closed_set_of_research_actions() {
        assert_eq!(
            intent("请帮我搜索文献：睡眠质量。"),
            Intent::Search("睡眠质量")
        );
        assert_eq!(intent("Search for sleep."), Intent::Search("sleep"));
        assert_eq!(intent("继续检索"), Intent::Continue);
        assert_eq!(intent("读第十二篇摘要"), Intent::Read);
        for s in [
            "取消任务 1",
            "运行实验 {}",
            "实验结果 123",
            "不要搜索这个主题",
            "PowerShell",
            "继续播报",
        ] {
            assert_eq!(intent(s), Intent::Discuss);
        }
    }
}

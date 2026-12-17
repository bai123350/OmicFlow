//! A network restriction belongs to the current turn, independent of its
//! topic or the route that eventually handles it. Only local intent parsers
//! see the request without that restriction. Receipts keep the original text.
pub(super) const OFFLINE_MESSAGE: &str =
    "本次未联网。公开检索和在线模型不可用，可以从已保存的结果提取链接、查看数据集介绍或整理书目。";

pub(super) struct TurnInput<'a> {
    pub question: &'a str,
    local_intent: Option<String>,
}

impl<'a> TurnInput<'a> {
    pub fn new(question: &'a str) -> Self {
        let text = question.to_ascii_lowercase();
        let restriction = [
            "不要联网",
            "禁止联网",
            "不用联网",
            "无需联网",
            "不需要联网",
            "不必联网",
            "不得联网",
            "不许联网",
            "不要访问网络",
            "不要再联网",
            "别再联网",
            "别联网",
            "不联网",
            "勿联网",
            "仅本地",
            "仅在本地",
            "只在本地",
            "只查本地",
            "offline only",
            "stay offline",
            "do not go online",
            "don't go online",
            "don’t go online",
            "do not access the internet",
            "without internet access",
            "no internet access",
        ]
        .into_iter()
        .find(|phrase| text.contains(phrase))
        .or_else(|| offline_modifier(&text));
        let local_intent = restriction.map(|phrase| {
            let stripped = text.replace(phrase, "");
            stripped
                .trim_matches(|c: char| c.is_whitespace() || "，,。；;：:".contains(c))
                .to_owned()
        });
        Self {
            question,
            local_intent,
        }
    }

    pub fn intent(&self) -> &str {
        self.local_intent.as_deref().unwrap_or(self.question)
    }

    pub fn offline(&self) -> bool {
        self.local_intent.is_some()
    }
}

pub(crate) fn require_online(question: &str) -> Result<(), String> {
    if TurnInput::new(question).offline() {
        return Err(OFFLINE_MESSAGE.into());
    }
    Ok(())
}

// A subject such as “离线强化学习” or “offline RL” is not an instruction.
fn offline_modifier(text: &str) -> Option<&'static str> {
    ["离线", "offline"].into_iter().find(|word| {
        text.match_indices(word).any(|(i, found)| {
            let rest = text[i + found.len()..].trim_start();
            rest.is_empty()
                || rest.starts_with(['，', ',', '。', '.', '；', ';', '：', ':', '!', '！'])
                || "请 帮我 把 将 查 搜 检索 介绍 说明 解释 逐 分别 比较 对比 分析 总结 汇总 提取 给我 回答 处理 模式 操作 完成 describe explain summarize summarise compare list show"
                    .split_whitespace()
                    .any(|action| rest.starts_with(action))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_only_is_independent_of_the_task_and_does_not_negate_other_requests() {
        for question in [
            "不要联网，比较一下这些的用途",
            "别联网，继续检索",
            "无需联网，逐条介绍这些数据集",
            "只查本地",
            "离线总结这些检索结果",
            "Offline only, list the links",
            "Summarize these articles offline.",
            "Do not go online, list the links",
            "联合检索：公开数据集，禁止联网",
            "请勿联网，沿用上一次的来源",
        ] {
            let input = TurnInput::new(question);
            assert!(require_online(question).is_err(), "{question}");
            assert_eq!(input.question, question);
            assert_ne!(input.intent(), question);
        }
        for question in [
            "不要重新检索，比较这些数据集的用途",
            "不要介绍，给我链接",
            "能联网查找吗",
            "离线强化学习和在线学习有什么区别",
            "Explain offline RL",
        ] {
            assert!(!TurnInput::new(question).offline(), "{question}");
        }
    }
}

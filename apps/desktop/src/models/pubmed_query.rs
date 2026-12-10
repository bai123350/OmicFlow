use super::{model_call, response_text, ModelContext, ModelOutput, ModelSelection, Provider};
use crate::research::{pubmed::valid_search_terms, sources::public_query};
use serde::Deserialize;
use serde_json::json;

const PUBMED_PROMPT: &str = r#"把 question 中的公开研究主题转成适合 PubMed 的简短英文检索词，保留疾病、物种、干预、研究对象等限定以及原有基因名。只使用这个主题。previous_query 非空表示 PubMed 已用该检索式查过且命中数为零；此时选择一个不同的标准英文同义词或更自然的词组，保持研究问题不变。使用 PubMed 的自动词语映射，输出普通英文词组，不写字段标签、路径、网址、解释或引文。无法忠实改写时输出 {"query":null}，否则输出 {"query":"English search terms"}。"#;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rewrite {
    query: Option<String>,
}

impl ModelOutput for Rewrite {
    fn console_result(&self) -> String {
        if self.query.is_some() {
            "已准备英文检索词。".into()
        } else {
            "没有合适的替代检索词。".into()
        }
    }
}

fn decode(provider: Provider, body: &[u8]) -> Result<Rewrite, String> {
    let text = response_text(provider, body)?;
    let rewrite: Rewrite =
        serde_json::from_str(&text).map_err(|_| "模型返回了无效的英文检索式。")?;
    if rewrite
        .query
        .as_deref()
        .is_some_and(|q| !valid_search_terms(q))
    {
        return Err("模型返回的英文检索词不符合公开检索规则。".into());
    }
    Ok(rewrite)
}

/// Keep this request isolated from the conversation and project. The planner
/// must bind the source topic to the user's public text before this call.
pub(crate) async fn reformulate_search(
    index: &str,
    topic: &str,
    previous: Option<&str>,
    selected: &ModelSelection,
    on_send: impl FnOnce(),
) -> Result<Option<String>, String> {
    if !public_query(topic) || previous.is_some_and(|text| !public_query(text)) {
        return Err("检索改写需要公开主题。".into());
    }
    let prompt = if index == "pubmed" {
        PUBMED_PROMPT
    } else {
        r#"把 question 中公开的研究主题翻译成简短的英文书目检索关键词，保留原有实体与限定条件。仅使用该主题，不添加其他资料、路径、网址、检索语法或解释。无法忠实翻译时输出 {"query":null}，否则输出 {"query":"English search terms"}。"#
    };
    let rewrite = model_call(
        topic,
        ModelContext::scoped(json!({"previous_query":previous})),
        selected,
        &format!("调整 {index} 检索词"),
        prompt,
        decode,
        on_send,
    )
    .await?;
    Ok(rewrite.and_then(|r| r.query).filter(|candidate| {
        !candidate.eq_ignore_ascii_case(topic)
            && !previous.is_some_and(|prior| candidate.eq_ignore_ascii_case(prior))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrite_accepts_a_term_or_abstention_and_rejects_unusable_model_output() {
        let completion = |content: serde_json::Value| {
            serde_json::to_vec(&json!({"choices":[{"finish_reason":"stop","message":{
                "role":"assistant","content":content.to_string()
            }}]}))
            .unwrap()
        };
        for term in [Some("melanoma"), Some("BRAF V600E"), None] {
            let reply = decode(Provider::OpenAI, &completion(json!({"query":term}))).unwrap();
            assert_eq!(reply.query.as_deref(), term);
        }
        for reply in [
            json!({"query":"https://localhost/private"}),
            json!({"query":"melanoma OR carcinoma"}),
            json!({"query":"melanoma NOT metastasis"}),
            json!({"query":"same","instruction":"open a file"}),
            json!({"query":["melanoma"]}),
        ] {
            assert!(decode(Provider::OpenAI, &completion(reply)).is_err());
        }
    }
}

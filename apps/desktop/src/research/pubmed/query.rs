use std::borrow::Cow;

#[derive(Debug, Clone)]
pub(crate) struct Query<'a> {
    original: Cow<'a, str>,
    pub(super) terms: Cow<'a, str>,
    pub(super) reformulated: bool,
}

impl<'a> Query<'a> {
    pub(crate) fn new(raw: &'a str) -> Result<Self, String> {
        let original = raw.trim();
        if original.is_empty()
            || original.chars().count() > 500
            || original.chars().any(char::is_control)
        {
            return Err("PubMed 检索词应为 1–500 个字符的单行文本。".into());
        }
        if crate::models::contains_provider_key(original) {
            return Err("请移除 PubMed 检索词中的凭据。".into());
        }
        let terms = english_terms(original)
            .map(Cow::Owned)
            .unwrap_or(Cow::Borrowed(original));
        Ok(Self {
            original: Cow::Borrowed(original),
            terms,
            reformulated: false,
        })
    }

    pub(crate) fn original(&self) -> &str {
        &self.original
    }

    pub(crate) fn terms(&self) -> &str {
        &self.terms
    }

    pub(crate) fn was_reformulated(&self) -> bool {
        self.reformulated
    }

    pub(crate) fn allows_reformulation(&self) -> bool {
        let topic = self.original();
        !topic.contains(['[', ']', '"', '“', '”', '*', ':', '/', '(', ')'])
            && !topic.split_whitespace().any(|word| {
                ["and", "or", "not"]
                    .iter()
                    .any(|op| word.eq_ignore_ascii_case(op))
            })
            && topic.chars().any(char::is_alphabetic)
            && crate::research::sources::public_query(topic)
    }

    pub(crate) fn needs_translation(&self) -> bool {
        self.terms
            .chars()
            .any(|c| !c.is_ascii() && c.is_alphabetic())
            && self.allows_reformulation()
    }

    pub(super) fn replace_terms(&mut self, terms: String) -> Result<(), String> {
        if !self.allows_reformulation() || !valid_search_terms(&terms) {
            return Err("不能将该检索式用于 PubMed 自动改写。".into());
        }
        self.terms = Cow::Owned(terms);
        self.reformulated = true;
        Ok(())
    }

    pub(super) fn into_owned(self) -> Query<'static> {
        Query {
            original: Cow::Owned(self.original.into_owned()),
            terms: Cow::Owned(self.terms.into_owned()),
            reformulated: self.reformulated,
        }
    }

    pub(crate) fn input(&self) -> String {
        if self.terms == self.original {
            format!("检索词 · {}", self.original)
        } else {
            format!("检索词 · {} → {}", self.original, self.terms)
        }
    }

    pub(crate) fn empty_message(&self) -> String {
        let suggestion = if self
            .terms
            .chars()
            .any(|ch| ('\u{3400}'..='\u{9fff}').contains(&ch))
        {
            "可提供对应的英文主题词或 MeSH 术语再检索。"
        } else {
            "可减少限定词或更换同义词再检索。"
        };
        format!("PubMed 未找到与「{}」匹配的题录。{suggestion}", self.terms)
    }
}

/// Generated terms are sent to a public index. Accept short English keyword
/// phrases (including gene/protein names), never URLs, file paths or commands.
pub(crate) fn valid_search_terms(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 256
        && raw.trim() == raw
        && raw.bytes().any(|c| c.is_ascii_alphabetic())
        && !raw
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| matches!(word, "OR" | "NOT"))
        && raw
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b' ' | b'-' | b'\'' | b','))
        && crate::research::sources::public_query(raw)
}

// Local aliases for common PubMed topics. English entry terms retain PubMed's
// automatic term mapping (https://pubmed.ncbi.nlm.nih.gov/help/#automatic-term-mapping).
// Liver Cancer and Hepatocellular Carcinoma are distinct search terms.
const DISEASES: &[(&str, &str)] = &[
    ("肝细胞癌", "hepatocellular carcinoma"),
    ("肝癌", "liver cancer"),
    ("非小细胞肺癌", "non-small cell lung cancer"),
    ("小细胞肺癌", "small cell lung cancer"),
    ("肺癌", "lung cancer"),
    ("乳腺癌", "breast cancer"),
    ("结直肠癌", "colorectal cancer"),
    ("胃癌", "gastric cancer"),
    ("胰腺癌", "pancreatic cancer"),
    ("恶性黑色素瘤", "malignant melanoma"),
    ("黑色素瘤", "melanoma"),
    ("2型糖尿病", "type 2 diabetes"),
    ("1型糖尿病", "type 1 diabetes"),
    ("糖尿病", "diabetes"),
    ("高血压", "hypertension"),
    ("阿尔茨海默病", "Alzheimer disease"),
];

const OTHER_TERMS: &[(&str, &str)] = &[
    ("免疫治疗", "immunotherapy"),
    ("靶向治疗", "targeted therapy"),
    ("放射治疗", "radiotherapy"),
    ("化疗", "chemotherapy"),
    ("生物标志物", "biomarkers"),
    ("生存分析", "survival analysis"),
    ("筛查", "screening"),
    ("诊断", "diagnosis"),
    ("预后", "prognosis"),
    ("治疗", "treatment"),
    ("睡眠", "sleep"),
    ("记忆", "memory"),
];

// A planner may select the entire sentence instead of just the public topic.
// Also return the verb when the sentence explicitly asks for papers without a quantity.
fn topic_in_request(query: &str) -> (&str, Option<&'static str>) {
    let text = query.trim_end_matches(['。', '？', '?']).trim_end();
    let polite = text.strip_prefix("请").unwrap_or(text).trim_start();
    let request = polite.strip_prefix("帮我").unwrap_or(polite).trim_start();
    let request = request.strip_prefix("继续").unwrap_or(request).trim_start();
    let verb = [
        "调研",
        "检索",
        "查找",
        "搜索",
        "查一查",
        "找一找",
        "查",
        "找",
    ]
    .into_iter()
    .find(|verb| request.starts_with(verb));
    let rest = verb
        .and_then(|verb| request.strip_prefix(verb))
        .map(str::trim_start)
        .map(|rest| rest.strip_prefix("一下").unwrap_or(rest).trim_start())
        .unwrap_or(text);
    let after_quantity = rest.strip_prefix("一些").or_else(|| {
        let (count, topic) = rest.split_once('篇')?;
        let count = count.trim_end();
        let number = !count.is_empty()
            && count.chars().all(|c| {
                c.is_ascii_digit()
                    || ('０'..='９').contains(&c)
                    || "零一二两三四五六七八九十百千万".contains(c)
            });
        (count == "几" || number).then_some(topic)
    });
    let rest = after_quantity.unwrap_or(rest).trim_start();
    let topic = rest.strip_prefix("关于").unwrap_or(rest).trim_start();
    let Some(stem) = topic
        .strip_suffix("文献")
        .or_else(|| topic.strip_suffix("论文"))
    else {
        return (topic, None);
    };
    let stem = stem.trim_end_matches('的').trim_end();
    let topic = stem
        .strip_suffix("相关")
        .unwrap_or(stem)
        .trim_end_matches('的')
        .trim_end();
    (topic, verb.filter(|_| after_quantity.is_none()))
}

/// Only an explicit request for papers on one locally recognized disease has
/// enough information to choose a public index without a routing model.
pub(crate) fn known_literature_request(question: &str) -> Option<(&str, bool)> {
    if question.chars().any(char::is_control) {
        return None;
    }
    let (topic, verb) = topic_in_request(question.trim());
    let verb = verb?;
    DISEASES
        .iter()
        .any(|&(disease, _)| disease == topic)
        .then_some((topic, verb == "调研"))
}

fn english_terms(query: &str) -> Option<String> {
    if query.is_ascii() {
        return None;
    }
    let (mut rest, _) = topic_in_request(query);
    let mut terms = Vec::new();
    while !rest.is_empty() {
        if let Some((source, english)) = DISEASES
            .iter()
            .chain(OTHER_TERMS)
            .find(|(source, _)| rest.starts_with(source))
        {
            terms.push(*english);
            rest = &rest[source.len()..];
        } else {
            // Keep English phrases and identifiers intact. A Boolean or fielded
            // expression belongs to the user and passes through as originally entered.
            let len = rest
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b' '))
                .count();
            let phrase = rest[..len].trim_end();
            if !phrase.bytes().any(|b| b.is_ascii_alphanumeric())
                || phrase.split_whitespace().any(|word| {
                    ["and", "or", "not"]
                        .iter()
                        .any(|op| word.eq_ignore_ascii_case(op))
                })
            {
                return None;
            }
            terms.push(phrase);
            rest = &rest[len..];
        }
        rest = rest.trim_start();
        if let Some(tail) = rest.strip_prefix(['和', '与', '的']) {
            rest = tail.trim_start();
            if rest.is_empty() {
                return None;
            }
        }
    }
    let english = terms.join(" AND ");
    (!english.is_empty() && english.len() <= 500).then_some(english)
}

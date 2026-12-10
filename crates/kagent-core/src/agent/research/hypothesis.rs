const CHINESE_VERBS: [&str; 6] = ["提出", "给出", "列出", "生成", "构建", "设计"];

fn strip_politeness(text: &str) -> &str {
    let mut text = text.trim();
    for prefix in ["能否", "可以", "请", "帮我", "please "] {
        text = text.strip_prefix(prefix).unwrap_or(text).trim_start();
    }
    text
}

fn asks_for_plan(clause: &str) -> bool {
    let normalized = clause.to_ascii_lowercase();
    let clause = strip_politeness(&normalized).trim_end_matches(['。', '？', '?', '吧', '吗']);
    if [
        "什么意思",
        "是什么意思",
        "是否合理",
        "指什么",
        "的定义",
        "的含义",
    ]
    .iter()
    .any(|s| clause.contains(s))
    {
        return false;
    }
    if matches!(clause, "竞争假设" | "竞争假说" | "竞争性假设" | "区分实验") {
        return true;
    }
    let proposes = CHINESE_VERBS
        .iter()
        .chain(["propose ", "generate ", "design ", "suggest "].iter())
        .any(|verb| clause.starts_with(verb));
    if !proposes {
        return false;
    }
    if !clause.is_ascii()
        && ![
            "假设", "假说", "解释", "实验", "试验", "方案", "预测", "原因", "它们", "二者",
        ]
        .iter()
        .any(|end| clause.ends_with(end))
    {
        return false;
    }
    let explanations = ["假设", "假说", "解释", "hypotheses", "explanations"];
    let alternatives = [
        "竞争",
        "互斥",
        "备择",
        "两种",
        "两个",
        "competing ",
        "alternative ",
    ];
    let contrasts = ["区分", "判别", "鉴别", "distinguish", "discriminat"];
    let experiments = ["实验", "试验", "experiment", "test"];
    (explanations.iter().any(|x| clause.contains(x))
        && alternatives.iter().any(|x| clause.contains(x)))
        || (experiments.iter().any(|x| clause.contains(x))
            && contrasts.iter().any(|x| clause.contains(x)))
}

/// Recognize an instruction, keeping the actual observation intact on either side of it.
/// A colon introducing unrelated quoted text does not turn its contents into a command.
pub fn hypothesis_observation(question: &str) -> Option<&str> {
    let text = question.trim();
    // Long pasted reading material follows the existing paper-reading route.
    if text.len() > 4096 {
        return None;
    }
    let (lead, body) = text.split_once(['：', ':', '\n']).unwrap_or((text, ""));
    let clauses = lead.split_inclusive(['，', ',', '。', '；', ';', '！', '!']);
    let mut offset = 0;
    for part in clauses {
        let clause = part
            .trim_end_matches(['，', ',', '。', '；', ';', '！', '!'])
            .trim();
        let request = strip_politeness(clause);
        // “针对站点均值升高提出竞争假设” also carries the observation inline.
        let inline = ["针对", "根据", "基于", "围绕", "对于", "为"]
            .iter()
            .find_map(|p| request.strip_prefix(p))
            .and_then(|scope| {
                CHINESE_VERBS
                    .iter()
                    .filter_map(|verb| scope.rfind(verb))
                    .filter(|&i| asks_for_plan(&scope[i..]))
                    .min()
                    .map(|i| scope[..i].trim())
            });
        if inline.is_some() || asks_for_plan(clause) {
            let before = lead[..offset]
                .trim_end_matches(['，', ',', '。', '；', ';', '！', '!'])
                .trim();
            let after = text[offset + part.len()..]
                .trim_start_matches(['：', ':', '\n'])
                .trim();
            if !body.trim().is_empty() {
                return Some(body.trim());
            }
            if !before.is_empty() {
                return Some(before);
            }
            if let Some(subject) =
                inline.filter(|s| !matches!(*s, "这一现象" | "这个现象" | "以下现象" | "现象"))
            {
                return Some(subject);
            }
            return Some(after.trim_start_matches("现象是").trim());
        }
        offset += part.len();
    }
    // A labeled observation may be followed by the request after a sentence boundary.
    if matches!(lead.trim(), "现象" | "观察" | "观察结果" | "Observation")
        && !body.contains(['：', ':', '\n'])
    {
        return hypothesis_observation(body);
    }
    None
}

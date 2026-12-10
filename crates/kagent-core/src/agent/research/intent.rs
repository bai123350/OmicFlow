use super::PaperCommand;

// Read the request line independently of the pasted evidence. A command quoted
// in an abstract must never become a host operation or select another skill.
pub fn paper_material(question: &str) -> Option<(&str, &str)> {
    let (head, material) = question.trim().split_once(['：', ':', '\n'])?;
    let head = head.trim();
    (!head.is_empty() && head.len() <= 512).then(|| (head, material.trim()))
}

fn request_body(text: &str) -> &str {
    let mut text = text.trim();
    for prefix in ["可以", "请", "帮我"] {
        text = text.strip_prefix(prefix).unwrap_or(text).trim_start();
    }
    text
}

/// A question about supplied evidence can ask for a reading without naming a specific method.
pub fn pasted_paper_request(question: &str) -> Option<(&str, &str)> {
    let (head, material) = paper_material(question)?;
    let intent = request_body(head);
    let paper = [
        "论文", "摘要", "材料", "研究", "文章", "文献", "段落", "实验", "试验",
    ];
    let leads = [
        "这",
        "上述",
        "下列",
        "以下",
        "下面",
        "文中",
        "作者",
        "论文",
        "摘要",
        "从",
        "根据",
        "能否",
        "如何",
        "怎么",
        "判断",
        "找出",
        "指出",
        "看看",
        "你觉得",
        "你认为",
        "哪",
        "想知道",
    ];
    let specific = refers_to_paper(head)
        || ["下列", "下面", "以下", "这段", "给定", "文中"]
            .iter()
            .any(|word| head.contains(word));
    (specific
        && material.chars().any(char::is_alphabetic)
        && paper.iter().any(|word| intent.contains(word))
        && leads.iter().any(|word| intent.starts_with(word))
        && super::hypothesis_observation(question).is_none())
    .then_some((head, material))
}

pub fn refers_to_paper(text: &str) -> bool {
    [
        "这篇",
        "这两篇",
        "这份摘要",
        "刚才的摘要",
        "上面的摘要",
        "上面这",
        "上一篇",
        "上文",
        "上述论文",
        "上述研究",
        "这项研究",
        "刚才那篇",
        "上面的论文",
        "刚读的",
    ]
    .iter()
    .any(|p| text.contains(p))
}

fn pubmed(text: &str) -> Option<PaperCommand<'_>> {
    let body = request_body(text);
    for verb in ["读取", "查看", "打开", "获取", "读一下", "查一下"] {
        if let Some(rest) = body.strip_prefix(verb) {
            if let Some(rest) = rest.trim_start().strip_prefix("PMID") {
                let rest = rest.trim_start_matches([' ', ':', '：']);
                let (pmid, tail) =
                    rest.split_at(rest.bytes().take_while(u8::is_ascii_digit).count());
                if matches!(tail.trim_matches([' ', '。', '？', '?']), "的摘要" | "摘要") {
                    return Some(PaperCommand::PubMedAbstract(pmid));
                }
            }
        }
    }
    let has_prefix = |s: &str| {
        s.get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("pubmed"))
    };
    let location = body.trim_start_matches(['在', '用']).trim_start();
    let verbs = ["检索", "搜索", "查找", "查询", "查一下"];
    let query = if has_prefix(location) {
        let rest = location[6..]
            .trim_start()
            .trim_start_matches('上')
            .trim_start();
        verbs.iter().find_map(|verb| rest.strip_prefix(verb))?
    } else {
        let rest = verbs
            .iter()
            .find_map(|verb| body.strip_prefix(verb))?
            .trim_start();
        if !has_prefix(rest) {
            return None;
        }
        &rest[6..]
    };
    let query = query
        .trim_start_matches(['：', ':', ' '])
        .trim_end_matches('。')
        .trim();
    if query.contains(['\r', '\n']) || super::contains_another_task(&query.to_ascii_lowercase()) {
        return None;
    }
    Some(PaperCommand::PubMedSearch(query))
}

pub fn natural_paper_command(question: &str) -> Option<PaperCommand<'_>> {
    if let Some(cmd) = pubmed(question) {
        return Some(cmd);
    }
    let (head, material) = paper_material(question).unwrap_or((question.trim(), ""));
    let request = request_body(head);
    let verbs = [
        "精读",
        "阅读",
        "读一下",
        "解读",
        "分析",
        "总结",
        "梳理",
        "审查",
        "审读",
        "点评",
        "评估",
        "检查",
        "评价",
        "比较",
        "对比",
        "对照",
        "对读",
    ];
    if !verbs.iter().any(|verb| request.starts_with(verb)) {
        return None;
    }
    let subject = ["论文", "文献", "文章", "摘要", "研究", "原文"]
        .iter()
        .any(|s| request.contains(s));
    if !subject || (material.is_empty() && !refers_to_paper(request)) {
        return None;
    }
    if !material.is_empty()
        && !refers_to_paper(request)
        && !["下列", "下面", "以下", "两篇", "两份", "论文", "摘要"]
            .iter()
            .any(|s| request.contains(s))
    {
        return None;
    }
    let command = if ["比较", "对比", "对读", "对照"]
        .iter()
        .any(|s| request.starts_with(s))
        && ["两篇", "两份", "两项", "这两"]
            .iter()
            .any(|s| request.contains(s))
    {
        "论文对读"
    } else if ["方法", "设计", "局限", "偏倚"]
        .iter()
        .any(|s| request.contains(s))
    {
        "方法审读"
    } else {
        "论文精读"
    };
    Some(PaperCommand::Read { command, material })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_requests_scope_the_intent_to_the_request_line() {
        for (question, skill, material) in [
            ("请帮我总结以下论文：实验结果。", "论文精读", "实验结果。"),
            (
                "请帮我审查这篇论文的方法：摘要引用了“取消任务”。",
                "方法审读",
                "摘要引用了“取消任务”。",
            ),
            (
                "请比较下面两篇论文\n论文 A：甲\n论文 B：乙",
                "论文对读",
                "论文 A：甲\n论文 B：乙",
            ),
            ("评估刚才的摘要的方法", "方法审读", ""),
        ] {
            assert_eq!(
                natural_paper_command(question),
                Some(PaperCommand::Read {
                    command: skill,
                    material
                })
            );
        }
        assert_eq!(
            natural_paper_command("请在 PubMed 上检索：case control"),
            Some(PaperCommand::PubMedSearch("case control"))
        );
        assert_eq!(
            natural_paper_command("请读取 PMID 12345 的摘要。"),
            Some(PaperCommand::PubMedAbstract("12345"))
        );
        for q in [
            "论文精读是什么？",
            "如何在 PubMed 查摘要？",
            "科研计划：比较两组论文",
            "取消任务 abc",
            "请分析论文写作和报告写作的区别",
            "讨论研究设计的优缺点",
            "任务结果",
            "先解释什么是方法审读：定义",
        ] {
            assert!(natural_paper_command(q).is_none(), "{q}");
        }
        let ambiguous = "你认为这篇论文对因果关系的解释有足够证据吗？\n作者按日期设置对照。";
        assert!(natural_paper_command(ambiguous).is_none());
        assert_eq!(
            pasted_paper_request(ambiguous),
            Some((
                "你认为这篇论文对因果关系的解释有足够证据吗？",
                "作者按日期设置对照。"
            ))
        );
        assert!(pasted_paper_request("这款软件的设置\n运行调试").is_none());
    }
}

//! Local research actions are parsed independently from remote work requests.
pub const PAPER_SCREENING_COMMAND: &str = "论文筛选";

#[derive(Debug, PartialEq, Eq)]
pub enum PaperCommand<'a> {
    PubMedSearch(&'a str),
    PubMedAbstract(&'a str),
    Read { command: &'a str, material: &'a str },
}

/// Everything following the first command delimiter is user-supplied material.
pub fn paper_command(question: &str) -> Option<PaperCommand<'_>> {
    let (command, argument) = question.trim().split_once(['：', ':'])?;
    let command = command.trim_end();
    let material = argument.trim();
    match command {
        "PubMed检索" => Some(PaperCommand::PubMedSearch(material)),
        "PubMed摘要" => Some(PaperCommand::PubMedAbstract(material)),
        "论文精读" | "方法审读" | "论文对读" | PAPER_SCREENING_COMMAND => {
            Some(PaperCommand::Read { command, material })
        }
        _ => None,
    }
}

mod hypothesis;
pub use hypothesis::hypothesis_observation;
mod intent;
pub use intent::{natural_paper_command, paper_material, pasted_paper_request, refers_to_paper};
pub const MAX_PAPER_MATERIAL_BYTES: usize = 16 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum LocalResearch {
    Catalog(String),
    LiteratureSearch(String),
    LiteratureReview(String),
    InvalidSearch,
    ExplainBoundary,
}

fn literature_search(text: &str) -> Option<LocalResearch> {
    let text = text.strip_prefix("在本机").unwrap_or(text).trim_start();
    let (rest, review) = if let Some(rest) = text.strip_prefix("调研文献") {
        (rest, true)
    } else {
        (text.strip_prefix("检索文献")?, false)
    };
    let Some(terms) = rest.trim_start().strip_prefix([':', '：']) else {
        // A question about search methods is still an ordinary discussion.
        return (rest.is_empty() || rest.starts_with(char::is_whitespace))
            .then_some(LocalResearch::InvalidSearch);
    };
    let query = terms.trim();
    let lower = query.to_ascii_lowercase();
    let path_or_credential = lower
        .split(|c: char| c.is_whitespace() || "\"'`“”，,；;（）()".contains(c))
        .any(|word| {
            word.starts_with(['/', '\\'])
                || word.starts_with("../")
                || word.starts_with("./")
                || word.starts_with("~/")
                || word.contains(":/")
                || word.contains('\\')
                || word.contains('@')
                || word.starts_with("sk-")
                || word.ends_with(".pdf")
                || word.ends_with(".bib")
                || ["token=", "password=", "api_key=", "api-key=", "access_key="]
                    .iter()
                    .any(|key| word.contains(key))
        });
    if query.chars().count() > 256
        || !query.chars().any(char::is_alphanumeric)
        || terms.chars().any(char::is_control)
        || query.contains(['\u{2028}', '\u{2029}'])
        || lower.contains("bearer ")
        || path_or_credential
        || contains_another_task(&lower)
    {
        return Some(LocalResearch::InvalidSearch);
    }
    Some(if review {
        LocalResearch::LiteratureReview(query.to_owned())
    } else {
        LocalResearch::LiteratureSearch(query.to_owned())
    })
}

fn contains_another_task(query: &str) -> bool {
    let commands = [
        "训练",
        "运行",
        "执行",
        "汇总",
        "派发",
        "分配",
        "计算",
        "启动",
        "跑",
        "在本机",
        "在服务器",
        "让本机",
        "让服务器",
        "run ",
        "execute ",
        "train ",
        "launch ",
    ];
    [
        "然后", "顺便", "同时", "再", "并", " and ", " then ", "，", ",", "。", "；", ";",
    ]
    .iter()
    .any(|separator| {
        query.split(separator).skip(1).any(|clause| {
            let clause = clause.trim_start();
            commands.iter().any(|verb| clause.starts_with(verb))
        })
    })
}

fn addresses_local(text: &str) -> bool {
    let mut end_quote = None;
    for (i, ch) in text.char_indices() {
        if let Some(end) = end_quote {
            if ch == end {
                end_quote = None;
            }
        } else if matches!(ch, '"' | '\'' | '“' | '`') {
            end_quote = Some(if ch == '“' { '”' } else { ch });
        } else if text[i..].starts_with("本机") {
            return true;
        }
    }
    false
}

/// An ordinary Windows file name, without a separator, device name or Win32 alias.
pub fn valid_folder_name(part: &str) -> bool {
    let stem = part
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let numbered_device = ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    !part.is_empty()
        && !part.ends_with([' ', '.'])
        && !part.chars().any(char::is_control)
        && !part.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
        && !matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
        )
        && !numbered_device
}

pub fn valid_local_research_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.len() < 3
        || bytes.len() > 2048
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || !matches!(bytes[2], b'/' | b'\\')
    {
        return false;
    }
    // Win32 can silently trim names and interpret device names even below
    // ordinary drive paths. Use explicit, unambiguous filesystem components.
    path[3..]
        .split(['/', '\\'])
        .all(|part| part.is_empty() || valid_folder_name(part))
}

/// Match explicit research commands before sending ordinary questions to a model.
pub fn parse(question: &str) -> Option<LocalResearch> {
    let text = question.trim();
    let text = ["请帮我", "帮我", "请"]
        .iter()
        .find_map(|prefix| text.strip_prefix(prefix))
        .unwrap_or(text)
        .trim_start();
    if let Some(action) = literature_search(text) {
        return Some(action);
    }
    let text = text.trim_end_matches(['。', '！', '!']).trim_end();
    if !addresses_local(text) {
        return None;
    }
    if let Some(tail) = text
        .strip_prefix("在本机")
        .and_then(|s| s.trim_start().strip_prefix('的'))
    {
        let tail = tail.trim_start();
        if let Some((open, close)) = [('"', '"'), ('\'', '\''), ('“', '”')]
            .into_iter()
            .find(|(q, _)| tail.starts_with(*q))
        {
            if let Some((path, action)) = tail[open.len_utf8()..].split_once(close) {
                if action.trim() == "整理文献目录" && valid_local_research_path(path) {
                    return Some(LocalResearch::Catalog(path.into()));
                }
            }
        }
    }
    // Leave ordinary status questions and general discussion to the chat planner.
    let direct = [
        "在本机",
        "让本机",
        "用本机",
        "使用本机",
        "给本机",
        "分配给本机",
    ]
    .iter()
    .any(|prefix| text.starts_with(prefix));
    let intent = text
        .to_lowercase()
        .replace("处理器", "cpu")
        .replace("运行状态", "状态")
        .replace("运行情况", "状态")
        .replace("运行正常", "正常");
    let action = [
        "整理",
        "文献目录",
        "执行",
        "计算任务",
        "运行",
        "跑",
        "训练",
        "部署",
        "安装",
        "删除",
        "清理",
        "移动",
        "复制",
        "格式化",
        "重启",
        "启动",
        "关机",
        "推理",
        "仿真",
        "模拟",
        "计算",
        "命令",
        "脚本",
        "分配",
        "派发",
        "处理",
        "检索",
        "下载",
        "上传",
        "写入",
        "编译",
        "评测",
        "执行器",
        "powershell",
        "cmd.exe",
    ]
    .iter()
    .any(|word| intent.contains(word));
    let imperative = [
        "执行", "运行", "分配", "派发", "训练", "启动", "重启", "整理", "删除", "安排", "提交",
        "下载", "上传", "计算", "编译",
    ]
    .iter()
    .any(|verb| text.starts_with(verb));
    let explanatory = ["如何", "怎么", "能否", "什么", "为什么", "介绍", "解释"]
        .iter()
        .any(|s| text.starts_with(s))
        || [
            "是什么",
            "为什么",
            "是什么原理",
            "有什么区别",
            "什么意思",
            "如何理解",
        ]
        .iter()
        .any(|phrase| text.contains(phrase));
    let mixed = [
        "然后",
        "再执行",
        "再运行",
        "并运行",
        "并执行",
        "顺便",
        "同时",
        "帮我",
    ]
    .iter()
    .any(|word| text.contains(word));
    let monitoring = [
        "cpu", "内存", "状态", "负载", "显卡", "显存", "磁盘", "采样", "资源", "正常",
    ]
    .iter()
    .any(|word| intent.contains(word));
    if (action || imperative || direct && !monitoring) && (!explanatory || mixed) {
        Some(LocalResearch::ExplainBoundary)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_extracts_only_the_explicit_title_or_terms() {
        for (question, expected) in [
            ("检索文献：graph neural networks", "graph neural networks"),
            ("请帮我 在本机 检索文献 : 图神经网络", "图神经网络"),
            ("帮我检索文献: case/control studies", "case/control studies"),
            (
                "检索文献：N=1 trials; methods and limitations",
                "N=1 trials; methods and limitations",
            ),
            ("检索文献：10.1000/abc", "10.1000/abc"),
            ("检索文献：先观察然后猜想", "先观察然后猜想"),
        ] {
            assert_eq!(
                parse(question),
                Some(LocalResearch::LiteratureSearch(expected.into())),
                "{question}"
            );
        }
        for discussion in [
            "怎么检索文献？",
            "检索文献有哪些方法？",
            "请比较图神经网络方法",
        ] {
            assert_eq!(parse(discussion), None, "{discussion}");
        }
    }

    #[test]
    fn search_rejects_paths_secrets_and_mixed_tasks_before_routing() {
        for question in [
            "检索文献：",
            "检索文献 图神经网络",
            "在本机检索文献",
            r#"检索文献："C:\private\paper.pdf""#,
            "检索文献：/srv/private",
            "检索文献：./papers",
            "检索文献：https://private.test/data",
            "检索文献：sk-abcdef",
            "检索文献：password=abc",
            "检索文献：name@example.com",
            "检索文献：study\nprivate",
            "检索文献：graph neural networks，然后在服务器上训练模型",
            "检索文献：图学习并运行仿真",
            "检索文献：embeddings and then run the experiment",
        ] {
            assert_eq!(
                parse(question),
                Some(LocalResearch::InvalidSearch),
                "{question}"
            );
        }
        assert_eq!(
            parse(&format!("检索文献：{}", "测".repeat(257))),
            Some(LocalResearch::InvalidSearch)
        );
    }

    #[test]
    fn requires_the_complete_local_catalog_request() {
        let cmd = |path| format!("在本机的 \"{path}\" 整理文献目录");
        assert_eq!(
            parse(&cmd(r"C:\研究 资料")),
            Some(LocalResearch::Catalog(r"C:\研究 资料".into()))
        );
        for path in [
            r"..\papers",
            r"C:papers",
            r"C:\a\..\b",
            r"\\host\share",
            r"\\?\C:\p",
            r"C:\nul.txt",
            r"C:\p\COM1",
            r"C:\p:x",
        ] {
            assert_eq!(
                parse(&cmd(path)),
                Some(LocalResearch::ExplainBoundary),
                "{path}"
            );
        }
        for q in [
            "在本机的 C:\\papers 整理文献目录",
            "在本机执行计算任务",
            "请训练本机模型",
            "把计算任务放在本机运行",
            "查看本机内存并执行脚本",
            "在 /srv 执行目录巡检，然后让本机运行脚本",
            "在本机的 \"C:\\papers\" 整理文献目录，再训练模型",
        ] {
            assert_eq!(parse(q), Some(LocalResearch::ExplainBoundary), "{q}");
        }
        for q in [
            "本机的 CPU 呢",
            "查看本机内存",
            "本机状态",
            "本机处理器运行正常吗？",
            "本机运行时的工作原理是什么？",
            "解释本机推理和远程推理的区别",
            "在 node-a 的 “/srv/本机” 执行目录巡检",
            "在 node-a 的 /srv 执行目录巡检",
        ] {
            assert_eq!(parse(q), None, "{q}");
        }
    }
}

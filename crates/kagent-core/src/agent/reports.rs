//! Chat commands for browsing remote task receipts across clients.
pub const PAGE_SIZE: usize = 8;

#[derive(Debug, PartialEq)]
pub enum ExportTarget<'a> {
    Latest,
    Task(&'a str),
}

/// Only an explicit composer command may write a project file.
pub fn parse_export(question: &str) -> Option<Result<ExportTarget<'_>, &'static str>> {
    let rest = question.trim().strip_prefix("导出研究报告")?;
    if rest.is_empty() {
        return Some(Ok(ExportTarget::Latest));
    }
    if !rest.starts_with(char::is_whitespace) && !rest.starts_with([':', '：']) {
        return None;
    }
    let arg = rest.trim();
    let id = arg.strip_prefix([':', '：']).unwrap_or(arg).trim();
    Some(if super::runtime::valid_id(id) {
        Ok(ExportTarget::Task(id))
    } else {
        Err("请输入「导出研究报告」或「导出研究报告 任务编号」。可从研究计划回执复制完整编号。")
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    None,
    Metrics,
    All,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Query<'a> {
    Latest(Output),
    List(usize),
    Task {
        id: &'a str,
        page: usize,
        output: Output,
    },
    Replay {
        id: &'a str,
        page: usize,
    },
    Invalid,
}

// Validate the offset up front: SQLite LIMIT/OFFSET use signed 64-bit values.
fn page_number(token: &str) -> Option<usize> {
    let digits = token
        .trim_end_matches(['？', '?', '。'])
        .strip_prefix('第')?
        .strip_suffix('页')?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: usize = digits.parse().ok()?;
    let offset = n.checked_sub(1)?.checked_mul(PAGE_SIZE)?;
    i64::try_from(offset).ok()?;
    Some(n)
}

pub fn parse(question: &str) -> Option<Query<'_>> {
    let q = question.trim();
    let bare = q.trim_end_matches(['？', '?', '。']).trim_end();
    match bare {
        "任务列表" | "查看任务列表" => return Some(Query::List(1)),
        "任务回放" | "查看任务回放" => return Some(Query::Invalid),
        "任务结果" | "查看任务结果" | "刚才的任务结果" => {
            return Some(Query::Latest(Output::Metrics))
        }
        "查看上次作业的输出" | "查看刚才的任务输出" => {
            return Some(Query::Latest(Output::All))
        }
        "任务状态"
        | "任务进度"
        | "查看任务进度"
        | "刚才的任务完成了吗"
        | "我的任务完成了吗"
        | "刚才的任务怎么样了" => return Some(Query::Latest(Output::None)),
        _ => (),
    }
    let q = q.strip_prefix("查看").unwrap_or(q);
    let (verb, arg) = ["任务列表", "任务进度", "任务结果", "任务回放"]
        .iter()
        .find_map(|&verb| q.strip_prefix(verb).map(|arg| (verb, arg)))?;
    // Prose such as “任务结果应怎样比较” remains a normal discussion.
    let args = if let Some(rest) = arg.trim_start().strip_prefix([':', '：']) {
        rest.trim()
    } else if arg.starts_with(char::is_whitespace) {
        arg.trim().trim_end_matches(['？', '?', '。'])
    } else {
        return None;
    };
    let mut words = args.split_whitespace();
    let parsed = if verb == "任务列表" {
        words.next().and_then(page_number).map(Query::List)
    } else {
        let id = words.next();
        let page = words.next().map_or(Some(1), page_number);
        id.filter(|id| !id.chars().any(char::is_control))
            .zip(page)
            .map(|(id, page)| match verb {
                "任务回放" => Query::Replay { id, page },
                _ => Query::Task {
                    id,
                    page,
                    output: if verb == "任务进度" {
                        Output::None
                    } else {
                        Output::All
                    },
                },
            })
    };
    Some(
        parsed
            .filter(|_| words.next().is_none())
            .unwrap_or(Query::Invalid),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_standalone_export_or_one_complete_task_id_can_write() {
        let id = "00000000-0000-4000-8000-000000000001";
        assert_eq!(
            parse_export(" 导出研究报告 "),
            Some(Ok(ExportTarget::Latest))
        );
        for sep in [" ", "：", ": ", " ： "] {
            let question = format!("导出研究报告{sep}{id}");
            assert_eq!(parse_export(&question), Some(Ok(ExportTarget::Task(id))));
        }
        for question in [
            "如何导出研究报告",
            "导出研究报告需要多久？",
            "导出研究报告？",
        ] {
            assert!(parse_export(question).is_none());
        }
        for tail in ["：", " /tmp/export.md", " abc", "：另一个项目"] {
            assert!(parse_export(&format!("导出研究报告{tail}"))
                .unwrap()
                .is_err());
        }
    }

    #[test]
    fn parses_explicit_commands_and_keeps_regular_questions_available() {
        assert_eq!(parse("查看任务列表 第2页？"), Some(Query::List(2)));
        assert_eq!(
            parse("查看任务结果：旧/实验? 第2页"),
            Some(Query::Task {
                id: "旧/实验?",
                page: 2,
                output: Output::All
            })
        );
        assert_eq!(parse("怎样查看任务列表？"), None);
        assert_eq!(parse("任务进度如何计算？"), None);
        assert_eq!(
            parse("查看任务回放：trial/old 第2页"),
            Some(Query::Replay {
                id: "trial/old",
                page: 2
            })
        );
        assert_eq!(
            parse("任务回放 trial-1？"),
            Some(Query::Replay {
                id: "trial-1",
                page: 1
            })
        );
        assert_eq!(parse("任务回放应该怎么设计？"), None);
        for command in [
            "任务结果：",
            "任务列表 第0页",
            "任务列表 第18446744073709551616页",
            "任务结果 old/exp 第-1页",
            "任务进度 old/exp 第1页 再启动",
            "任务回放",
            "任务回放:",
            "任务回放 old/exp 第0页",
        ] {
            assert_eq!(parse(command), Some(Query::Invalid), "{command}");
        }
    }
}

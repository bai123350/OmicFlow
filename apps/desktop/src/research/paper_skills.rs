use kagent_core::agent::research::PAPER_SCREENING_COMMAND;
#[cfg(test)]
use kagent_core::agent::research::{paper_command, PaperCommand};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub(crate) struct BuiltinSkill {
    pub name: &'static str,
    pub title: &'static str,
    pub command: &'static str,
    pub description: &'static str,
    #[serde(skip)]
    pub instructions: &'static str,
}

pub(crate) static PAPER_SKILLS: &[BuiltinSkill] = &[
    BuiltinSkill {
        name: "paper-close-reading",
        title: "论文精读",
        command: "论文精读",
        description: "从一个关键结果读懂论文的论证，标出依据与适用范围。",
        instructions: include_str!("../../skills/paper-close-reading/SKILL.md"),
    },
    BuiltinSkill {
        name: "paper-methods-review",
        title: "方法审读",
        command: "方法审读",
        description: "核对研究设计能支持哪些主张，定位偏倚、不确定性及复核所需材料。",
        instructions: include_str!("../../skills/paper-methods-review/SKILL.md"),
    },
    BuiltinSkill {
        name: "paper-comparison",
        title: "论文对读",
        command: "论文对读",
        description: "对照两篇论文的条件与结果，分别引用原文解释一致与分歧。",
        instructions: include_str!("../../skills/paper-comparison/SKILL.md"),
    },
    BuiltinSkill {
        name: "paper-screening",
        title: PAPER_SCREENING_COMMAND,
        command: PAPER_SCREENING_COMMAND,
        description: "按所给标准筛选一篇论文，用单独一行 --- 分隔标准和原文。",
        instructions: include_str!("../../skills/paper-screening/SKILL.md"),
    },
];

pub(crate) static AUTOMATIC_SKILLS: &[BuiltinSkill] = &[
    BuiltinSkill {
        name: "literature-evidence",
        title: "文献证据综述",
        command: "",
        description: "根据实际检索证据整理文献主题、分歧和缺口。需要已有检索结果。",
        instructions: include_str!("../../skills/literature-evidence/SKILL.md"),
    },
    BuiltinSkill {
        name: "search-strategy",
        title: "文献检索策略",
        command: "",
        description: "把研究问题转为可复现的检索式、来源范围及纳入条件。可以单独使用。",
        instructions: include_str!("../../skills/search-strategy/SKILL.md"),
    },
];

pub(crate) fn all() -> impl Iterator<Item = &'static BuiltinSkill> {
    PAPER_SKILLS.iter().chain(AUTOMATIC_SKILLS)
}

#[cfg(test)]
pub(crate) fn parse(question: &str) -> Option<(&'static BuiltinSkill, &str)> {
    let PaperCommand::Read { command, material } = paper_command(question)? else {
        return None;
    };
    let skill = PAPER_SKILLS.iter().find(|skill| skill.command == command)?;
    Some((skill, material))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_commands_load_the_matching_embedded_package() {
        for expected in PAPER_SKILLS {
            for colon in [":", "："] {
                let request = format!("  {}{colon}\n  原文 A\n段落 B  ", expected.command);
                let (skill, text) = parse(&request).unwrap();
                assert_eq!(skill.name, expected.name);
                assert_eq!(text, "原文 A\n段落 B");
                let mut package = skill.instructions.lines();
                assert_eq!(package.next(), Some("---"));
                let metadata_name = format!("name: {}", skill.name);
                assert!(package
                    .take_while(|line| *line != "---")
                    .any(|line| line == metadata_name));
            }
            let request = format!("{}：\r\n  ", expected.command);
            assert_eq!(parse(&request).unwrap().1, "");
        }
    }

    #[test]
    fn ordinary_messages_and_other_paper_commands_stay_outside_the_registry() {
        for request in [
            "想讨论论文精读：摘要",
            "方法审读",
            "论文对读记录：A",
            "PubMed检索：graph",
        ] {
            assert!(parse(request).is_none(), "{request}");
        }
    }

    #[test]
    fn the_picker_receives_only_public_metadata() {
        for skill in all() {
            let value = serde_json::to_value(skill).unwrap();
            assert_eq!(
                value,
                serde_json::json!({
                    "name": skill.name,
                    "title": skill.title,
                    "command": skill.command,
                    "description": skill.description,
                })
            );
        }
    }
}

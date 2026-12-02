use kagent_core::{
    agent::research_loop::ResearchToolActivity,
    chat::{Action, ChatTurn},
};
use std::fmt::Write as _;

/// Only attach saved source IDs to a contiguous bibliography in the host's format.
fn bibliography_len(turn: &ChatTurn) -> Option<usize> {
    let heading = match turn.action {
        Action::Research => "来源\n\n",
        Action::LiteratureSearch if turn.mode == "model" => "Crossref 书目来源\n\n",
        _ => return None,
    };
    let answer = turn.answer.replace("\r\n", "\n");
    let (intro, records) = answer.rsplit_once(heading)?;
    if !intro.is_empty() && !intro.ends_with("\n\n") {
        return None;
    }
    let mut count = 0;
    for record in records.trim_end().split("\n\n") {
        count += 1;
        let (title, details) = record.split_once('\n')?;
        let title = title.strip_prefix(&format!("[{count}] "))?;
        if title.trim().is_empty()
            || details.trim().is_empty()
            || details.lines().any(|line| {
                let line = line.trim_start();
                line.starts_with("```")
                    || line.starts_with("~~~")
                    || line
                        .strip_prefix('[')
                        .and_then(|s| s.split_once("] "))
                        .is_some_and(|(id, _)| {
                            !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
                        })
            })
        {
            return None;
        }
    }
    Some(count)
}

pub(super) fn write_synthesis_materials(
    body: &mut String,
    turn: &ChatTurn,
    tool: &ResearchToolActivity,
) {
    let Some(entries) = &tool.synthesis_sources else {
        return;
    };
    let Some(count) = bibliography_len(turn) else {
        return;
    };
    let mut materials = vec![None; count];
    for entry in entries {
        let Some(slot) = entry
            .id
            .checked_sub(1)
            .and_then(|index| materials.get_mut(index))
        else {
            return;
        };
        if slot.is_some()
            || !matches!(
                entry.level.as_str(),
                "题录" | "题录（未收录摘要）" | "摘要" | "全文节选" | "目录元数据"
            )
        {
            return;
        }
        *slot = Some(entry);
    }
    writeln!(
        body,
        "\n已收录 {count} 条来源，其中 {} 条已送入本次综述。\n",
        entries.len()
    )
    .unwrap();
    for (i, material) in materials.into_iter().enumerate() {
        write!(body, "- 来源 [{}] · ", i + 1).unwrap();
        if let Some(entry) = material {
            let suffix = match (entry.text_truncated, entry.level.as_str()) {
                (true, "摘要") => "节选",
                (true, _) => "（已截短）",
                _ => "",
            };
            writeln!(body, "送入综述 · {}{suffix}", entry.level).unwrap();
        } else {
            body.push_str("仅收录\n");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{render, Format, ReportSettings};
    use kagent_core::chat::ChatTurn;
    use serde_json::{json, Value};

    const RECORDS: &str = "[1] First\nmetadata\n\n[2] Second\nmetadata\n\n[3] Third\nmetadata";

    fn turn(action: &str, heading: &str, entries: Option<Value>) -> ChatTurn {
        let mut tool = json!({"label":"索引", "status":"succeeded"});
        if let Some(entries) = entries {
            tool["synthesis_sources"] = entries;
        }
        serde_json::from_value(
            json!({"action": action, "mode": "model", "user":"调研文献", "evidence":[],
            "answer":format!("已核对 [1]。\n\n{heading}\n\n{RECORDS}"), "research_tool":tool}),
        )
        .unwrap()
    }

    #[test]
    fn exported_synthesis_materials_preserve_scope_and_truncation_in_both_formats() {
        for (action, heading) in [
            ("research", "来源"),
            ("literature_search", "Crossref 书目来源"),
        ] {
            let turn = turn(
                action,
                heading,
                Some(json!([
                    {"id":3,"level":"目录元数据","text_truncated":true},
                    {"id":1,"level":"摘要","text_truncated":true}
                ])),
            );
            let turns = std::slice::from_ref(&turn);
            for format in [Format::Markdown, Format::Text] {
                let settings = ReportSettings {
                    format,
                    ..Default::default()
                };
                let report = render(1, turns, settings);
                assert!(report.contains("已收录 3 条来源，其中 2 条已送入本次综述。"));
                assert!(report.contains("来源 [1] · 送入综述 · 摘要节选\n- 来源 [2] · 仅收录\n- 来源 [3] · 送入综述 · 目录元数据（已截短）"));
                let hidden = render(
                    1,
                    turns,
                    ReportSettings {
                        include_evidence: false,
                        ..settings
                    },
                );
                assert!(!hidden.contains("送入综述"));
                assert!(!hidden.contains("已送入本次综述"));
            }
        }
    }

    #[test]
    fn exported_synthesis_materials_distinguish_empty_unknown_and_invalid_receipts() {
        let report =
            |turn: &ChatTurn| render(1, std::slice::from_ref(turn), ReportSettings::default());
        let empty = turn("research", "来源", Some(json!([])));
        assert!(report(&empty).contains("其中 0 条已送入本次综述"));
        assert_eq!(report(&empty).matches(" · 仅收录").count(), 3);
        for entries in [
            None,
            Some(json!([{"id":0,"level":"摘要"}])),
            Some(json!([{"id":4,"level":"摘要"}])),
            Some(json!([{"id":1,"level":"摘要"},{"id":1,"level":"题录"}])),
            Some(json!([{"id":1,"level":"[链接](https://example.org)"}])),
        ] {
            assert!(!report(&turn("research", "来源", entries)).contains("已送入本次综述"));
        }
        for answer in [
            empty.answer.replace("[2]", "[1]"),
            format!("```\n来源\n\n{RECORDS}\n```"),
            "来源\n\n[1] Title without details".into(),
        ] {
            let mut malformed = empty.clone();
            malformed.answer = answer;
            assert!(!report(&malformed).contains("已送入本次综述"));
        }
        let mut local = turn("literature_search", "Crossref 书目来源", Some(json!([])));
        local.mode = "local".into();
        assert!(!report(&local).contains("已送入本次综述"));
    }
}

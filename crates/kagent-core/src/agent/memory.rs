//! User-authored project preferences and named memories. The current turn must name both parts
//! of the scope. Neither a previous host selection nor tool output can bind it.
use serde::Serialize;
use serde_json::{json, Value};

const PREFERENCE_BYTES: usize = 1024;
const MEMORY_NAME_BYTES: usize = 128;
pub const MAX_CONTEXT_MEMORIES: usize = 8;
pub const CONTEXT_BYTES: usize = 16 * 1024;
const USAGE: &str = "请指定主机和绝对工作目录，例如「记住 node-a 的 /srv/project 的偏好：报告使用中文」「查看 node-a 的 /srv/project 的偏好」或「忘记 node-a 的 /srv/project 的偏好」。";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectScope {
    pub host: String,
    pub workdir: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum MemoryOperation {
    Set(String),
    Show,
    Forget,
}

#[derive(Debug, Serialize)]
pub struct Preference {
    pub value: String,
    pub version: i64,
    pub updated_at_unix: i64,
}

#[derive(Debug, Serialize)]
pub struct NamedMemory {
    pub name: String,
    pub value: String,
    pub version: i64,
    pub updated_at_unix: i64,
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && name.len() <= MEMORY_NAME_BYTES
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '「' | '」'))
}

fn command_body(question: &str) -> &str {
    let question = question.trim();
    question.strip_prefix('请').unwrap_or(question).trim_start()
}

fn valid_value(value: &str) -> bool {
    !value.is_empty() && value.len() <= PREFERENCE_BYTES && !value.chars().any(char::is_control)
}

fn preference_assignment(rest: &str) -> Option<(&str, &str)> {
    rest.match_indices("的偏好").find_map(|(i, word)| {
        let value = rest[i + word.len()..]
            .trim_start()
            .strip_prefix([':', '：'])?;
        Some((&rest[..i], value.trim()))
    })
}

fn parse_scope(input: &str) -> Option<ProjectScope> {
    let (host, workdir) = input.trim().split_once('的')?;
    let workdir = workdir.trim();
    let workdir = match workdir.chars().next()? {
        q @ ('"' | '\'' | '“' | '`') => {
            let close = if q == '“' { '”' } else { q };
            let value = workdir.strip_prefix(q)?.strip_suffix(close)?;
            if value.contains(close) {
                return None;
            }
            value
        }
        _ if workdir.contains(char::is_whitespace) => return None,
        _ => workdir,
    };
    ProjectScope::checked(host.trim(), workdir)
}

impl ProjectScope {
    /// Takes literal form fields; chat syntax and quoting are handled by the caller.
    pub fn checked(host: &str, workdir: &str) -> Option<Self> {
        if host != super::node::LOCAL_WINDOWS
            && (host.len() > 255
                || host.starts_with('-')
                || !host.bytes().any(|b| b.is_ascii_alphanumeric())
                || !host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-@:[]".contains(&b)))
        {
            return None;
        }
        let bytes = workdir.as_bytes();
        let windows = bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\');
        if !(windows || workdir.starts_with('/'))
            || workdir.len() > 2048
            || workdir.chars().any(char::is_control)
            || workdir
                .split(|c| c == '/' || windows && c == '\\')
                .any(|part| matches!(part, "." | ".."))
        {
            return None;
        }
        Some(Self {
            host: host.into(),
            workdir: workdir.into(),
        })
    }
}

/// A malformed explicit write is handled locally so its contents do not enter
/// a provider request. Ordinary read-only questions beginning with 查看 still route normally.
pub fn parse_command(question: &str) -> Result<Option<(ProjectScope, MemoryOperation)>, String> {
    let question = command_body(question);
    let (target, operation) = if let Some(rest) = question.strip_prefix("记住") {
        let (scope, value) = preference_assignment(rest).ok_or(USAGE)?;
        if !valid_value(value) {
            return Err(format!("偏好需要一行文字，最多 {PREFERENCE_BYTES} 字节。"));
        }
        (scope, MemoryOperation::Set(value.into()))
    } else {
        let (rest, op) = if let Some(rest) = question.strip_prefix("忘记") {
            (rest, MemoryOperation::Forget)
        } else if let Some(rest) = question
            .strip_prefix("查看")
            .filter(|s| s.contains("的偏好"))
        {
            (rest, MemoryOperation::Show)
        } else {
            return Ok(None);
        };
        (
            rest.trim_end_matches(['。', '？', '?'])
                .trim_end()
                .strip_suffix("的偏好")
                .ok_or(USAGE)?,
            op,
        )
    };
    Ok(Some((parse_scope(target).ok_or(USAGE)?, operation)))
}

/// Recognize a named memory before the legacy preference parser handles general writes.
pub fn parse_named_command(
    question: &str,
) -> Result<Option<(ProjectScope, String, MemoryOperation)>, String> {
    const NAMED_USAGE: &str =
        "例如，输入“记住 node-a 的 /srv/project 的记忆「基线」：采用 v2”，也可以按名称查看或忘记。";
    let question = command_body(question);
    let Some((verb, rest)) = ["记住", "查看", "忘记"]
        .iter()
        .find_map(|&verb| question.strip_prefix(verb).map(|rest| (verb, rest)))
    else {
        return Ok(None);
    };
    if !rest.contains("的记忆") {
        return Ok(None);
    }
    // An established preference command may mention named memories in its path or value.
    // Both parsers accept the same explicitly quoted directories.
    let legacy = parse_command(question).ok().flatten();
    for (offset, marker) in rest.match_indices("的记忆「") {
        let Some(scope) = parse_scope(&rest[..offset]) else {
            continue;
        };
        let Some((name, tail)) = rest[offset + marker.len()..].split_once('」') else {
            continue;
        };
        let name = name.trim_matches(' ');
        let op = if verb == "记住" {
            let Some(value) = tail.trim_start().strip_prefix([':', '：']) else {
                continue;
            };
            if legacy.is_some() && preference_assignment(&rest[..offset]).is_some() {
                return Ok(None);
            }
            let value = value.trim();
            if !valid_value(value) {
                return Err(format!(
                    "记忆内容需要一行文字，最多 {PREFERENCE_BYTES} 字节。"
                ));
            }
            MemoryOperation::Set(value.to_owned())
        } else {
            if !tail.trim().trim_end_matches(['。', '？', '?']).is_empty() {
                continue;
            }
            if verb == "查看" {
                MemoryOperation::Show
            } else {
                MemoryOperation::Forget
            }
        };
        if !valid_name(name) {
            return Err(format!(
                "记忆名称须为 1 至 {MEMORY_NAME_BYTES} 字节，不能包含控制字符或「」。"
            ));
        }
        return Ok(Some((scope, name.to_owned(), op)));
    }
    if legacy.is_some()
        || (!rest.contains("的记忆「")
            && !rest
                .match_indices("的记忆")
                .any(|(i, _)| parse_scope(&rest[..i]).is_some()))
    {
        return Ok(None);
    }
    Err(NAMED_USAGE.into())
}

/// Explicit scope and a separate discussion prompt, e.g. 关于 node-a 的 /src，如何整理文献？
pub fn discussion_scope(question: &str) -> Option<ProjectScope> {
    let question = question.trim();
    let text = question
        .strip_prefix("关于")
        .or_else(|| question.strip_prefix("讨论"))?;
    for (i, delimiter) in text.match_indices(['，', ',', '：', ':']) {
        let prompt = &text[i + delimiter.len()..];
        // A bare ASCII colon or comma inside /data:2026 or /a,b can be
        // part of a directory. Require a space when it introduces prose.
        if delimiter.is_ascii() && !prompt.starts_with(char::is_whitespace) {
            continue;
        }
        if !prompt.trim().is_empty() {
            if let Some(scope) = parse_scope(&text[..i]) {
                return Some(scope);
            }
        }
    }
    None
}

pub fn is_scoped_discussion(question: &str) -> bool {
    discussion_scope(question).is_some()
}

/// Project discussions receive a dedicated envelope. Raw observations, job
/// transcripts and general conversation history have no fields in that envelope.
pub fn model_context(
    base: Value,
    project: Option<(&ProjectScope, Option<&Preference>)>,
) -> Result<Value, String> {
    model_context_with_memories(base, project, &[])
}

pub fn model_context_with_memories(
    base: Value,
    project: Option<(&ProjectScope, Option<&Preference>)>,
    memories: &[NamedMemory],
) -> Result<Value, String> {
    let mut fields = model_context_fields(base, project, memories)?;
    fit_context_budget(&mut fields, true)?;
    Ok(fields)
}

/// Select the permitted fields before the desktop appends its per-turn context.
pub fn model_context_fields(
    mut base: Value,
    project: Option<(&ProjectScope, Option<&Preference>)>,
    memories: &[NamedMemory],
) -> Result<Value, String> {
    if let Some((scope, preference)) = project {
        base = json!({ "project_scope": scope });
        if let Some(pref) = preference {
            if pref.value.len() > PREFERENCE_BYTES {
                return Err("保存的项目偏好超过上下文预算，请重新设置。".into());
            }
            base["project_preference"] = json!({
                "source": "explicit_user", "version": pref.version,
                "updated_at_unix": pref.updated_at_unix, "value": pref.value
            });
        }
        let mut entries: Vec<_> = memories.iter().collect();
        entries.sort_by(|a, b| b.version.cmp(&a.version).then_with(|| a.name.cmp(&b.name)));
        let mut selected = Vec::new();
        for memory in entries.into_iter().take(MAX_CONTEXT_MEMORIES) {
            if !valid_name(&memory.name) || !valid_value(&memory.value) {
                return Err("项目记忆的名称或内容无效，请重新设置。".into());
            }
            let mut entry = json!(memory);
            entry["source"] = json!("explicit_user");
            selected.push(entry);
        }
        if !selected.is_empty() {
            base["project_memories"] = Value::Array(selected);
        }
    } else {
        let fields = base.as_object_mut().ok_or("对话上下文格式无效。")?;
        fields.retain(|key, _| {
            matches!(
                key.as_str(),
                "hosts" | "host_count" | "focus" | "last_metric" | "recent_dialogue" | "past_turns"
            )
        });
    }
    Ok(base)
}

/// Shorten the oldest exchanges first. Callers measure either the context
/// itself or its escaped representation in the provider's request body.
/// Only call this after the original, unabridged request exceeds its budget.
pub fn compact_recent_dialogue(
    fields: &mut Value,
    fits: impl Fn(&Value) -> Result<bool, String>,
) -> Result<bool, String> {
    let Some(turns) = fields.get("recent_dialogue").and_then(Value::as_array) else {
        return Ok(false);
    };
    let count = turns.len();
    for index in 0..count.saturating_sub(1) {
        if shorten_exchange(fields, index, (160, 400), &fits)? {
            return Ok(true);
        }
    }
    // Drop whole older excerpts before shortening the last exchange. Three
    // characters leave one on either side of the ellipsis for each field.
    for left in (1..=count).rev() {
        if left == 1 && shorten_exchange(fields, 0, (3, 3), &fits)? {
            return Ok(true);
        }
        fields["recent_dialogue"].as_array_mut().unwrap().remove(0);
        if fits(fields)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn shorten_exchange(
    fields: &mut Value,
    index: usize,
    (min_question, min_reply): (usize, usize),
    fits: &impl Fn(&Value) -> Result<bool, String>,
) -> Result<bool, String> {
    let original = fields["recent_dialogue"][index].clone();
    let (Some(question), Some(reply)) = (original["question"].as_str(), original["reply"].as_str())
    else {
        return Ok(false);
    };
    let mut high = question
        .chars()
        .count()
        .saturating_sub(min_question)
        .max(reply.chars().count().saturating_sub(min_reply));
    if high == 0 {
        return Ok(false);
    }
    // Measure against the original text at every step so clipping never
    // nests ellipses or splits a UTF-8 code point.
    let mut try_extra = |extra| {
        let turn = &mut fields["recent_dialogue"][index];
        turn["question"] = crate::chat::dialogue_excerpt(question, min_question + extra).into();
        turn["reply"] = crate::chat::dialogue_excerpt(reply, min_reply + extra).into();
        fits(fields)
    };
    if !try_extra(0)? {
        return Ok(false);
    }
    let mut low = 0;
    while high - low > 1 {
        let mid = low + (high - low) / 2;
        if try_extra(mid)? {
            low = mid;
        } else {
            high = mid;
        }
    }
    try_extra(low)
}

/// Fit the serialized conversation fields while preserving required task inputs.
pub fn fit_context_budget(base: &mut Value, compact_dialogue: bool) -> Result<(), String> {
    if compact_dialogue
        && base.to_string().len() > CONTEXT_BYTES
        && compact_recent_dialogue(base, |v| Ok(v.to_string().len() <= CONTEXT_BYTES))?
    {
        return Ok(());
    }
    while base.to_string().len() > CONTEXT_BYTES {
        if let Some(hosts) = base
            .get_mut("hosts")
            .and_then(Value::as_array_mut)
            .filter(|v| !v.is_empty())
        {
            hosts.pop();
        } else if let Some(entries) = base
            .get_mut("project_memories")
            .and_then(Value::as_array_mut)
            .filter(|v| !v.is_empty())
        {
            entries.pop();
        } else {
            return Err("对话上下文超过 16 KiB 预算。".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{Action, Conversation, Plan};
    use std::collections::BTreeMap;

    #[test]
    fn named_commands_match_the_project_and_preserve_preference_syntax() {
        let (scope, name, op) =
            parse_named_command("请记住 本机 的 “D:\\科研 资料” 的记忆「论文基线」：采用 v2")
                .unwrap()
                .unwrap();
        assert_eq!(scope.host, "本机");
        assert_eq!(scope.workdir, "D:\\科研 资料");
        assert_eq!(name, "论文基线");
        assert_eq!(op, MemoryOperation::Set("采用 v2".into()));
        for (question, expected) in [
            (
                "查看 node-a 的 /data 的记忆「基线」？",
                MemoryOperation::Show,
            ),
            (
                "忘记 node-a 的 /data 的记忆「基线」",
                MemoryOperation::Forget,
            ),
            (
                "记住 a的/p的记忆「基线」：上次的偏好：v1",
                MemoryOperation::Set("上次的偏好：v1".into()),
            ),
        ] {
            assert_eq!(parse_named_command(question).unwrap().unwrap().2, expected);
        }
        for preference in [
            "记住 a 的 /p 的偏好：请补充我的记忆「报告」：使用图表",
            "记住 a的/p的偏好：详细的记忆「报告」：使用图表",
            "查看 a 的 “/论文的记忆「备份」” 的偏好",
            "忘记 a 的 /论文的记忆「备份」 的偏好",
        ] {
            assert!(
                parse_named_command(preference).unwrap().is_none(),
                "{preference}"
            );
            assert!(parse_command(preference).unwrap().is_some());
        }
        for question in [
            "查看系统的记忆占用",
            "讨论 node-a 的 /p，调研主题的记忆「基线」是什么？",
        ] {
            assert!(parse_named_command(question).unwrap().is_none());
        }
        for invalid in [
            "记住 a 的 /p 的记忆「」：v",
            "记住 a 的 /p 的记忆「   」：v",
            "记住 a 的 /p 的记忆「a「b」：v",
            "记住 a 的 /p 的记忆「a」：one\ntwo",
            "查看 a 的 ../p 的记忆「基线」",
            "忘记 a 的 /p 的记忆「基线",
        ] {
            assert!(parse_named_command(invalid).is_err(), "{invalid}");
        }
        let (_, name, _) = parse_named_command("查看 a 的 /p 的记忆「 baseline v2 」")
            .unwrap()
            .unwrap();
        assert_eq!(name, "baseline v2");
        assert!(
            parse_named_command(&format!("查看 a 的 /p 的记忆「{}」", "界".repeat(43))).is_err()
        );
        assert!(
            parse_named_command(&format!("记住 a 的 /p 的记忆「a」：{}", "x".repeat(1025)))
                .is_err()
        );
    }

    #[test]
    fn only_recent_named_memories_fit_the_scoped_serialized_budget() {
        let scope = parse_scope("a 的 /p").unwrap();
        let entries: Vec<_> = (1..=10)
            .map(|version| NamedMemory {
                name: format!("entry{version}"),
                value: "\\".repeat(PREFERENCE_BYTES),
                version,
                updated_at_unix: 99,
            })
            .collect();
        let general = json!({"project_memories":[{"value":"stale"}],"raw_log":"private"});
        assert_eq!(
            model_context_with_memories(general.clone(), None, &entries).unwrap(),
            json!({})
        );
        let output = model_context_with_memories(general, Some((&scope, None)), &entries).unwrap();
        assert!(output.to_string().len() <= CONTEXT_BYTES);
        let memories = output["project_memories"].as_array().unwrap();
        assert_eq!(memories.len(), 7); // Eight escape-heavy values exceed the byte budget.
        assert_eq!(memories[0]["name"], "entry10");
        assert_eq!(memories[0]["source"], "explicit_user");
        assert_eq!(memories.last().unwrap()["version"], 4);
        assert_eq!(output.as_object().unwrap().len(), 2);
    }

    #[test]
    fn legacy_discussion_about_a_named_memory_stays_out_of_general_history() {
        let legacy_question = "查看 a 的 /p 的记忆「基线」";
        let history: Conversation = serde_json::from_value(json!({"turns":[{
            "action":"discuss", "user":legacy_question, "answer":"旧资料",
            "mode":"model","evidence":[]
        }]}))
        .unwrap();
        assert_eq!(history.history().len(), 1);
        assert_eq!(
            history.model_context(&BTreeMap::new())["recent_dialogue"],
            json!([])
        );
    }

    #[test]
    fn requires_a_literal_host_and_absolute_directory_for_memory() {
        let (scope, op) = parse_command("请记住 node-a 的 “/srv/甲 组” 的偏好：优先 DOI")
            .unwrap()
            .unwrap();
        assert_eq!(scope.workdir, "/srv/甲 组");
        assert_eq!(op, MemoryOperation::Set("优先 DOI".into()));
        for bad in [
            "记住项目偏好：中文",
            "忘记 node-a 的 a/b 的偏好",
            "查看 node-a 的 /a/../b 的偏好",
            "查看 node-a 和 node-b 的 /a 的偏好",
            "记住 node-a 的 /a 的偏好：",
        ] {
            assert!(parse_command(bad).is_err(), "{bad}");
        }
        assert!(parse_command(&format!("记住 a 的 /p 的偏好：{}", "字".repeat(342))).is_err());
        assert!(parse_command("查看 node-a 的 CPU").unwrap().is_none());
        let windows =
            discussion_scope(r#"讨论 windows-local 的 "D:\文献 库"：按什么主题检索？"#).unwrap();
        assert_eq!(windows.workdir, r"D:\文献 库");
        assert_eq!(
            discussion_scope(r#"关于 本机 的 "C:\papers"，有哪些整理方式？"#)
                .unwrap()
                .host,
            super::super::node::LOCAL_WINDOWS
        );
        assert!(discussion_scope("关于上次的项目，使用哪种引用样式？").is_none());
        assert!(discussion_scope("关于 node-a 的 /srv，仅作讨论。").is_some());
        assert_eq!(
            discussion_scope("关于 node-a 的 /srv:2026/a,b，如何归档？")
                .unwrap()
                .workdir,
            "/srv:2026/a,b"
        );
    }

    #[test]
    fn scoped_discussion_cannot_request_tools_or_enter_other_conversations() {
        let question = "关于 node-a 的 /srv，应该如何整理报告？";
        let mut conversation = Conversation::default();
        let hosts = BTreeMap::new();
        let mut plan = conversation.local_plan(question, &hosts);
        assert_eq!(plan.action, Action::Discuss);
        plan.message = Some("私有项目偏好".into());
        conversation.apply(plan, question, &hosts, "model").unwrap();
        conversation.record_memory("查看 node-a 的 /srv 的偏好", "私有项目偏好".into());
        conversation.record_job_report("日志", "raw ssh transcript".into());
        let history = conversation.model_context(&hosts);
        assert_eq!(history["recent_dialogue"], json!([]));
        let forged: Plan = serde_json::from_value(json!({"action":"list_hosts"})).unwrap();
        assert_eq!(
            conversation
                .apply(forged, question, &hosts, "model")
                .unwrap()
                .action,
            Action::Discuss
        );
    }

    #[test]
    fn adaptive_dialogue_shortens_earlier_turns_before_losing_the_latest() {
        let old = json!({"question":"旧问题","reply":format!("开始{}结束", "甲".repeat(1200))});
        let new = json!({"question":"新问题","reply":"乙".repeat(1300)});
        let mut fields =
            json!({"recent_dialogue":[old,new],"required":"x".repeat(CONTEXT_BYTES-6100)});
        assert!(fields.to_string().len() > CONTEXT_BYTES);
        fit_context_budget(&mut fields, true).unwrap();
        assert!(fields.to_string().len() <= CONTEXT_BYTES);
        let retained = fields["recent_dialogue"].as_array().unwrap();
        assert_eq!(retained.len(), 2);
        assert_eq!(retained[1], new);
        let excerpt = retained[0]["reply"].as_str().unwrap();
        assert!(excerpt.starts_with("开始") && excerpt.ends_with("结束") && excerpt.contains('…'));
    }

    #[test]
    fn adaptive_dialogue_keeps_both_ends_of_the_last_exchange_at_sixteen_kib() {
        let required = "x".repeat(CONTEXT_BYTES - 900);
        let mut fields = json!({"required":required,"recent_dialogue":[{
            "question":format!("问题{}Q47", "🧪".repeat(520)),
            "reply":format!("结论{}R83", "乙".repeat(1200))
        }]});
        let unchanged = fields.clone();
        assert!(fit_context_budget(&mut fields, false).is_err());
        assert_eq!(fields, unchanged);
        fit_context_budget(&mut fields, true).unwrap();
        assert!(fields.to_string().len() <= CONTEXT_BYTES);
        assert_eq!(fields["required"], required);
        let last = &fields["recent_dialogue"][0];
        for (field, start, end) in [("question", "问题", "Q47"), ("reply", "结论", "R83")] {
            let excerpt = last[field].as_str().unwrap();
            assert!(excerpt.starts_with(start) && excerpt.ends_with(end) && excerpt.contains('…'));
        }
    }

    #[test]
    fn projects_allowlisted_fields_and_spends_the_budget_on_the_latest_discussion() {
        let input = json!({"recent_dialogue": [{"reply":"x".repeat(CONTEXT_BYTES)}, {"reply":"new"}],
            "host_count": 3, "hosts":["node-a"], "raw_log":"secret", "project_preference":{"value":"old"}});
        let general = model_context(input.clone(), None).unwrap();
        assert_eq!(
            general,
            json!({"hosts":["node-a"],"host_count":3,"recent_dialogue":[{"reply":"new"}]})
        );
        let scope = discussion_scope("关于 a 的 /b，后续怎么做").unwrap();
        assert_eq!(
            model_context(input, Some((&scope, None))).unwrap(),
            json!({"project_scope":{"host":"a","workdir":"/b"}})
        );
    }
}

//! User-authored project preferences. The current turn must name both parts
//! of the scope. Neither a previous host selection nor tool output can bind it.
use serde::Serialize;
use serde_json::{json, Value};

const PREFERENCE_BYTES: usize = 1024;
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

fn parse_scope(input: &str) -> Option<ProjectScope> {
    let (host, workdir) = input.trim().split_once('的')?;
    let host = host.trim();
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
    Some(ProjectScope {
        host: host.into(),
        workdir: workdir.into(),
    })
}

/// A malformed explicit write is handled locally so its contents do not enter
/// a provider request. Ordinary read-only questions beginning with 查看 still route normally.
pub fn parse_command(question: &str) -> Result<Option<(ProjectScope, MemoryOperation)>, String> {
    let question = question
        .trim()
        .strip_prefix('请')
        .unwrap_or(question.trim())
        .trim_start();
    let (target, operation) = if let Some(rest) = question.strip_prefix("记住") {
        let mut delimiters = rest.match_indices("的偏好").filter_map(|(i, word)| {
            let tail = rest[i + word.len()..]
                .trim_start()
                .strip_prefix([':', '：'])?;
            Some((&rest[..i], tail.trim()))
        });
        let (scope, value) = delimiters.next().ok_or(USAGE)?;
        if value.is_empty() || value.len() > PREFERENCE_BYTES || value.chars().any(char::is_control)
        {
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
    mut base: Value,
    project: Option<(&ProjectScope, Option<&Preference>)>,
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
    } else {
        let fields = base.as_object_mut().ok_or("对话上下文格式无效。")?;
        fields.retain(|key, _| {
            matches!(
                key.as_str(),
                "hosts" | "host_count" | "focus" | "last_metric" | "recent_dialogue" | "past_turns"
            )
        });
    }
    while base.to_string().len() > CONTEXT_BYTES {
        if let Some(dialogue) = base["recent_dialogue"]
            .as_array_mut()
            .filter(|v| !v.is_empty())
        {
            dialogue.remove(0);
        } else if let Some(hosts) = base["hosts"].as_array_mut().filter(|v| !v.is_empty()) {
            hosts.pop();
        } else {
            return Err("对话上下文超过 16 KiB 预算。".into());
        }
    }
    Ok(base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{Action, Conversation, Plan};
    use std::collections::BTreeMap;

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

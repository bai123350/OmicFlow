//! Explicit user interventions. Model responses cannot enter this command path.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlAction {
    Pause,
    Resume,
    Cancel,
    Supplement,
}

impl ControlAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pause => "pause",
            Self::Resume => "resume",
            Self::Cancel => "cancel",
            Self::Supplement => "supplement",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pause => "暂停任务",
            Self::Resume => "恢复任务",
            Self::Cancel => "取消任务",
            Self::Supplement => "补充要求",
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Intervention<'a> {
    pub task: &'a str,
    pub revision: Option<i64>,
    pub action: ControlAction,
    pub text: &'a str,
}

pub fn parse(question: &str) -> Option<Result<Intervention<'_>, String>> {
    use ControlAction::*;
    let (action, tail) = [Pause, Resume, Cancel, Supplement]
        .iter()
        .find_map(|&action| {
            let tail = question.strip_prefix(action.label())?;
            (tail.is_empty() || tail.starts_with(char::is_whitespace))
                .then_some((action, tail.trim()))
        })?;
    let (binding, text) = tail.split_once(['：', ':']).unwrap_or((tail, ""));
    let mut fields = binding.split_whitespace();
    let task = fields.next().unwrap_or_default();
    let revision = fields.next().map(|s| s.parse::<i64>()).transpose();
    let usage = || {
        Err(format!(
            "请输入「{} 任务编号{}」。编号后可附当前控制修订号。",
            action.label(),
            if action == Supplement {
                "：具体要求"
            } else {
                ""
            }
        ))
    };
    let Ok(revision) = revision else {
        return Some(usage());
    };
    if !super::runtime::valid_id(task)
        || fields.next().is_some()
        || revision.is_some_and(|v| v < 0)
        || (action == Supplement) == text.trim().is_empty()
        || (action != Supplement && binding != tail)
    {
        return Some(usage());
    }
    Some(Ok(Intervention {
        task,
        revision,
        action,
        text: text.trim(),
    }))
}

/// Select an entire research report or one bound step for citation and log lookup.
pub fn trace_query(question: &str) -> Option<Result<(&str, Option<usize>), String>> {
    let tail = question.strip_prefix("任务溯源")?;
    if !tail.is_empty() && !tail.starts_with(char::is_whitespace) {
        return None;
    }
    let mut fields = tail.split_whitespace();
    let id = fields.next().unwrap_or_default();
    let usage = "请使用「任务溯源 任务编号」或「任务溯源 任务编号 第2步」。";
    if !super::runtime::valid_id(id) {
        return Some(Err(usage.into()));
    }
    let ordinal = match fields.next() {
        None => None,
        Some(field) => match field
            .strip_prefix('第')
            .and_then(|s| s.strip_suffix('步'))
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|n| *n > 0)
        {
            Some(n) => Some(n),
            None => return Some(Err(usage.into())),
        },
    };
    Some(if fields.next().is_none() {
        Ok((id, ordinal))
    } else {
        Err(usage.into())
    })
}

/// Parse field names from an explicit supplement to the metrics contract.
pub fn metric_additions(text: &str) -> Result<Vec<String>, String> {
    let Some(fields) = text
        .trim()
        .strip_prefix("指标")
        .and_then(|tail| tail.trim_start().strip_prefix([':', '：']))
    else {
        return Ok(Vec::new());
    };
    super::mixed::metric_names(fields)
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "00000000-0000-4000-8000-000000000001";

    #[test]
    fn explicit_task_and_optional_revision_are_checked_before_mutation() {
        let q = format!("补充要求 {ID} 0：指标：accuracy、F1");
        let command = parse(&q).unwrap().unwrap();
        assert_eq!(
            (command.task, command.revision, command.action),
            (ID, Some(0), ControlAction::Supplement)
        );
        assert_eq!(metric_additions(command.text).unwrap(), ["accuracy", "F1"]);
        assert_eq!(
            parse(&format!("暂停任务 {ID}")).unwrap().unwrap().revision,
            None
        );
        assert!(parse("取消任务会影响其他项目吗？").is_none());
        for invalid in [
            format!("暂停任务 {ID} -1"),
            format!("取消任务 {ID}：理由"),
            format!("补充要求 {ID}："),
            "暂停任务 node-a".into(),
        ] {
            assert!(parse(&invalid).unwrap().is_err());
        }
        assert!(metric_additions("指标：,").is_err());
    }
}

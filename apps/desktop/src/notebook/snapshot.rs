//! Only fields selected from a saved revision may enter the chat attachment.
//! Keep this wire format independent of Book, Output and live kernel state.
use super::{Language, Record, STALE};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Selection {
    id: String,
    code: bool,
    output: bool,
}

#[derive(Serialize)]
pub(crate) struct Snapshot {
    language: &'static str,
    revision: i64,
    cells: Vec<Excerpt>,
}

#[derive(Serialize)]
struct Excerpt {
    id: String,
    number: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output: Option<Text>,
}

#[derive(Serialize)]
struct Text {
    count: u32,
    ok: bool,
    historical: bool,
    text: String,
}

pub(super) fn preview(
    record: &Record,
    language: Language,
    revision: i64,
    selections: Vec<Selection>,
    epoch: Option<&str>,
) -> Result<Snapshot, String> {
    if revision <= 0 || revision != record.revision {
        return Err(STALE.into());
    }
    if selections.is_empty() || selections.len() > record.book.cells.len() {
        return Err("请选择已保存单元的代码或文本输出。".into());
    }
    let mut selected = HashMap::new();
    for selection in selections {
        if !(selection.output || selection.code)
            || selected
                .insert(selection.id, (selection.code, selection.output))
                .is_some()
        {
            return Err("单元选择无效，请重新勾选。".into());
        }
    }
    let mut cells = Vec::new();
    for (index, cell) in record.book.cells.iter().enumerate() {
        let Some((code, output)) = selected.remove(&cell.id) else {
            continue;
        };
        if code && cell.code.trim().is_empty() {
            return Err("所选单元没有可分享的代码。".into());
        }
        let text = if output {
            let o = cell
                .output
                .as_ref()
                .filter(|o| !o.text.trim().is_empty())
                .ok_or("所选单元没有可分享的文本输出。")?;
            Some(Text {
                count: o.count,
                ok: o.ok,
                historical: Some(o.epoch.as_str()) != epoch,
                text: o.text.clone(),
            })
        } else {
            None
        };
        cells.push(Excerpt {
            id: cell.id.clone(),
            number: index + 1,
            code: code.then(|| cell.code.clone()),
            output: text,
        });
    }
    if !selected.is_empty() {
        return Err(STALE.into());
    }
    Ok(Snapshot {
        language: language.name(),
        revision,
        cells,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, to_value};

    fn sample() -> Record {
        let mut book =
            super::super::tests::notebook(&["secret source", "shared code", "hidden cell"]);
        let result = book.cells[0].output.as_mut().unwrap();
        result.text = "shared text".into();
        result.image = Some("private plot".into());
        book.cells[1].output.as_mut().unwrap().text = "secret result".into();
        Record { revision: 7, book }
    }

    #[test]
    fn attachment_omits_unselected_fields_kernel_and_server_context() {
        let record = sample();
        let first = &record.book.cells[0].id;
        let second = &record.book.cells[1].id;
        let choices = vec![
            Selection {
                id: second.clone(),
                code: true,
                output: false,
            },
            Selection {
                id: first.clone(),
                code: false,
                output: true,
            },
        ];
        let snapshot = preview(&record, Language::Python, 7, choices, None).unwrap();
        let response = to_value(super::super::Reply::Preview(snapshot)).unwrap();
        assert_eq!(
            response,
            json!({"language":"python","revision":7,"cells":[
                {"id":first,"number":1,"output":{"text":"shared text","count":1,"ok":true,"historical":true}},
                {"id":second,"number":2,"code":"shared code"}
            ]})
        );
    }

    #[test]
    fn reject_stale_ambiguous_and_unsaved_selections() {
        let mut record = sample();
        let id = record.book.cells[0].id.clone();
        let choice = || Selection {
            id: id.clone(),
            code: true,
            output: true,
        };
        let bad = |revision, selections| {
            preview(&record, Language::R, revision, selections, None).is_err()
        };
        assert!(bad(6, vec![choice()]));
        assert!(bad(7, vec![]));
        assert!(bad(7, vec![choice(), choice()]));
        assert!(bad(
            7,
            vec![Selection {
                id: "unknown".into(),
                ..choice()
            }]
        ));
        assert!(bad(
            7,
            vec![Selection {
                code: false,
                output: false,
                ..choice()
            }]
        ));
        let both = preview(&record, Language::R, 7, vec![choice()], Some("old")).unwrap();
        assert!(!both.cells[0].output.as_ref().unwrap().historical);
        record.book.cells[0].output = None;
        assert!(preview(&record, Language::R, 7, vec![choice()], None).is_err());
        assert!(serde_json::from_value::<Selection>(json!({
            "id":id,"code":true,"output":false,"text":"spoofed"
        }))
        .is_err());
    }
}

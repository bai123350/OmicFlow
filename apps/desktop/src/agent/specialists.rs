use super::service::DesktopAgent;
use crate::{models, storage::chat::ChatStore};
use kagent_core::{
    agent::{
        research_loop::{AgentRun, Phase, ResearchOutcome},
        valid_request_id,
    },
    chat::ChatTurn,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::json;

const TABLE: &str = "CREATE TABLE IF NOT EXISTS desktop_specialists (
    id TEXT PRIMARY KEY, name TEXT NOT NULL, instructions TEXT NOT NULL
)";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Specialist {
    pub id: String,
    pub name: String,
    pub instructions: String,
    pub builtin: bool,
}

fn builtins() -> impl Iterator<Item = Specialist> {
    [
        ("methods-reviewer", "研究方法审读", "阅读用户提供的研究问题或方法。检查研究设计、比较条件和推断依据，指出影响结论的关键假设，并提出可复查的改进建议。"),
        ("research-editor", "科研写作编辑", "根据作者提供的材料改进科学表达。保留原意、数值和证据边界，将需要作者确认的内容单独指出。"),
    ].into_iter().map(|(id,name,instructions)| Specialist {
        id:id.into(), name:name.into(), instructions:instructions.into(), builtin:true,
    })
}

fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Specialist> {
    Ok(Specialist {
        id: row.get(0)?,
        name: row.get(1)?,
        instructions: row.get(2)?,
        builtin: false,
    })
}

pub(crate) fn find(conn: &Connection, id: &str) -> Result<Specialist, String> {
    if let Some(profile) = builtins().find(|p| p.id == id) {
        return Ok(profile);
    }
    conn.execute_batch(TABLE).map_err(|e| e.to_string())?;
    conn.query_row(
        "SELECT id,name,instructions FROM desktop_specialists WHERE id=?1",
        [id],
        from_row,
    )
    .optional()
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "专家已删除，请重新选择。".into())
}

pub(crate) async fn load_by_id(store: &ChatStore, id: &str) -> Result<Specialist, String> {
    let id = id.to_owned();
    store.run(move |conn| find(&conn, &id)).await
}

#[tauri::command]
pub(crate) async fn list_specialists(
    store: tauri::State<'_, ChatStore>,
) -> Result<Vec<Specialist>, String> {
    store
        .run(|conn| {
            conn.execute_batch(TABLE).map_err(|e| e.to_string())?;
            let mut query = conn
                .prepare("SELECT id,name,instructions FROM desktop_specialists ORDER BY rowid")
                .map_err(|e| e.to_string())?;
            let mut profiles: Vec<_> = builtins().collect();
            for row in query.query_map([], from_row).map_err(|e| e.to_string())? {
                profiles.push(row.map_err(|e| e.to_string())?);
            }
            Ok(profiles)
        })
        .await
}

fn check_original(conn: &Connection, original: &Specialist) -> Result<(), String> {
    let current = find(conn, &original.id)?;
    if current.builtin {
        return Err("内置专家只能查看，请创建自定义专家。".into());
    }
    if &current != original {
        return Err("专家已在其他窗口更改，请重新打开专家设置。".into());
    }
    Ok(())
}

fn save(
    conn: &mut Connection,
    previous: Option<Specialist>,
    name: &str,
    instructions: &str,
) -> Result<Specialist, String> {
    let name = name.trim();
    let instructions = instructions.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err("专家名称需要 1 至 80 个字符。".into());
    }
    if instructions.is_empty() || instructions.len() > 8192 {
        return Err("请填写专家指令，最多 8 KiB。".into());
    }
    if models::contains_provider_key(name) || models::contains_provider_key(instructions) {
        return Err("请从专家配置中移除模型凭据。".into());
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    tx.execute_batch(TABLE).map_err(|e| e.to_string())?;
    let id = if let Some(original) = previous {
        check_original(&tx, &original)?;
        tx.execute(
            "UPDATE desktop_specialists SET name=?2,instructions=?3 WHERE id=?1",
            params![original.id, name, instructions],
        )
        .map_err(|e| e.to_string())?;
        original.id
    } else {
        let id = uuid::Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO desktop_specialists(id,name,instructions) VALUES(?1,?2,?3)",
            params![id, name, instructions],
        )
        .map_err(|e| e.to_string())?;
        id
    };
    tx.commit().map_err(|e| e.to_string())?;
    Ok(Specialist {
        id,
        name: name.into(),
        instructions: instructions.into(),
        builtin: false,
    })
}

#[tauri::command]
pub(crate) async fn save_specialist(
    store: tauri::State<'_, ChatStore>,
    previous: Option<Specialist>,
    name: String,
    instructions: String,
) -> Result<Specialist, String> {
    store
        .run(move |mut conn| save(&mut conn, previous, &name, &instructions))
        .await
}

fn remove(conn: &mut Connection, previous: Specialist) -> Result<(), String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    check_original(&tx, &previous)?;
    if super::templates::uses_specialist(&tx, &previous.id)? {
        return Err("已有工作流使用这个专家，请先更改相应的工作流步骤。".into());
    }
    tx.execute("DELETE FROM desktop_specialists WHERE id=?1", [previous.id])
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn delete_specialist(
    store: tauri::State<'_, ChatStore>,
    previous: Specialist,
) -> Result<(), String> {
    store.run(move |mut conn| remove(&mut conn, previous)).await
}

pub(crate) async fn consult(
    agent: &DesktopAgent<'_>,
    id: &str,
    question: &str,
    request_id: Option<&str>,
) -> Result<ChatTurn, String> {
    let request = request_id
        .filter(|id| valid_request_id(id))
        .ok_or("专家咨询需要有效请求编号。")?;
    let _running = agent.store.start_review(request)?;
    let (revision, mut chat) = agent.store.load().await?;
    let selected = agent.store.model_for_turn(agent.model_selection).await?;
    let binding = json!(["specialist", id, agent.console.project, selected]).to_string();
    if let Some(prior) = chat.cached_review(request, &binding, question)? {
        return Ok(prior);
    }
    let profile = load_by_id(agent.store, id).await?;
    let run = AgentRun::single_decision(agent.run_settings().await?);
    let answer = models::run_agent_task(
        &selected,
        question,
        kagent_core::chat::trace::AgentDispatch {
            project: agent.console.project.map(str::to_owned),
            workflow: None,
            specialist: Some(profile.reference()),
            instructions: profile.instructions,
            reply: None,
        },
        || agent.report_progress(&run, Phase::Thinking, None),
    )
    .await?;
    let turn = chat.record_paper_reading(
        request,
        binding,
        question,
        ResearchOutcome {
            run,
            answer: format!("专家咨询 · {}\n\n{}", profile.name, answer),
            source_urls: vec![],
            research_tool: None,
        },
    );
    agent.store.save(revision, chat).await?;
    Ok(turn)
}

impl Specialist {
    pub(super) fn reference(&self) -> kagent_core::chat::trace::SpecialistRef {
        kagent_core::chat::trace::SpecialistRef {
            id: self.id.clone(),
            name: self.name.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn custom_updates_require_the_current_record_and_builtins_are_read_only() {
        let mut db = crate::storage::test_connection();
        let builtin = builtins().next().unwrap();
        assert!(save(&mut db, Some(builtin.clone()), "改写", "要求").is_err());
        assert!(remove(&mut db, builtin).is_err());
        let first = save(&mut db, None, "初稿", "研读研究问题").unwrap();
        let revised = save(&mut db, Some(first.clone()), "编辑", "按原意编辑").unwrap();
        assert_eq!(first.id, revised.id);
        assert!(remove(&mut db, first).is_err());
        assert_eq!(find(&db, &revised.id).unwrap(), revised);
        remove(&mut db, revised.clone()).unwrap();
        assert!(find(&db, &revised.id).is_err());
    }
}

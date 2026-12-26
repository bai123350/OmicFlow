mod protocol;

use super::service::DesktopAgent;
use crate::{
    local_environment::{self, Tool},
    models,
    storage::{chat::ChatStore, research_settings},
};
use kagent_core::{
    agent::{
        research::MAX_PAPER_MATERIAL_BYTES,
        research_loop::{AgentRun, Phase, ResearchOutcome, StopReason},
        valid_request_id,
    },
    chat::{ChatTurn, Conversation},
};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const SECTION: &str = "acp_profiles";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Profile {
    id: String,
    name: String,
    command: String,
    args: Vec<String>,
}

fn executable(path: &Path) -> Result<(), String> {
    let message = "请填写已安装的本机可执行程序绝对路径，或填写 node 使用本机环境设置。";
    let path_text = path.to_str().ok_or(message)?;
    if !path.is_absolute() || path_text.len() > 2048 || path_text.chars().any(char::is_control) {
        return Err(message.into());
    }
    #[cfg(windows)]
    if !kagent_core::agent::research::valid_local_research_path(path_text)
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return Err(message.into());
    }
    let metadata = path.metadata().map_err(|_| message)?;
    if !metadata.is_file() {
        return Err(message.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err(message.into());
        }
    }
    Ok(())
}

impl Profile {
    fn validate(&self) -> Result<(), String> {
        if self.name.is_empty()
            || self.name.chars().count() > 80
            || self.name.chars().any(char::is_control)
        {
            return Err("Agent 名称需要 1 至 80 个字符。".into());
        }
        if self.args.len() > 64
            || self
                .args
                .iter()
                .any(|arg| arg.len() > 4096 || arg.chars().any(char::is_control))
            || self.args.iter().map(String::len).sum::<usize>() > 16384
        {
            return Err("每行填写一个启动参数，最多 64 项，共 16 KiB。".into());
        }
        let credentials = models::CredentialSnapshot::read();
        if [&self.name, &self.command]
            .into_iter()
            .chain(&self.args)
            .any(|field| credentials.contains_key(field))
        {
            return Err("请从外部 Agent 配置中移除模型凭据。".into());
        }
        if self.command != "node" {
            executable(Path::new(&self.command))?;
        }
        Ok(())
    }

    async fn program(&self, store: &ChatStore) -> Result<PathBuf, String> {
        self.validate()?;
        let path = if self.command == "node" {
            local_environment::resolve(store, Tool::Node)
                .await?
                .ok_or("未检测到 Node，请在本机环境设置中指定其可执行文件。")?
        } else {
            PathBuf::from(&self.command)
        };
        executable(&path)?;
        Ok(path)
    }

    fn binding(&self, program: &Path, project: Option<&str>, session: i64) -> String {
        let launch = json!([self.command, self.args, program]).to_string();
        let digest = format!("{:x}", Sha256::digest(launch.as_bytes()));
        json!(["acp", self.id, digest, project, session]).to_string()
    }
}

fn list(conn: &Connection) -> Result<Vec<Profile>, String> {
    research_settings::read(conn, SECTION)
}

fn change(
    conn: &mut Connection,
    previous: Option<&Profile>,
    next: Option<&Profile>,
) -> Result<(), String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let mut profiles = list(&tx)?;
    match previous {
        Some(original) => {
            let index = profiles
                .iter()
                .position(|p| p == original)
                .ok_or("此 Agent 已更改或删除，请刷新列表后重试。")?;
            if let Some(profile) = next {
                profiles[index] = profile.clone();
            } else {
                profiles.remove(index);
            }
        }
        None => profiles.push(next.ok_or("缺少外部 Agent 配置。")?.clone()),
    }
    research_settings::write(&tx, SECTION, &profiles)?;
    tx.commit().map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn list_acp_agents(
    store: tauri::State<'_, ChatStore>,
) -> Result<Vec<Profile>, String> {
    store.run(|conn| list(&conn)).await
}

#[tauri::command]
pub(crate) async fn save_acp_agent(
    store: tauri::State<'_, ChatStore>,
    name: String,
    command: String,
    args: Vec<String>,
    previous: Option<Profile>,
) -> Result<Profile, String> {
    let profile = Profile {
        id: previous
            .as_ref()
            .map(|p| p.id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        name: name.trim().into(),
        command: command.trim().into(),
        args,
    };
    profile.validate()?;
    store
        .run(move |mut conn| {
            change(&mut conn, previous.as_ref(), Some(&profile))?;
            Ok(profile)
        })
        .await
}

#[tauri::command]
pub(crate) async fn delete_acp_agent(
    store: tauri::State<'_, ChatStore>,
    previous: Profile,
) -> Result<(), String> {
    store
        .run(move |mut conn| change(&mut conn, Some(&previous), None))
        .await
}

async fn profile(store: &ChatStore, id: &str) -> Result<Profile, String> {
    let id = id.to_owned();
    store
        .run(move |conn| {
            list(&conn)?
                .into_iter()
                .find(|p| p.id == id)
                .ok_or_else(|| "找不到所选的外部 Agent，请重新选择。".into())
        })
        .await
}

#[tauri::command]
pub(crate) async fn test_acp_agent(
    store: tauri::State<'_, ChatStore>,
    id: String,
) -> Result<protocol::PeerInfo, String> {
    let profile = profile(&store, &id).await?;
    let program = profile.program(&store).await?;
    protocol::probe(&program, &profile.args).await
}

fn prompt_blocks(chat: &Conversation, binding: &str, question: &str) -> Value {
    // Notebook consent is per excerpt and per turn. Do not prepend a previous
    // output to a code-only selection or replay it on a later chat message.
    const NOTEBOOK: &str = "\n[OmicFlow notebook]\n";
    if question.contains(NOTEBOOK) {
        return json!([{"type":"text","text":question}]);
    }
    let credentials = models::CredentialSnapshot::read();
    let mut prior: Vec<_> = chat
        .history()
        .iter()
        .rev()
        .filter(|turn| {
            turn.request_id
                .as_deref()
                .and_then(|id| chat.review_binding(id))
                == Some(binding)
                && !turn.user.contains(NOTEBOOK)
                && !credentials.contains_key(&turn.user)
                && !credentials.contains_key(&turn.answer)
                && turn.mode != "replay"
                && turn
                    .agent_run
                    .is_some_and(|run| run.stop_reason == StopReason::Completed)
        })
        .take(4)
        .map(|turn| {
            json!({
                "user":crate::research::byte_prefix(&turn.user,1024),
                "assistant":crate::research::byte_prefix(&turn.answer,2048),
            })
        })
        .collect();
    prior.reverse();
    let mut blocks = Vec::new();
    if !prior.is_empty() {
        blocks.push(json!({"type":"text","text":format!("同一外部 Agent 在本会话的最近对话摘录：\n{}",Value::Array(prior))}));
    }
    blocks.push(json!({"type":"text","text":question}));
    Value::Array(blocks)
}

pub(crate) async fn consult(
    agent: &DesktopAgent<'_>,
    id: &str,
    question: &str,
    request_id: Option<&str>,
) -> Result<ChatTurn, String> {
    let session = agent
        .session_id
        .filter(|id| *id > 0)
        .ok_or("请先打开对话再使用外部 Agent。")?;
    let request = request_id
        .filter(|id| valid_request_id(id))
        .ok_or("外部 Agent 对话需要有效请求编号。")?;
    if question.trim().is_empty()
        || question.len() > MAX_PAPER_MATERIAL_BYTES
        || models::contains_provider_key(question)
        || agent
            .console
            .project
            .is_some_and(|p| p.trim().is_empty() || p.len() > 2048)
    {
        return Err("请提供有效项目和不含凭据的文本（最多 16 KiB）。".into());
    }
    let guard = agent.store.start_review(request)?;
    let (revision, mut chat) = agent.store.load().await?;
    let profile = profile(agent.store, id).await?;
    crate::project_permissions::ensure(
        agent.store,
        agent.console.project,
        crate::project_permissions::Capability::Acp,
    )
    .await?;
    let program = profile.program(agent.store).await?;
    let binding = profile.binding(&program, agent.console.project, session);
    if let Some(old) = chat.cached_review(request, &binding, question)? {
        return Ok(old);
    }
    let mut run = AgentRun::single_decision(agent.run_settings().await?);
    let stop = guard.allow_stop();
    agent.report_progress(&run, Phase::Thinking, Some(&profile.name));
    let result = protocol::prompt(
        &program,
        &profile.args,
        prompt_blocks(&chat, &binding, question),
        stop,
    )
    .await;
    let stopped = guard.finish_stop();
    let (text, reason) = match result {
        Ok(reply) if !models::contains_provider_key(&reply.text) => (reply.text, reply.reason),
        Ok(_) => (
            "外部 Agent 返回了模型凭据，回复已丢弃。".into(),
            "error".into(),
        ),
        Err(message) => (message, "error".into()),
    };
    let reason = if stopped { "cancelled" } else { &reason };
    let label = match reason {
        "end_turn" => "",
        "cancelled" => {
            run.stop_reason = StopReason::UserStopped;
            " · 已停止"
        }
        "max_turn_requests" | "max_tokens" => {
            run.stop_reason = StopReason::IterationLimit;
            " · 达到外部 Agent 上限"
        }
        "refusal" => {
            run.stop_reason = StopReason::ModelError;
            " · 外部 Agent 拒绝了本次请求"
        }
        _ => {
            run.stop_reason = StopReason::ModelError;
            " · 连接或回复失败"
        }
    };
    let answer = format!("外部 Agent · {}{label}\n\n{text}", profile.name);
    let turn = chat.record_paper_reading(
        request,
        binding,
        question,
        ResearchOutcome {
            run,
            answer,
            source_urls: Vec::new(),
            research_tool: None,
        },
    );
    agent.store.save(revision, chat).await?;
    Ok(turn)
}

#[cfg(test)]
mod tests;

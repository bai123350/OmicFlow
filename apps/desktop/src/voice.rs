//! Voice is a scoped input/output device. It has no research or task capability.
//! A final utterance can be taken once. Neither audio nor partial transcripts go to disk.
use crate::{
    models,
    project_permissions::{self, Capability},
    projects::ProjectStore,
    storage::chat::ChatStore,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{Emitter, State, WebviewWindow};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

mod engine;
#[cfg(test)]
mod tests;

const EXPIRED: &str = "语音对话已结束或已切换课题，请重新开启。";
const MAX_TEXT: usize = 2000;
const PENDING_LIMIT: usize = 16;
const PENDING_TTL: Duration = Duration::from_secs(120);

#[derive(Default, Clone)]
pub(crate) struct VoiceSessions(Arc<Mutex<Option<Session>>>);

#[derive(Serialize)]
struct Scope {
    voice_id: String,
    project_path: String,
    session_id: i64,
}

struct Utterance {
    id: String,
    text: String,
    created: Instant,
}

struct Session {
    scope: Arc<Scope>,
    finals: VecDeque<Utterance>,
    commands: mpsc::Sender<Command>,
    // Dropping this sender cancels the child, including during startup or a blocked write.
    _cancel: oneshot::Sender<()>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Command {
    Play { text: String, playback_id: String },
    Pause,
    Resume,
}

#[derive(Deserialize, Serialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Listening,
    Partial,
    Final,
    Speaking,
    Paused,
    Ended,
    Warning,
    Error,
    Stopped,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    kind: Kind,
    #[serde(default)]
    text: String,
    #[serde(default)]
    playback_id: Option<String>,
}

#[derive(Serialize, Clone)]
struct Event<'a> {
    #[serde(flatten)]
    scope: &'a Scope,
    seq: u64,
    kind: &'a Kind,
    text: &'a str,
    playback_id: Option<&'a str>,
    utterance_id: Option<&'a str>,
}

impl Session {
    fn queue(&mut self, text: String, now: Instant) -> String {
        let id = Uuid::new_v4().to_string();
        if self.finals.len() == PENDING_LIMIT {
            self.finals.pop_front();
        }
        self.finals.push_back(Utterance {
            id: id.clone(),
            text,
            created: now,
        });
        id
    }
}

impl VoiceSessions {
    pub(crate) fn close(&self) {
        self.0.lock().unwrap().take();
    }

    fn remove(&self, scope: &Arc<Scope>) {
        let mut slot = self.0.lock().unwrap();
        if slot.as_ref().is_some_and(|s| Arc::ptr_eq(&s.scope, scope)) {
            slot.take();
        }
    }

    fn active(&self, id: &str) -> Result<Arc<Scope>, String> {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .filter(|s| s.scope.voice_id == id)
            .map(|s| s.scope.clone())
            .ok_or_else(|| EXPIRED.to_owned())
    }

    fn send(&self, scope: &Arc<Scope>, command: Command) -> Result<(), String> {
        let guard = self.0.lock().unwrap();
        let session = guard
            .as_ref()
            .filter(|s| Arc::ptr_eq(&s.scope, scope))
            .ok_or(EXPIRED)?;
        session
            .commands
            .try_send(command)
            .map_err(|_| "本机语音服务繁忙或已关闭。".to_owned())
    }

    pub(crate) fn consume(
        &self,
        voice_id: &str,
        project_path: &str,
        session_id: i64,
        utterance_id: &str,
    ) -> Result<String, String> {
        let mut guard = self.0.lock().unwrap();
        let session = guard
            .as_mut()
            .filter(|s| {
                s.scope.voice_id == voice_id
                    && s.scope.project_path == project_path
                    && s.scope.session_id == session_id
            })
            .ok_or(EXPIRED)?;
        let i = session
            .finals
            .iter()
            .position(|t| t.id == utterance_id)
            .ok_or("这句话已处理或已过期。")?;
        let item = session.finals.remove(i).unwrap();
        if item.created.elapsed() > PENDING_TTL {
            return Err("语音输入已过期，请重新说。".into());
        }
        Ok(item.text)
    }

    fn accept(&self, scope: &Arc<Scope>, message: &Message) -> Result<Option<String>, String> {
        let mut guard = self.0.lock().unwrap();
        let session = guard
            .as_mut()
            .filter(|s| Arc::ptr_eq(&s.scope, scope))
            .ok_or(EXPIRED)?;
        Ok((message.kind == Kind::Final)
            .then(|| session.queue(message.text.clone(), Instant::now())))
    }
}

fn foreground(window: &WebviewWindow) -> Result<(), String> {
    if window.label() != "main" || !window.is_focused().unwrap_or(false) {
        return Err("语音只在当前主窗口启用。".into());
    }
    Ok(())
}

async fn validate(scope: &Scope, store: &ChatStore, projects: &ProjectStore) -> Result<(), String> {
    projects.registered_name(scope.project_path.clone()).await?;
    store.verify_session(Some(scope.session_id)).await?;
    project_permissions::ensure(store, Some(&scope.project_path), Capability::PowerShell).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn voice_start(
    voice_id: String,
    project_path: String,
    session_id: i64,
    language: String,
    window: WebviewWindow,
    sessions: State<'_, VoiceSessions>,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<(), String> {
    foreground(&window)?;
    if !cfg!(windows) {
        return Err("离线语音暂仅支持 Windows 桌面。".into());
    }
    if Uuid::parse_str(&voice_id).is_err() || !matches!(language.as_str(), "zh-CN" | "en-US") {
        return Err("语音会话或识别语言无效。".into());
    }
    let scope = Arc::new(Scope {
        voice_id,
        project_path,
        session_id,
    });
    let (tx, rx) = mpsc::channel(8);
    let (stop, cancelled) = oneshot::channel();
    // Reserve this generation before asynchronous validation, so closing the window
    // while SQLite is busy will never start the microphone after its owner has gone.
    {
        let mut slot = sessions.0.lock().unwrap();
        if slot
            .as_ref()
            .is_some_and(|session| session.scope.voice_id == scope.voice_id)
        {
            return Err("语音会话已启动。".into());
        }
        *slot = Some(Session {
            scope: scope.clone(),
            finals: VecDeque::new(),
            commands: tx,
            _cancel: stop,
        });
    }
    let result = validate(&scope, &store, &projects)
        .await
        .and_then(|()| foreground(&window));
    if let Err(error) = result {
        sessions.remove(&scope);
        return Err(error);
    }
    let sessions = sessions.inner().clone();
    let store = store.inner().clone();
    tauri::async_runtime::spawn(async move {
        let mut seq = 0;
        let mut emit = |m: &Message, id: Option<&str>| {
            seq += 1;
            window
                .emit_to(
                    "main",
                    "voice-state",
                    Event {
                        scope: &scope,
                        seq,
                        kind: &m.kind,
                        text: &m.text,
                        playback_id: m.playback_id.as_deref(),
                        utterance_id: id,
                    },
                )
                .map_err(|_| "语音窗口已关闭。".to_owned())
        };
        let result = {
            let receive = |message: Message| {
                let utterance_id = sessions.accept(&scope, &message)?;
                emit(&message, utterance_id.as_deref())
            };
            tokio::select! {
                biased;
                _ = cancelled => Ok(()),
                result = engine::run(language, rx, receive) => result,
                error = monitor(&scope, &store) => Err(error),
            }
        };
        if let Err(error) = result {
            if sessions
                .active(&scope.voice_id)
                .is_ok_and(|s| Arc::ptr_eq(&scope, &s))
            {
                let _ = emit(
                    &Message {
                        kind: Kind::Error,
                        text: error,
                        playback_id: None,
                    },
                    None,
                );
            }
        }
        sessions.remove(&scope);
        let _ = emit(
            &Message {
                kind: Kind::Stopped,
                text: String::new(),
                playback_id: None,
            },
            None,
        );
    });
    Ok(())
}

// Session selection and project permissions can also change in another desktop process.
async fn monitor(scope: &Scope, store: &ChatStore) -> String {
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        if let Err(error) = store.verify_session(Some(scope.session_id)).await {
            return error;
        }
        if let Err(error) =
            project_permissions::ensure(store, Some(&scope.project_path), Capability::PowerShell)
                .await
        {
            return error;
        }
    }
}

#[tauri::command]
pub(crate) fn voice_stop(
    window: WebviewWindow,
    sessions: State<'_, VoiceSessions>,
    voice_id: String,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err(EXPIRED.into());
    }
    if let Ok(scope) = sessions.active(&voice_id) {
        sessions.remove(&scope);
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn voice_play(
    window: WebviewWindow,
    sessions: State<'_, VoiceSessions>,
    voice_id: String,
    playback_id: String,
    text: String,
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
) -> Result<(), String> {
    foreground(&window)?;
    let scope = sessions.active(&voice_id)?;
    if Uuid::parse_str(&playback_id).is_err()
        || text.trim().is_empty()
        || text.chars().count() > MAX_TEXT
        || models::contains_provider_key(&text)
    {
        return Err("朗读内容无效、超过 2000 字或包含凭据。".into());
    }
    validate(&scope, &store, &projects).await?;
    sessions.send(&scope, Command::Play { text, playback_id })
}

#[tauri::command]
pub(crate) fn voice_pause(
    window: WebviewWindow,
    sessions: State<'_, VoiceSessions>,
    voice_id: String,
) -> Result<(), String> {
    foreground(&window)?;
    sessions.send(&sessions.active(&voice_id)?, Command::Pause)
}

#[tauri::command]
pub(crate) fn voice_resume(
    window: WebviewWindow,
    sessions: State<'_, VoiceSessions>,
    voice_id: String,
) -> Result<(), String> {
    foreground(&window)?;
    sessions.send(&sessions.active(&voice_id)?, Command::Resume)
}

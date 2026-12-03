//! Desktop-owned, revocable loopback access to one explicitly shared conversation.
mod http;
#[cfg(test)]
mod tests;

use crate::{
    models::{self, ModelSelection},
    projects::ProjectStore,
    storage::chat::ChatStore,
};
use serde::Serialize;
use std::{net::Ipv4Addr, sync::Arc, time::Duration};
use tokio::{
    net::TcpListener,
    sync::{oneshot, Mutex},
    task::{JoinHandle, JoinSet},
};

#[derive(Default)]
pub(crate) struct RemoteAccess(Mutex<Option<Running>>);

struct Running {
    listener: Arc<TcpListener>,
    scope: Scope,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

#[derive(Clone)]
struct Scope {
    store: ChatStore,
    project_path: String,
    project_name: String,
    session_id: i64,
    model: Option<ModelSelection>,
    port: u16,
    public_origin: Option<String>,
}

#[derive(Default, Serialize)]
pub(crate) struct Status {
    running: bool,
    port: Option<u16>,
    project_name: Option<String>,
    session_id: Option<i64>,
    model: Option<String>,
    allow_questions: bool,
    public_origin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pairing_url: Option<String>,
}

fn public_origin(input: Option<String>) -> Result<Option<String>, String> {
    let Some(text) = input.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let error = "隧道地址需要是仅含主机和可选端口的 HTTPS 地址。";
    let url = reqwest::Url::parse(text).map_err(|_| error.to_owned())?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(error.into());
    }
    Ok(Some(url.origin().ascii_serialization()))
}

impl Scope {
    fn status(&self) -> Status {
        Status {
            running: true,
            port: Some(self.port),
            project_name: Some(self.project_name.clone()),
            session_id: Some(self.session_id),
            allow_questions: self.model.is_some(),
            model: self.model.as_ref().and_then(|m| m.model.clone()),
            public_origin: self.public_origin.clone(),
            pairing_url: None,
        }
    }
}

impl Running {
    fn launch(listener: Arc<TcpListener>, scope: Scope) -> (Self, Status) {
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let mut status = scope.status();
        let origin = scope
            .public_origin
            .clone()
            .unwrap_or_else(|| format!("http://127.0.0.1:{}", scope.port));
        status.pairing_url = Some(format!("{origin}/#{token}"));
        let bridge = Arc::new(http::Bridge::new(scope.clone(), token));
        let (stop, mut stopping) = oneshot::channel();
        let socket = listener.clone();
        let task = tokio::spawn(async move {
            let mut clients = JoinSet::new();
            loop {
                tokio::select! {
                    biased;
                    _ = &mut stopping => break,
                    Some(_) = clients.join_next(), if !clients.is_empty() => {},
                    accepted = socket.accept(), if clients.len() < 16 => {
                        let Ok((stream, _)) = accepted else {
                            tokio::time::sleep(Duration::from_millis(50)).await;
                            continue;
                        };
                        let bridge = Arc::clone(&bridge);
                        clients.spawn(async move {
                            let service = hyper::service::service_fn(move |request| http::serve(bridge.clone(),request));
                            let mut builder = hyper::server::conn::http1::Builder::new();
                            builder.keep_alive(false).max_buf_size(16 * 1024);
                            let connection = builder.serve_connection(hyper_util::rt::TokioIo::new(stream), service);
                            let _ = tokio::time::timeout(Duration::from_secs(75), connection).await;
                        });
                    }
                }
            }
            clients.shutdown().await;
        });
        (
            Self {
                listener,
                scope,
                stop,
                task,
            },
            status,
        )
    }

    async fn close(self) {
        let _ = self.stop.send(());
        let _ = self.task.await;
    }
}

#[tauri::command]
pub(crate) async fn remote_access_status(
    state: tauri::State<'_, RemoteAccess>,
) -> Result<Status, String> {
    Ok(state
        .0
        .lock()
        .await
        .as_ref()
        .map(|r| r.scope.status())
        .unwrap_or_default())
}

#[tauri::command]
pub(crate) async fn remote_access_start(
    project_path: String,
    session_id: i64,
    port: u16,
    public_origin: Option<String>,
    allow_questions: bool,
    state: tauri::State<'_, RemoteAccess>,
    store: tauri::State<'_, ChatStore>,
    projects: tauri::State<'_, ProjectStore>,
) -> Result<Status, String> {
    let mut guard = state.0.lock().await;
    if guard.is_some() {
        return Err("远程接入正在运行。请先停止再更换共享范围。".into());
    }
    let origin = self::public_origin(public_origin)?;
    let project_name = projects.registered_name(project_path.clone()).await?;
    if models::contains_provider_key(&project_name) {
        return Err("请检查项目名称。".into());
    }
    store
        .shared_transcript(session_id)
        .await
        .map_err(|_| "请先选择一个现有会话。")?;
    let model = if allow_questions {
        crate::project_permissions::ensure(
            &store,
            Some(&project_path),
            crate::project_permissions::Capability::Model,
        )
        .await?;
        let selected = store.model_for_session(Some(session_id), None).await?;
        if selected.provider == models::catalog::ModelProvider::Local {
            return Err("请先选择对话模型，或关闭远程问答。".into());
        }
        models::validate_selection(&selected)?;
        Some(selected)
    } else {
        None
    };
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .map_err(|_| "无法监听回环端口，请改用其他端口。")?;
    let port = socket
        .local_addr()
        .map_err(|_| "无法读取监听端口。")?
        .port();
    let (service, status) = Running::launch(
        Arc::new(socket),
        Scope {
            store: store.inner().clone(),
            project_path,
            model,
            project_name,
            session_id,
            port,
            public_origin: origin,
        },
    );
    *guard = Some(service);
    Ok(status)
}

#[tauri::command]
pub(crate) async fn remote_access_rotate(
    state: tauri::State<'_, RemoteAccess>,
) -> Result<Status, String> {
    let mut guard = state.0.lock().await;
    let old = guard.take().ok_or("请先启动远程接入。")?;
    let listener = old.listener.clone();
    let scope = old.scope.clone();
    old.close().await;
    let (service, status) = Running::launch(listener, scope);
    *guard = Some(service);
    Ok(status)
}

#[tauri::command]
pub(crate) async fn remote_access_stop(
    state: tauri::State<'_, RemoteAccess>,
) -> Result<Status, String> {
    let mut guard = state.0.lock().await;
    if let Some(running) = guard.take() {
        running.close().await;
    }
    Ok(Status::default())
}

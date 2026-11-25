use crate::storage::chat::ChatStore;
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;
use tauri::{App, AppHandle, Manager, State, Url};
use tauri_plugin_updater::{Update, UpdaterExt};
use tokio::sync::{Mutex, MutexGuard};

pub(crate) struct UpdateService {
    current: String,
    unavailable: Option<String>,
    release: Mutex<Release>,
}

#[derive(Default)]
enum Release {
    #[default]
    Unchecked,
    Current,
    Candidate {
        update: Box<Update>,
        bytes: Option<Vec<u8>>,
    },
}

#[derive(Serialize)]
pub(crate) struct UpdateStatus {
    current_version: String,
    phase: &'static str,
    version: Option<String>,
    notes: Option<String>,
    detail: Option<String>,
}

fn secure_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

fn check_configuration(config: Option<&Value>) -> Result<(), String> {
    let config = config.ok_or("此构建尚未配置签名更新源。")?;
    let config: tauri_plugin_updater::Config = serde_json::from_value(config.clone())
        .map_err(|_| "此构建的更新配置无效，请核对清单地址和签名公钥。")?;
    if config.endpoints.is_empty() || !config.endpoints.iter().all(secure_url) {
        return Err("发布清单需要有效的 HTTPS 地址。".into());
    }
    if config.pubkey.trim().is_empty() {
        return Err("此构建缺少更新签名公钥。".into());
    }
    if !config.require_signed_version
        || config.dangerous_insecure_transport_protocol
        || config.dangerous_accept_invalid_certs
        || config.dangerous_accept_invalid_hostnames
        || config.allow_downgrades
    {
        return Err("发布配置须启用签名版本校验、有效的 HTTPS 和向上升级。".into());
    }
    Ok(())
}

pub(crate) fn initialize(app: &App) {
    let ready = check_configuration(app.config().plugins.0.get("updater")).and_then(|()| {
        app.handle()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .map_err(|_| "无法初始化发布配置中的更新器。".to_string())
    });
    app.manage(UpdateService {
        current: app.package_info().version.to_string(),
        unavailable: ready.err(),
        release: Mutex::default(),
    });
}

impl UpdateService {
    fn status(&self, release: &Release) -> UpdateStatus {
        let mut status = UpdateStatus {
            current_version: self.current.clone(),
            phase: "idle",
            version: None,
            notes: None,
            detail: self.unavailable.clone(),
        };
        status.phase = match release {
            _ if self.unavailable.is_some() => "unconfigured",
            Release::Unchecked => "idle",
            Release::Current => "up_to_date",
            Release::Candidate { update, bytes } => {
                status.version = Some(update.version.clone());
                status.notes = update
                    .body
                    .as_deref()
                    .map(|s| s.chars().take(4096).collect());
                if bytes.is_some() {
                    "downloaded"
                } else {
                    "available"
                }
            }
        };
        status
    }

    fn start(&self) -> Result<MutexGuard<'_, Release>, String> {
        if let Some(error) = &self.unavailable {
            return Err(error.clone());
        }
        self.release
            .try_lock()
            .map_err(|_| "有更新操作正在进行。".into())
    }
}

#[tauri::command]
pub(crate) async fn get_app_update_status(
    service: State<'_, UpdateService>,
) -> Result<UpdateStatus, String> {
    let release = service.release.lock().await;
    Ok(service.status(&release))
}

#[tauri::command]
pub(crate) async fn check_app_update(
    app: AppHandle,
    service: State<'_, UpdateService>,
) -> Result<UpdateStatus, String> {
    let mut release = service.start()?;
    let updater = app
        .updater_builder()
        .configure_client(|client| client.https_only(true))
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|_| "无法读取此构建的签名更新配置。")?;
    let update = updater
        .check()
        .await
        .map_err(|_| "检查更新失败，请核对网络、发布清单和当前平台的安装包。")?;
    *release = match update {
        Some(update) if secure_url(&update.download_url) && !update.signature.is_empty() => {
            Release::Candidate {
                update: Box::new(update),
                bytes: None,
            }
        }
        Some(_) => return Err("发布清单缺少 HTTPS 安装包地址或签名。".into()),
        None => Release::Current,
    };
    Ok(service.status(&release))
}

impl Release {
    fn candidate(&mut self, version: &str) -> Result<(&Update, &mut Option<Vec<u8>>), String> {
        match self {
            Self::Candidate { update, bytes } if version == update.version => Ok((update, bytes)),
            _ => Err("候选版本已改变，请重新检查更新。".into()),
        }
    }

    async fn download(&mut self, version: &str) -> Result<(), String> {
        let (update, bytes) = self.candidate(version)?;
        if bytes.is_none() {
            // The SDK verifies both the bytes and their signed version before returning.
            *bytes = Some(
                update
                    .download(|_, _| {}, || {})
                    .await
                    .map_err(|_| "下载或签名验证失败，请核对网络及发布包签名后重试。")?,
            );
        }
        Ok(())
    }

    fn verified(&mut self, version: &str) -> Result<(&Update, &[u8]), String> {
        let (update, bytes) = self.candidate(version)?;
        Ok((update, bytes.as_deref().ok_or("请先下载并验证更新。")?))
    }
}

#[tauri::command]
pub(crate) async fn download_app_update(
    version: String,
    service: State<'_, UpdateService>,
) -> Result<UpdateStatus, String> {
    let mut release = service.start()?;
    release.download(&version).await?;
    Ok(service.status(&release))
}

#[tauri::command]
pub(crate) async fn install_app_update(
    version: String,
    service: State<'_, UpdateService>,
    store: State<'_, ChatStore>,
) -> Result<UpdateStatus, String> {
    let mut release = service.start()?;
    let (update, bytes) = release.verified(&version)?;
    let _session = store
        .session_gate
        .try_write()
        .map_err(|_| "正在处理会话，请在任务结束后安装更新。")?;
    update
        .install(bytes)
        .map_err(|_| "安装更新失败，已验证的安装包可再次尝试安装。")?;
    Ok(service.status(&release))
}

#[cfg(test)]
mod tests;

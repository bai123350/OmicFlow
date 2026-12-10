use crate::storage::{chat::ChatStore, research_settings};
use reqwest::{Client, ClientBuilder, Proxy, Url};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    future::Future,
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::process::Command;

const SECTION: &str = "network_routes";
const MCP_ROUTE_ENV: &str = "OMICFLOW_INTERNAL_MCP_ROUTE";
const LOOPBACK: &str = "localhost,127.0.0.1,::1";
const PROXY_ENV: &[&str] = &[
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
];

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Route {
    #[default]
    System,
    Direct,
    Custom {
        address: String,
    },
}

impl Route {
    fn validate(self) -> Result<Self, String> {
        let Self::Custom { address } = self else {
            return Ok(self);
        };
        let invalid = "请填写 HTTP、HTTPS 或 SOCKS5 代理地址，地址应只包含协议、主机和可选端口。";
        let url = public_url(&address).ok_or(invalid)?;
        if !matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h")
            || !matches!(url.path(), "" | "/")
        {
            return Err(invalid.into());
        }
        Proxy::all(url.clone()).map_err(|_| invalid.to_owned())?;
        Ok(Self::Custom {
            address: url.to_string(),
        })
    }

    fn client(&self, builder: ClientBuilder) -> Result<ClientBuilder, String> {
        match self {
            Self::System => Ok(builder),
            Self::Direct => Ok(builder.no_proxy()),
            Self::Custom { address } => Proxy::all(address.as_str())
                .map(|proxy| builder.no_proxy().proxy(proxy))
                .map_err(|_| "保存的代理地址无法使用。请检查网络设置。".into()),
        }
    }

    fn apply_env(&self, command: &mut Command) {
        let address = match self {
            Self::System => return,
            Self::Direct => None,
            Self::Custom { address } => Some(address),
        };
        for key in PROXY_ENV {
            match address {
                Some(address) => {
                    command.env(key, address);
                }
                None => {
                    command.env_remove(key);
                }
            }
        }
        let bypass = if address.is_some() { LOOPBACK } else { "*" };
        command.env("NO_PROXY", bypass).env("no_proxy", bypass);
    }
}

fn contains_credentials(text: &str) -> bool {
    crate::models::contains_provider_key(text)
}

fn public_url(text: &str) -> Option<Url> {
    let text = text.trim();
    if text.len() > 2048 || text.chars().any(char::is_control) || contains_credentials(text) {
        return None;
    }
    Url::parse(text).ok().filter(|url| {
        url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
    })
}

fn is_loopback(url: &Url) -> bool {
    url.host_str().is_some_and(|host| {
        host == "localhost"
            || host
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    })
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Mirrors {
    conda: String,
    python: String,
    ca_bundle: String,
}

impl Mirrors {
    fn validate(self) -> Result<Self, String> {
        let mirror = |input: String| {
            if input.trim().is_empty() {
                return Ok(String::new());
            }
            public_url(&input)
                .filter(|url| {
                    url.scheme() == "https" || (url.scheme() == "http" && is_loopback(url))
                })
                .map(|url| url.to_string())
                .ok_or_else(|| {
                    "软件包镜像需要使用 HTTPS 地址，本机镜像也可使用回环 HTTP 地址。".to_owned()
                })
        };
        let ca_bundle = self.ca_bundle.trim();
        if !ca_bundle.is_empty() {
            if ca_bundle.len() > 2048
                || ca_bundle.chars().any(char::is_control)
                || !Path::new(ca_bundle).is_absolute()
                || !Path::new(ca_bundle).is_file()
                || contains_credentials(ca_bundle)
            {
                return Err("请输入本机现有 CA 证书包的绝对路径。".into());
            }
        }
        Ok(Self {
            conda: mirror(self.conda)?,
            python: mirror(self.python)?,
            ca_bundle: ca_bundle.into(),
        })
    }

    fn apply_env(&self, command: &mut Command) {
        if !self.conda.is_empty() {
            command.env("CONDA_CHANNELS", &self.conda);
        }
        if !self.python.is_empty() {
            command
                .env("PIP_INDEX_URL", &self.python)
                .env("UV_INDEX_URL", &self.python);
        }
        if !self.ca_bundle.is_empty() {
            for variable in [
                "SSL_CERT_FILE",
                "PIP_CERT",
                "REQUESTS_CA_BUNDLE",
                "CURL_CA_BUNDLE",
            ] {
                command.env(variable, &self.ca_bundle);
            }
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    model: Route,
    model_api_routes: BTreeMap<String, Route>,
    mcp: Route,
    code: Route,
    mirrors: Mirrors,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Category {
    Model,
    Mcp,
    Code,
}

impl Settings {
    fn route(&mut self, category: Category) -> &mut Route {
        match category {
            Category::Model => &mut self.model,
            Category::Mcp => &mut self.mcp,
            Category::Code => &mut self.code,
        }
    }

    pub(crate) fn configure_code_process(&self, command: &mut Command) {
        self.code.apply_env(command);
        self.mirrors.apply_env(command);
    }
}

tokio::task_local! { static CURRENT: Settings; }

pub(crate) async fn load(store: &ChatStore) -> Result<Settings, String> {
    store.read_research_setting(SECTION).await
}

pub(crate) fn scoped<F: Future>(settings: Settings, future: F) -> impl Future<Output = F::Output> {
    CURRENT.scope(settings, future)
}

fn model_route(base: &Url) -> Route {
    if is_loopback(base) {
        return Route::Direct;
    }
    CURRENT
        .try_with(|settings| {
            settings
                .model_api_routes
                .get(base.as_str())
                .unwrap_or(&settings.model)
                .clone()
        })
        .unwrap_or_default()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClientProfile {
    Model { https_only: bool },
    Crossref,
    Pubmed,
    ScholarlySource,
}

#[derive(Default)]
struct ClientPool(VecDeque<PooledClient>);

struct PooledClient {
    profile: ClientProfile,
    route: Route,
    client: Client,
    refresh_at: Option<Instant>,
}

impl ClientPool {
    fn get(
        &mut self,
        profile: ClientProfile,
        route: Route,
        builder: impl FnOnce() -> ClientBuilder,
    ) -> Result<Client, String> {
        // reqwest snapshots system proxy settings when constructing a client.
        // Expire system routes periodically so OS proxy changes take effect.
        let now = Instant::now();
        self.0
            .retain(|entry| entry.refresh_at.is_none_or(|end| now < end));
        if let Some(entry) = self
            .0
            .iter()
            .find(|entry| entry.profile == profile && entry.route == route)
        {
            return Ok(entry.client.clone());
        }
        let client = route
            .client(builder())?
            .build()
            .map_err(|_| "无法初始化网络连接。")?;
        if self.0.len() >= 32 {
            self.0.pop_front();
        }
        let refresh_at = (route == Route::System).then(|| now + Duration::from_secs(30));
        self.0.push_back(PooledClient {
            profile,
            route,
            client: client.clone(),
            refresh_at,
        });
        Ok(client)
    }
}

// Profiles contain transport policy only. Bearer credentials stay on individual requests.
fn pooled(
    profile: ClientProfile,
    route: Route,
    builder: impl FnOnce() -> ClientBuilder,
) -> Result<Client, String> {
    static POOL: Mutex<ClientPool> = Mutex::new(ClientPool(VecDeque::new()));
    POOL.lock()
        .map_err(|_| "网络连接缓存不可用。")?
        .get(profile, route, builder)
}

pub(crate) fn model_client(base: &Url) -> Result<Client, String> {
    let https_only = base.scheme() == "https";
    pooled(
        ClientProfile::Model { https_only },
        model_route(base),
        || crate::models::transport().https_only(https_only),
    )
}

pub(crate) fn research_client(
    profile: ClientProfile,
    builder: impl FnOnce() -> ClientBuilder,
) -> Result<Client, String> {
    pooled(profile, mcp_route()?, builder)
}

fn model_api_base(provider: &str, base_url: Option<&str>) -> Result<Url, String> {
    use crate::models::catalog::ModelProvider;
    let provider = ModelProvider::ALL
        .into_iter()
        .find(|entry| entry.id() == provider)
        .ok_or("请选择要设置网络路由的模型服务商。")?;
    let base = provider.base_url(base_url)?;
    if contains_credentials(base.as_str()) {
        return Err("模型 API 地址包含凭据，请移除后再保存。".into());
    }
    Ok(base)
}

#[derive(Serialize)]
pub(crate) struct ModelApiRoute {
    base_url: String,
    route: Option<Route>,
    loopback: bool,
}

#[tauri::command]
pub(crate) async fn get_model_api_route(
    provider: String,
    base_url: Option<String>,
    store: tauri::State<'_, ChatStore>,
) -> Result<ModelApiRoute, String> {
    let base = model_api_base(&provider, base_url.as_deref())?;
    let saved = load(&store).await?;
    Ok(ModelApiRoute {
        loopback: is_loopback(&base),
        route: saved.model_api_routes.get(base.as_str()).cloned(),
        base_url: base.to_string(),
    })
}

#[tauri::command]
pub(crate) async fn save_model_api_route(
    provider: String,
    base_url: Option<String>,
    route: Option<Route>,
    previous: Option<Route>,
    store: tauri::State<'_, ChatStore>,
) -> Result<ModelApiRoute, String> {
    let base = model_api_base(&provider, base_url.as_deref())?;
    let loopback = is_loopback(&base);
    if route == Some(Route::System) || (loopback && route.is_some()) {
        return Err("请选择继承网络设置、直连或自定义代理。本机回环模型始终直连。".into());
    }
    store
        .run(move |mut conn| {
            let route = route.map(Route::validate).transpose()?;
            let base_url = base.to_string();
            update(&mut conn, |settings| {
                if settings.model_api_routes.get(&base_url) != previous.as_ref() {
                    return Err("此 API 地址的路由已更新，请重新读取。".into());
                }
                if let Some(route) = &route {
                    if !settings.model_api_routes.contains_key(&base_url)
                        && settings.model_api_routes.len() >= 128
                    {
                        return Err("最多可单独设置 128 个 API 地址的路由。".into());
                    }
                    settings
                        .model_api_routes
                        .insert(base_url.clone(), route.clone());
                } else {
                    settings.model_api_routes.remove(&base_url);
                }
                Ok(())
            })?;
            Ok(ModelApiRoute {
                base_url,
                route,
                loopback,
            })
        })
        .await
}

fn mcp_route() -> Result<Route, String> {
    if let Ok(route) = CURRENT.try_with(|settings| settings.mcp.clone()) {
        return Ok(route);
    }
    if let Ok(raw) = std::env::var(MCP_ROUTE_ENV) {
        return serde_json::from_str::<Route>(&raw)
            .map_err(|_| "科研数据网络设置格式无效。".to_owned())?
            .validate();
    }
    Ok(Route::System)
}

pub(crate) fn mcp_client(builder: ClientBuilder) -> Result<ClientBuilder, String> {
    mcp_route()?.client(builder)
}

pub(crate) fn configure_mcp_process(command: &mut Command, bundled: bool) -> Result<(), String> {
    let route = mcp_route()?;
    route.apply_env(command);
    if bundled {
        command.env(
            MCP_ROUTE_ENV,
            serde_json::to_string(&route).map_err(|_| "无法传递科研数据网络设置。")?,
        );
    } else {
        command.env_remove(MCP_ROUTE_ENV);
    }
    Ok(())
}

fn update(
    conn: &mut Connection,
    changes: impl FnOnce(&mut Settings) -> Result<(), String>,
) -> Result<Settings, String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let mut settings: Settings = research_settings::read(&tx, SECTION)?;
    changes(&mut settings)?;
    research_settings::write(&tx, SECTION, &settings)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(settings)
}

#[tauri::command]
pub(crate) async fn network_settings(
    store: tauri::State<'_, ChatStore>,
) -> Result<Settings, String> {
    load(&store).await
}

#[tauri::command]
pub(crate) async fn save_network_route(
    category: Category,
    route: Route,
    previous: Route,
    store: tauri::State<'_, ChatStore>,
) -> Result<Route, String> {
    store
        .run(move |mut conn| {
            let route = route.validate()?;
            update(&mut conn, |settings| {
                let saved = settings.route(category);
                if *saved != previous {
                    return Err("此网络设置已更新，请重新读取后再保存。".into());
                }
                *saved = route.clone();
                Ok(())
            })?;
            Ok(route)
        })
        .await
}

#[tauri::command]
pub(crate) async fn save_package_mirrors(
    mirrors: Mirrors,
    previous: Mirrors,
    store: tauri::State<'_, ChatStore>,
) -> Result<Mirrors, String> {
    store
        .run(move |mut conn| {
            let mirrors = mirrors.validate()?;
            update(&mut conn, |settings| {
                if settings.mirrors != previous {
                    return Err("软件包镜像已更新，请重新读取后再保存。".into());
                }
                settings.mirrors = mirrors.clone();
                Ok(())
            })?;
            Ok(mirrors)
        })
        .await
}

#[cfg(test)]
mod tests;

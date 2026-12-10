//! Discover provider-owned model IDs. Credentials stay behind the desktop IPC boundary.
pub use super::provider::Provider as ModelProvider;
#[cfg(test)]
use super::transport;
use super::{validate_key, Provider, Settings};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    env,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelSelection {
    pub provider: ModelProvider,
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
}

impl ModelSelection {
    pub fn local() -> Self {
        Self {
            provider: ModelProvider::Local,
            model: None,
            base_url: None,
        }
    }

    fn cloud(provider: Provider, model: &str) -> Self {
        Self {
            provider,
            base_url: None,
            model: Some(model.to_owned()),
        }
    }
}

#[derive(Clone, Serialize)]
pub struct ModelOption {
    #[serde(flatten)]
    pub selection: ModelSelection,
    pub label: String,
}

#[derive(Clone, Serialize)]
pub struct ModelCatalog {
    pub options: Vec<ModelOption>,
    pub notices: Vec<String>,
}

#[derive(Serialize)]
pub struct ProviderView {
    id: Provider,
    label: &'static str,
    key_env: &'static str,
    has_key: bool,
    base_url: Option<String>,
    custom_endpoint: bool,
}

pub(crate) struct Keys {
    active: HashMap<Provider, String>,
    shadowed: Vec<String>,
    endpoints: HashMap<String, String>,
}

// External vault edits (or a vault becoming available) are picked up on
// expiry. Successful writes from this process invalidate the snapshot at once.
static KEY_CACHE: Mutex<Option<(Instant, Arc<Keys>)>> = Mutex::new(None);

fn cached_keys(
    cache: &Mutex<Option<(Instant, Arc<Keys>)>>,
    load: impl FnOnce() -> Keys,
) -> Arc<Keys> {
    let mut entry = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((loaded, keys)) = entry.as_ref() {
        if loaded.elapsed() < Duration::from_secs(5) {
            return Arc::clone(keys);
        }
    }
    let keys = Arc::new(load());
    *entry = Some((Instant::now(), Arc::clone(&keys)));
    keys
}

impl Keys {
    pub(crate) fn read() -> Arc<Self> {
        cached_keys(&KEY_CACHE, || {
            let mut keys = Self::read_models();
            keys.shadowed
                .extend(crate::model_credentials::services::private_values());
            keys
        })
    }

    #[cfg(windows)]
    pub(crate) fn invalidate() {
        *KEY_CACHE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    pub(crate) fn read_models() -> Self {
        let mut keys = Self::from_sources(|provider| {
            let saved = if provider.base_env().is_none() {
                crate::model_credentials::saved_key(provider.id())
            } else {
                None
            };
            (saved, env::var(provider.key_env()).ok())
        });
        keys.endpoints = crate::model_credentials::endpoint_keys();
        keys
    }

    fn from_sources(read: impl Fn(Provider) -> (Option<String>, Option<String>)) -> Self {
        let mut active = HashMap::new();
        let mut shadowed = Vec::new();
        for provider in Provider::ALL {
            let (saved, env) = read(provider);
            let env = env.unwrap_or_default().trim().to_owned();
            let key = match saved {
                Some(value) => {
                    if !env.is_empty() && env != value {
                        shadowed.push(env);
                    }
                    value
                }
                None => env,
            };
            active.insert(provider, key);
        }
        Self {
            active,
            shadowed,
            endpoints: HashMap::new(),
        }
    }

    #[cfg(test)]
    pub(super) fn new(deepseek: &str, anthropic: &str) -> Self {
        Self {
            active: HashMap::from([
                (Provider::DeepSeek, deepseek.trim().into()),
                (Provider::Anthropic, anthropic.trim().into()),
            ]),
            shadowed: Vec::new(),
            endpoints: HashMap::new(),
        }
    }

    fn key(&self, provider: Provider, base_url: Option<&str>) -> Result<&str, String> {
        let key = self.active.get(&provider).map(String::as_str).unwrap_or("");
        if let Some(base_env) = provider.base_env() {
            // A user-edited address never inherits credentials for a different deployment.
            let destination = provider.base_url(base_url)?;
            if let Some(saved) = self
                .endpoints
                .get(&format!("{}/{destination}", provider.id()))
            {
                validate_key(saved, provider.key_env())?;
                return Ok(saved);
            }
            let approved = env::var(base_env)
                .ok()
                .and_then(|s| provider.base_url(Some(&s)).ok());
            if approved.as_ref() != Some(&destination) || key.is_empty() {
                return Ok("");
            }
        } else if key.is_empty() {
            return Err(format!(
                "请在设置中配置 {} 的 API 密钥，或设置 {}。",
                provider.name(),
                provider.key_env()
            ));
        }
        validate_key(key, provider.key_env())?;
        Ok(key)
    }

    fn safe_base(&self, provider: Provider, input: Option<&str>) -> Result<String, String> {
        if input.is_some_and(|s| self.contains_key(s)) {
            return Err("服务地址不能包含凭据。".into());
        }
        let base = provider.base_url(input)?.to_string();
        if self.contains_key(&base) {
            return Err("服务地址不能包含凭据。".into());
        }
        Ok(base)
    }

    pub(super) fn providers(&self, selected: Option<&ModelSelection>) -> Vec<ProviderView> {
        Provider::ALL
            .into_iter()
            .map(|id| {
                let base = selected
                    .filter(|s| s.provider == id && id.base_env().is_some())
                    .and_then(|s| s.base_url.as_deref());
                ProviderView {
                    id,
                    label: id.name(),
                    key_env: id.key_env(),
                    has_key: self.key(id, base).is_ok_and(|key| !key.is_empty()),
                    base_url: self.safe_base(id, base).ok(),
                    custom_endpoint: id.base_env().is_some(),
                }
            })
            .collect()
    }

    fn safe_text(&self, s: &str) -> bool {
        !s.is_empty()
            && s.len() <= 128
            && s == s.trim()
            && !s.chars().any(char::is_control)
            && !self.contains_key(s)
    }

    pub(crate) fn contains_key(&self, text: &str) -> bool {
        self.active
            .values()
            .chain(self.shadowed.iter())
            .chain(self.endpoints.values())
            .any(|key| !key.is_empty() && text.contains(key.as_str()))
    }

    pub(super) fn for_selection<'a>(
        &'a self,
        selected: &'a ModelSelection,
    ) -> Result<Option<Settings<'a>>, String> {
        let provider = selected.provider;
        if provider == Provider::Local {
            return if selected.model.is_none() && selected.base_url.is_none() {
                Ok(None)
            } else {
                Err("本地模式无需模型 ID 或服务地址。".into())
            };
        }
        self.safe_base(provider, selected.base_url.as_deref())?;
        let model = selected
            .model
            .as_deref()
            .filter(|m| self.safe_text(m))
            .ok_or("模型 ID 无效")?;
        let key = self.key(provider, selected.base_url.as_deref())?;
        Ok(Some(Settings {
            provider,
            model,
            key,
            base_url: selected.base_url.as_deref(),
        }))
    }

    fn configured_default(&self) -> Result<ModelSelection, String> {
        let selection = match env::var("KAGENT_CHAT_PROVIDER") {
            Ok(value) => value,
            Err(env::VarError::NotPresent) => String::new(),
            Err(env::VarError::NotUnicode(_)) => return Err("KAGENT_CHAT_PROVIDER 格式无效".into()),
        };
        let model = env::var("KAGENT_CHAT_MODEL").unwrap_or_default();
        let name = selection.trim();
        if name == "local" || (name.is_empty() && model.is_empty()) {
            return Ok(ModelSelection::local());
        }
        let provider = if name.is_empty() {
            Provider::DeepSeek
        } else {
            Provider::ALL
                .into_iter()
                .find(|id| id.id() == name)
                .ok_or("未知的 KAGENT_CHAT_PROVIDER，请在设置中选择供应商。")?
        };
        let mut choice = ModelSelection::cloud(provider, model.trim());
        if provider.base_env().is_some() {
            choice.base_url = Some(self.safe_base(provider, None)?);
        }
        self.for_selection(&choice)?;
        Ok(choice)
    }
}

pub fn default_selection() -> Result<ModelSelection, String> {
    Keys::read().configured_default()
}

pub fn validate_selection(selected: &ModelSelection) -> Result<(), String> {
    Keys::read().for_selection(selected).map(|_| ())
}

fn fallback(keys: &Keys) -> ModelCatalog {
    let mut catalog = ModelCatalog {
        options: vec![ModelOption {
            selection: ModelSelection::local(),
            label: "本地模式".into(),
        }],
        notices: Vec::new(),
    };
    if let Ok(selection) = keys.configured_default() {
        if let Some(label) = selection.model.clone() {
            catalog.options.push(ModelOption { selection, label });
        }
    }
    catalog
}

pub fn initial_catalog() -> ModelCatalog {
    fallback(&Keys::read())
}

#[derive(Deserialize)]
struct Page {
    data: Vec<Entry>,
    #[serde(default)]
    has_more: bool,
    last_id: Option<String>,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    #[serde(alias = "display_name")]
    name: Option<String>,
    #[serde(flatten)]
    modalities: Modalities,
    architecture: Option<Modalities>,
}

#[derive(Deserialize)]
struct Modalities {
    input_modalities: Option<Vec<String>>,
    output_modalities: Option<Vec<String>>,
}

impl Modalities {
    fn accepts_text_chat(&self) -> bool {
        [&self.input_modalities, &self.output_modalities]
            .into_iter()
            .flatten()
            .all(|modalities| modalities.iter().any(|kind| kind == "text"))
    }
}

async fn list(
    client: &Client,
    provider: Provider,
    endpoint: &str,
    keys: &Keys,
    base_url: Option<&str>,
) -> Result<Vec<ModelOption>, String> {
    let key = keys.key(provider, base_url)?;
    let selected_base = if provider.base_env().is_some() {
        Some(keys.safe_base(provider, base_url)?)
    } else {
        None
    };
    let mut result = Vec::new();
    let mut seen_cursors = HashSet::new();
    let mut after = None::<String>;
    loop {
        let mut request = provider.authenticate(client.get(endpoint), key)?;
        if provider == Provider::Anthropic {
            request = request.query(&[("limit", "50")]);
            if let Some(cursor) = &after {
                request = request.query(&[("after_id", cursor)]);
            }
        }
        let mut response = request
            .send()
            .await
            .map_err(|_| "连接失败，请检查网络后重试")?;
        if !response.status().is_success() {
            return Err(format!("HTTP {}", response.status().as_u16()));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| "响应中断")? {
            if chunk.len() > 4 * 1024 * 1024 - bytes.len() {
                return Err("单页模型目录超过 4 MiB".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        let page: Page = serde_json::from_slice(&bytes).map_err(|_| "模型列表格式无效")?;
        if result.len() + page.data.len() > 1024 {
            return Err("模型目录超过 1024 项".into());
        }
        for entry in page.data {
            if !keys.safe_text(&entry.id)
                || !entry.modalities.accepts_text_chat()
                || entry
                    .architecture
                    .as_ref()
                    .is_some_and(|a| !a.accepts_text_chat())
            {
                continue;
            }
            let mut selection = ModelSelection::cloud(provider, &entry.id);
            selection.base_url = selected_base.clone();
            let label = entry
                .name
                .filter(|name| keys.safe_text(name))
                .unwrap_or(entry.id);
            result.push(ModelOption { selection, label });
        }
        if provider != Provider::Anthropic || !page.has_more {
            return Ok(result);
        }
        let cursor = page
            .last_id
            .filter(|s| keys.safe_text(s))
            .ok_or("缺少有效分页游标")?;
        if !seen_cursors.insert(cursor.clone()) {
            return Err("分页游标重复".into());
        }
        after = Some(cursor);
    }
}

/// No chat text or machine identifiers are sent during discovery.
pub async fn discover_catalog(selected: Option<&ModelSelection>) -> ModelCatalog {
    let keys = Keys::read();
    let mut catalog = fallback(&keys);
    let mut queries = tokio::task::JoinSet::new();
    for provider in Provider::ALL {
        let base = selected
            .filter(|s| s.provider == provider && provider.base_env().is_some())
            .and_then(|s| s.base_url.as_deref());
        if keys.key(provider, base).is_err() || keys.safe_base(provider, base).is_err() {
            continue;
        }
        let Ok(endpoint) = provider.models_url(base) else {
            continue;
        };
        let Ok(route_base) = provider.base_url(base) else {
            continue;
        };
        let client = match crate::network::model_client(&route_base) {
            Ok(client) => client,
            Err(message) => {
                catalog
                    .notices
                    .push(format!("{} · {message}", provider.name()));
                continue;
            }
        };
        let keys = keys.clone();
        let base = base.map(str::to_owned);
        queries.spawn(async move {
            let result = tokio::time::timeout(
                Duration::from_secs(12),
                list(&client, provider, endpoint.as_str(), &keys, base.as_deref()),
            )
            .await
            .unwrap_or_else(|_| Err("读取超时".into()));
            (provider, result)
        });
    }
    while let Some(query) = queries.join_next().await {
        let Ok((provider, result)) = query else {
            continue;
        };
        match result {
            Ok(options) if options.is_empty() => catalog
                .notices
                .push(format!("{} 当前没有返回可用模型。", provider.name())),
            Ok(options) => {
                for option in options {
                    if let Some(old) = catalog
                        .options
                        .iter_mut()
                        .find(|old| old.selection == option.selection)
                    {
                        old.label = option.label;
                    } else {
                        catalog.options.push(option);
                    }
                }
            }
            Err(reason) => catalog
                .notices
                .push(format!("读取 {} 模型列表失败：{reason}", provider.name())),
        }
    }
    catalog.options[1..].sort_by(|a, b| {
        (a.selection.provider.id(), &a.label).cmp(&(b.selection.provider.id(), &b.label))
    });
    catalog
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::thread;

    fn test_keys() -> Keys {
        Keys::new("deepseek-test-secret", "anthropic-test-secret")
    }

    #[test]
    fn vault_snapshot_is_shared_and_expires_for_external_changes() {
        let cache = Mutex::new(None);
        let first = cached_keys(&cache, test_keys);
        let second = cached_keys(&cache, || panic!("unexpected vault reload"));
        assert!(Arc::ptr_eq(&first, &second));
        cache.lock().unwrap().as_mut().unwrap().0 = Instant::now() - Duration::from_secs(6);
        let refreshed = cached_keys(&cache, || Keys::new("changed", ""));
        assert!(refreshed.contains_key("changed") && !first.contains_key("changed"));
    }

    #[test]
    fn saved_key_takes_precedence_while_both_sources_remain_redacted() {
        let keys = Keys::from_sources(|id| {
            if id == Provider::OpenAI {
                (Some("stored-secret".into()), Some("old-env-secret".into()))
            } else {
                (None, None)
            }
        });
        assert_eq!(keys.key(Provider::OpenAI, None).unwrap(), "stored-secret");
        assert!(!keys.safe_text("leaked old-env-secret"));
        assert!(!keys.safe_text("leaked stored-secret"));
        let ui = serde_json::to_string(&keys.providers(None)).unwrap();
        assert!(!ui.contains("stored-secret") && !ui.contains("old-env-secret"));
    }

    #[test]
    fn manual_endpoint_cannot_receive_keys_from_another_service() {
        let mut keys = Keys::from_sources(|id| (None, Some(format!("test-{}-secret", id.id()))));
        let manual = ModelSelection {
            provider: Provider::Custom,
            model: Some("lab-v1".into()),
            base_url: Some("https://test-manual-deployment.invalid/v1".into()),
        };
        assert_eq!(keys.for_selection(&manual).unwrap().unwrap().key, "");
        keys.endpoints.insert(
            "custom/https://test-manual-deployment.invalid/v1/".into(),
            "private-deployment-token".into(),
        );
        assert_eq!(
            keys.for_selection(&manual).unwrap().unwrap().key,
            "private-deployment-token"
        );
        assert_eq!(
            keys.key(
                Provider::Custom,
                Some("https://test-manual-deployment.invalid/other")
            )
            .unwrap(),
            ""
        );
        assert_eq!(
            keys.key(Provider::Ollama, manual.base_url.as_deref())
                .unwrap(),
            ""
        );
        assert!(keys.contains_key("text with private-deployment-token"));
        assert!(keys
            .for_selection(&ModelSelection {
                provider: Provider::OpenAI,
                ..manual.clone()
            })
            .is_err());
        assert!(keys
            .for_selection(&ModelSelection {
                base_url: Some("https://fixture.example/test-openai-secret/".into()),
                ..manual
            })
            .is_err());
    }

    fn mock_pages(
        pages: Vec<(u16, serde_json::Value)>,
    ) -> (String, thread::JoinHandle<Vec<String>>) {
        let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = format!("http://{}/v1/models", server.local_addr().unwrap());
        let witness = thread::spawn(move || {
            let mut calls = Vec::new();
            for (status, json) in pages {
                let (mut peer, _) = server.accept().unwrap();
                peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut reader = BufReader::new(&peer);
                let mut request = String::new();
                while !request.ends_with("\r\n\r\n") {
                    assert_ne!(reader.read_line(&mut request).unwrap(), 0);
                }
                calls.push(request);
                let body = json.to_string();
                write!(peer, "HTTP/1.1 {status} Reply\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            }
            calls
        });
        (endpoint, witness)
    }

    #[test]
    fn local_choice_requires_no_key_and_cloud_choice_validates_its_own_key_and_model() {
        let keys = Keys::new("", "anthropic-test-secret");
        assert!(keys
            .for_selection(&ModelSelection::local())
            .unwrap()
            .is_none());
        assert!(keys
            .for_selection(&ModelSelection {
                provider: ModelProvider::Local,
                base_url: None,
                model: Some("test".into())
            })
            .is_err());
        assert!(keys
            .for_selection(&ModelSelection::cloud(Provider::DeepSeek, "claude-test"))
            .is_err());
        assert!(keys
            .for_selection(&ModelSelection::cloud(
                Provider::Anthropic,
                "anthropic-test-secret"
            ))
            .is_err());
        assert!(keys
            .for_selection(&ModelSelection::cloud(Provider::Anthropic, " claude-test"))
            .is_err());
        let choice = ModelSelection::cloud(Provider::Anthropic, "chosen-id");
        let config = keys.for_selection(&choice).unwrap().unwrap();
        assert_eq!(config.model, "chosen-id");
        assert!(config.provider == Provider::Anthropic);
    }

    #[tokio::test]
    async fn anthropic_follows_trusted_endpoint_cursors_and_returns_safe_labels() {
        let keys = test_keys();
        let (url, witness) = mock_pages(vec![
            (
                200,
                serde_json::json!({"data":[{"id":"first","display_name":"First Model"}],"has_more":true,"last_id":"first"}),
            ),
            (
                200,
                serde_json::json!({"data":[{"id":"second","display_name":keys.active[&Provider::DeepSeek]},{"id":keys.active[&Provider::Anthropic]}],"has_more":false}),
            ),
        ]);
        let client = transport().no_proxy().build().unwrap();
        let choices = list(&client, Provider::Anthropic, &url, &keys, None)
            .await
            .unwrap();
        assert_eq!(choices.len(), 2);
        assert_eq!(choices[0].label, "First Model");
        assert_eq!(choices[1].label, "second");
        let wire = serde_json::to_value(&choices[0]).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({"provider":"anthropic","model":"first","label":"First Model"})
        );
        let calls = witness.join().unwrap();
        assert_eq!(calls.len(), 2);
        assert!(calls[1].contains("after_id=first"));
        for call in calls {
            assert!(call.starts_with("GET /v1/models?"));
            assert!(call
                .to_ascii_lowercase()
                .contains("x-api-key: anthropic-test-secret"));
            assert!(!call.contains(&keys.active[&Provider::DeepSeek]));
        }
    }

    #[tokio::test]
    async fn self_hosted_catalog_uses_only_its_endpoint_key_and_pins_the_address() {
        let (url, witness) = mock_pages(vec![(
            200,
            serde_json::json!({
                "data":[{"id":"research-llm:release"}]
            }),
        )]);
        let base = url.strip_suffix("models").unwrap();
        let mut keys = test_keys();
        keys.endpoints
            .insert(format!("custom/{base}"), "deployment-test-token".into());
        let client = transport().no_proxy().build().unwrap();
        let models = list(&client, Provider::Custom, &url, &keys, Some(base))
            .await
            .unwrap();
        assert_eq!(models[0].selection.base_url.as_deref(), Some(base));
        let calls = witness.join().unwrap();
        let request = calls[0].to_ascii_lowercase();
        assert!(request.contains("authorization: bearer deployment-test-token"));
        assert!(
            !request.contains("deepseek-test-secret") && !request.contains("anthropic-test-secret")
        );
    }

    #[tokio::test]
    async fn deepseek_uses_bearer_and_errors_do_not_reflect_provider_text() {
        let keys = test_keys();
        let client = transport().no_proxy().build().unwrap();
        let (url, witness) = mock_pages(vec![(
            200,
            serde_json::json!({"data":[
                {"id":"model-a","name":"Model A","input_modalities":["text","image"],"output_modalities":["text"]},
                {"id":"unavailable-input","input_modalities":["image"]},
                {"id":"embedding-only","architecture":{"input_modalities":["text"],"output_modalities":["embeddings"]}},
                {"id":"unavailable-output","output_modalities":["audio"]}]}),
        )]);
        let choices = list(&client, Provider::DeepSeek, &url, &keys, None)
            .await
            .unwrap();
        assert_eq!(choices[0].label, "Model A");
        assert_eq!(choices.len(), 1);
        let calls = witness.join().unwrap();
        assert!(calls[0]
            .to_ascii_lowercase()
            .contains("authorization: bearer deepseek-test-secret"));
        assert!(!calls[0].contains(&keys.active[&Provider::Anthropic]));
        let (url, witness) = mock_pages(vec![(
            403,
            serde_json::json!({"message":keys.active[&Provider::DeepSeek]}),
        )]);
        let error = list(&client, Provider::DeepSeek, &url, &keys, None)
            .await
            .err()
            .unwrap();
        assert_eq!(error, "HTTP 403");
        witness.join().unwrap();
    }
}

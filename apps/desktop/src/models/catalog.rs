//! Discover provider-owned model IDs. Credentials stay behind the desktop IPC boundary.
use super::{settings, transport, validate_key, Provider, Settings};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, env, time::Duration};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelProvider {
    Local,
    DeepSeek,
    Anthropic,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelSelection {
    pub provider: ModelProvider,
    pub model: Option<String>,
}

impl ModelSelection {
    pub fn local() -> Self {
        Self {
            provider: ModelProvider::Local,
            model: None,
        }
    }

    fn cloud(provider: Provider, model: &str) -> Self {
        Self {
            provider: match provider {
                Provider::DeepSeek => ModelProvider::DeepSeek,
                Provider::Anthropic => ModelProvider::Anthropic,
            },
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

pub(super) struct Keys {
    deepseek: String,
    anthropic: String,
}

impl Keys {
    pub(super) fn read() -> Self {
        Self::new(
            &env::var("DEEPSEEK_API_KEY").unwrap_or_default(),
            &env::var("ANTHROPIC_API_KEY").unwrap_or_default(),
        )
    }

    pub(super) fn new(deepseek: &str, anthropic: &str) -> Self {
        Self {
            deepseek: deepseek.trim().into(),
            anthropic: anthropic.trim().into(),
        }
    }

    fn key(&self, provider: Provider) -> Result<&str, String> {
        let (key, name) = match provider {
            Provider::DeepSeek => (&self.deepseek, "DEEPSEEK_API_KEY"),
            Provider::Anthropic => (&self.anthropic, "ANTHROPIC_API_KEY"),
        };
        if key.is_empty() {
            return Err(format!("启用 {} 需要设置 {name}。", provider.name()));
        }
        validate_key(key, name)?;
        Ok(key)
    }

    fn safe_text(&self, s: &str) -> bool {
        !s.is_empty()
            && s.len() <= 128
            && s == s.trim()
            && !s.chars().any(char::is_control)
            && !self.contains_key(s)
    }

    pub(super) fn contains_key(&self, text: &str) -> bool {
        [&self.deepseek, &self.anthropic]
            .iter()
            .any(|key| !key.is_empty() && text.contains(key.as_str()))
    }

    pub(super) fn for_selection<'a>(
        &'a self,
        selected: &'a ModelSelection,
    ) -> Result<Option<Settings<'a>>, String> {
        let provider = match selected.provider {
            ModelProvider::Local if selected.model.is_none() => return Ok(None),
            ModelProvider::Local => return Err("本地模式不需要云端模型 ID".into()),
            ModelProvider::DeepSeek => Provider::DeepSeek,
            ModelProvider::Anthropic => Provider::Anthropic,
        };
        let model = selected
            .model
            .as_deref()
            .filter(|m| self.safe_text(m))
            .ok_or("模型 ID 无效")?;
        let key = self.key(provider)?;
        let other_key = match provider {
            Provider::DeepSeek => &self.anthropic,
            Provider::Anthropic => &self.deepseek,
        };
        Ok(Some(Settings {
            provider,
            model,
            key,
            other_key,
        }))
    }

    fn configured_default(&self) -> Result<ModelSelection, String> {
        let selection = match env::var("KAGENT_CHAT_PROVIDER") {
            Ok(value) => value,
            Err(env::VarError::NotPresent) => String::new(),
            Err(env::VarError::NotUnicode(_)) => return Err("KAGENT_CHAT_PROVIDER 格式无效".into()),
        };
        let model = env::var("KAGENT_CHAT_MODEL").unwrap_or_default();
        let Some(config) = settings(&selection, &model, &self.deepseek, &self.anthropic)? else {
            return Ok(ModelSelection::local());
        };
        if !self.safe_text(config.model) {
            return Err("KAGENT_CHAT_MODEL 格式无效".into());
        }
        Ok(ModelSelection::cloud(config.provider, config.model))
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
    for provider in [Provider::DeepSeek, Provider::Anthropic] {
        if let Err(reason) = keys.key(provider) {
            catalog.notices.push(reason);
        }
    }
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
    input_modalities: Option<Vec<String>>,
    output_modalities: Option<Vec<String>>,
}

impl Entry {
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
) -> Result<Vec<ModelOption>, String> {
    let key = keys.key(provider)?;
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
            if chunk.len() > 512 * 1024 - bytes.len() {
                return Err("单页模型目录超过 512 KiB".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        let page: Page = serde_json::from_slice(&bytes).map_err(|_| "模型列表格式无效")?;
        if result.len() + page.data.len() > 1024 {
            return Err("模型目录超过 1024 项".into());
        }
        for entry in page.data {
            if !keys.safe_text(&entry.id) || !entry.accepts_text_chat() {
                continue;
            }
            let selection = ModelSelection::cloud(provider, &entry.id);
            let label = entry
                .name
                .filter(|name| keys.safe_text(name))
                .unwrap_or(entry.id);
            result.push(ModelOption { selection, label });
        }
        if provider == Provider::DeepSeek || !page.has_more {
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
pub async fn discover_catalog() -> ModelCatalog {
    let keys = Keys::read();
    let mut catalog = fallback(&keys);
    let Ok(client) = transport().https_only(true).build() else {
        catalog.notices.push("无法初始化模型目录连接".into());
        return catalog;
    };
    let query = |provider, endpoint| {
        tokio::time::timeout(
            Duration::from_secs(12),
            list(&client, provider, endpoint, &keys),
        )
    };
    let (deepseek, anthropic) = tokio::join!(
        query(Provider::DeepSeek, "https://api.deepseek.com/models"),
        query(Provider::Anthropic, "https://api.anthropic.com/v1/models")
    );
    for (provider, result) in [
        (Provider::DeepSeek, deepseek),
        (Provider::Anthropic, anthropic),
    ] {
        if keys.key(provider).is_err() {
            continue;
        } // fallback already explains this credential.
        match result.unwrap_or_else(|_| Err("读取超时".into())) {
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
    catalog
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::thread;

    fn test_keys() -> Keys {
        Keys {
            deepseek: "deepseek-test-secret".into(),
            anthropic: "anthropic-test-secret".into(),
        }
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
        let keys = Keys {
            deepseek: String::new(),
            anthropic: "anthropic-test-secret".into(),
        };
        assert!(keys
            .for_selection(&ModelSelection::local())
            .unwrap()
            .is_none());
        assert!(keys
            .for_selection(&ModelSelection {
                provider: ModelProvider::Local,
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
                serde_json::json!({"data":[{"id":"second","display_name":keys.deepseek},{"id":keys.anthropic}],"has_more":false}),
            ),
        ]);
        let client = transport().no_proxy().build().unwrap();
        let choices = list(&client, Provider::Anthropic, &url, &keys)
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
            assert!(!call.contains(&keys.deepseek));
        }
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
                {"id":"unavailable-output","output_modalities":["audio"]}]}),
        )]);
        let choices = list(&client, Provider::DeepSeek, &url, &keys)
            .await
            .unwrap();
        assert_eq!(choices[0].label, "Model A");
        assert_eq!(choices.len(), 1);
        let calls = witness.join().unwrap();
        assert!(calls[0]
            .to_ascii_lowercase()
            .contains("authorization: bearer deepseek-test-secret"));
        assert!(!calls[0].contains(&keys.anthropic));
        let (url, witness) = mock_pages(vec![(403, serde_json::json!({"message":keys.deepseek}))]);
        let error = list(&client, Provider::DeepSeek, &url, &keys)
            .await
            .err()
            .unwrap();
        assert_eq!(error, "HTTP 403");
        witness.join().unwrap();
    }
}

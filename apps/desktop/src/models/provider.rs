use reqwest::{RequestBuilder, Url};
use serde::{Deserialize, Serialize};
use std::{env, net::IpAddr};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Local,
    DeepSeek,
    Anthropic,
    OpenAI,
    Gemini,
    Qwen,
    Moonshot,
    Zhipu,
    OpenRouter,
    Ollama,
    Custom,
}

struct Service {
    id: &'static str,
    name: &'static str,
    key: &'static str,
    base: &'static str,
}

impl Provider {
    pub const ALL: [Self; 10] = [
        Self::OpenAI,
        Self::Anthropic,
        Self::Gemini,
        Self::DeepSeek,
        Self::Qwen,
        Self::Moonshot,
        Self::Zhipu,
        Self::OpenRouter,
        Self::Ollama,
        Self::Custom,
    ];

    fn service(self) -> Service {
        let (id, name, key, base) = match self {
            Self::Local => ("local", "本地模式", "", ""),
            Self::DeepSeek => (
                "deepseek",
                "DeepSeek",
                "DEEPSEEK_API_KEY",
                "https://api.deepseek.com/",
            ),
            Self::Anthropic => (
                "anthropic",
                "Anthropic",
                "ANTHROPIC_API_KEY",
                "https://api.anthropic.com/v1/",
            ),
            Self::OpenAI => (
                "openai",
                "OpenAI",
                "OPENAI_API_KEY",
                "https://api.openai.com/v1/",
            ),
            Self::Gemini => (
                "gemini",
                "Google Gemini",
                "GEMINI_API_KEY",
                "https://generativelanguage.googleapis.com/v1beta/openai/",
            ),
            Self::Qwen => (
                "qwen",
                "通义千问",
                "DASHSCOPE_API_KEY",
                "https://dashscope.aliyuncs.com/compatible-mode/v1/",
            ),
            Self::Moonshot => (
                "moonshot",
                "Kimi",
                "MOONSHOT_API_KEY",
                "https://api.moonshot.cn/v1/",
            ),
            Self::Zhipu => (
                "zhipu",
                "智谱 GLM",
                "ZHIPUAI_API_KEY",
                "https://open.bigmodel.cn/api/paas/v4/",
            ),
            Self::OpenRouter => (
                "openrouter",
                "OpenRouter",
                "OPENROUTER_API_KEY",
                "https://openrouter.ai/api/v1/",
            ),
            Self::Ollama => ("ollama", "Ollama", "KAGENT_OLLAMA_API_KEY", ""),
            Self::Custom => ("custom", "自定义兼容接口", "KAGENT_CUSTOM_API_KEY", ""),
        };
        Service {
            id,
            name,
            key,
            base,
        }
    }

    pub fn id(self) -> &'static str {
        self.service().id
    }
    pub fn name(self) -> &'static str {
        self.service().name
    }
    pub fn key_env(self) -> &'static str {
        self.service().key
    }
    pub fn needs_key(self) -> bool {
        !matches!(self, Self::Local | Self::Ollama | Self::Custom)
    }

    pub fn base_env(self) -> Option<&'static str> {
        match self {
            Self::Ollama => Some("KAGENT_OLLAMA_BASE_URL"),
            Self::Custom => Some("KAGENT_CUSTOM_BASE_URL"),
            _ => None,
        }
    }

    pub fn base_url(self, base: Option<&str>) -> Result<Url, String> {
        if self == Self::Local {
            return Err("本地模式无需服务地址".into());
        }
        if let Some(var) = self.base_env() {
            let from_env = env::var(var).ok();
            let address = base
                .or(from_env.as_deref())
                .ok_or_else(|| format!("请指定 {} 的 API 基础地址", self.name()))?;
            validate_base(address)
        } else if base.is_some() {
            Err("官方服务使用固定 API 地址".into())
        } else {
            validate_base(self.service().base)
        }
    }

    pub fn completion_url(self, base: Option<&str>) -> Result<Url, String> {
        let route = if self == Self::Anthropic {
            "messages"
        } else {
            "chat/completions"
        };
        self.base_url(base)?
            .join(route)
            .map_err(|_| "模型服务地址无效".into())
    }

    pub fn models_url(self, base: Option<&str>) -> Result<Url, String> {
        self.base_url(base)?
            .join("models")
            .map_err(|_| "模型目录地址无效".into())
    }

    pub(super) fn authenticate(
        self,
        request: RequestBuilder,
        key: &str,
    ) -> Result<RequestBuilder, String> {
        if self == Self::Anthropic {
            let mut header = reqwest::header::HeaderValue::from_str(key)
                .map_err(|_| "Anthropic 密钥格式无效")?;
            header.set_sensitive(true);
            Ok(request
                .header("x-api-key", header)
                .header("anthropic-version", "2023-06-01"))
        } else if key.is_empty() {
            if self.needs_key() {
                return Err(format!("请配置 {} 的 API 密钥", self.name()));
            }
            Ok(request)
        } else {
            Ok(request.bearer_auth(key))
        }
    }
}

pub(super) fn validate_base(value: &str) -> Result<Url, String> {
    if value.is_empty()
        || value.len() > 2048
        || value
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return Err("API 基础地址格式无效".into());
    }
    let mut url = Url::parse(value).map_err(|_| "API 基础地址格式无效")?;
    if !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("API 基础地址应只包含协议、主机、端口和路径".into());
    }
    // Explicit numeric loopback addresses can reach a user-configured SSH tunnel.
    let loopback = url
        .host_str()
        .and_then(|s| s.trim_matches(['[', ']']).parse::<IpAddr>().ok())
        .is_some_and(|ip| ip.is_loopback());
    if !(url.scheme() == "https" || (url.scheme() == "http" && loopback)) {
        return Err(
            "远端模型服务需要 HTTPS，本机隧道可使用 http://127.0.0.1 或 http://[::1]".into(),
        );
    }
    if !url.path().ends_with('/') {
        url.path_segments_mut()
            .map_err(|_| "API 基础地址无效")?
            .push("");
    }
    Ok(url)
}
